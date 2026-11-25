use std::net::SocketAddr;
use std::net::TcpStream;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{Request, Response};
use axum::middleware::Next;
use bliss_auth::authenticate::Authenticator;
use bliss_auth::jwks::{HttpJwksFetcher, JwksCache, JwksConfig};
use bliss_authz::{AuthzGuard, FailFastPolicy, GuardOptions};
use bliss_config::Env;
use bliss_crypto::pg::PgDekStore;
use bliss_crypto::{BlindIndexKey, Cryptor, DEFAULT_CACHE_TTL, DevKekProvider};
use bliss_db::config::PrivilegedRolePolicy;
use bliss_db::{Db, DbConfig};
use bliss_redis::Redis;
use task_svc::app::{AppState, AuthFlow, AuthResult, router};
use task_svc::config::Config;
use tokio::net::TcpListener;
use tokio::sync::watch;

const MIGRATION_LOCK_KEY: &str = "taskboard:migrations";

fn healthcheck(port: u16) -> ExitCode {
    let result = (|| -> std::io::Result<bool> {
        let address = SocketAddr::from(([127, 0, 0, 1], port));
        let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        use std::io::{Read, Write};
        stream
            .write_all(b"GET /readyz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
        let mut response = Vec::new();
        stream.read_to_end(&mut response)?;
        Ok(response.starts_with(b"HTTP/1.1 200") || response.starts_with(b"HTTP/1.0 200"))
    })();
    if result.unwrap_or(false) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

async fn auth_middleware(
    State(state): State<AppState>,
    mut request: Request<Body>,
    next: Next,
) -> Response<Body> {
    let authorization = request
        .headers()
        .get("authorization")
        .and_then(|value| value.to_str().ok());
    let auth: AuthResult = state
        .auth
        .verify_bearer(authorization, request.method().as_str(), None)
        .await;
    request.extensions_mut().insert(auth);
    next.run(request).await
}

async fn run() -> Result<(), String> {
    let env = Env::from_process();
    tracing_subscriber::fmt()
        .json()
        .try_init()
        .map_err(|error| error.to_string())?;
    let config = Config::from_env(&env).map_err(|error| error.to_string())?;
    let mut db_config = DbConfig::new("task-svc", config.database_url.clone());
    db_config.privileged_role = if config.tb_env.eq_ignore_ascii_case("development") {
        PrivilegedRolePolicy::Warn
    } else {
        PrivilegedRolePolicy::Refuse
    };
    let db = Db::connect(&db_config)
        .await
        .map_err(|error| format!("database connection refused: {error}"))?;
    let migration_dir = env
        .get_ci("MIGRATIONS_DIR")
        .filter(|value| !value.is_empty())
        .map_or_else(
            || std::path::PathBuf::from("/migrations"),
            std::path::PathBuf::from,
        );
    bliss_db::migrate::run_with_lock_key(&db, &migration_dir, MIGRATION_LOCK_KEY)
        .await
        .map_err(|error| format!("task-svc migrations failed: {error}"))?;
    db.require_forced_rls(&[
        "tasks",
        "task_assignees",
        "projects",
        "org_keys",
        "task_comments",
        "task_schedules",
    ])
    .await
    .map_err(|error| format!("task-svc RLS startup check failed: {error}"))?;

    let mut guard_options = GuardOptions::new("task-svc");
    guard_options.policy = FailFastPolicy::RearmOnReject;
    let guard = AuthzGuard::<Redis>::build(&config.authz_redis_url, &config.tb_env, guard_options)
        .map_err(|error| format!("authorization guard configuration failed: {error}"))?;
    let jwks = JwksCache::new(
        HttpJwksFetcher::new(&config.jwks_url, Duration::from_secs(3)),
        JwksConfig::default(),
    );
    let auth: AuthFlow = Authenticator::new(jwks, guard, config.jwt_issuer);
    let kek = DevKekProvider::new(
        &config.data_kek_passphrase,
        config.data_kek_salt.as_bytes(),
        1,
    )
    .map_err(|error| error.to_string())?;
    let blind_index_key = BlindIndexKey::from_secret(&config.data_blind_index_key);
    let cryptor = Cryptor::new(kek, PgDekStore, blind_index_key, DEFAULT_CACHE_TTL);
    let messaging = task_svc::messaging::MessagingClient::new(
        &config.messaging_internal_base,
        &config.messaging_internal_token,
    )?;
    let kafka_brokers = config.kafka_brokers.clone();
    let kafka_security = config.kafka_security.clone();
    let metrics = bliss_http_metrics::install_recorder()
        .map_err(|error| format!("metrics recorder initialization failed: {error}"))?;
    let state = AppState {
        db: db.clone(),
        auth: Arc::new(auth),
        cryptor: Arc::new(cryptor),
        messaging: Arc::new(messaging),
        internal_token: Arc::from(config.internal_token),
        image_tag: Arc::from(config.image_tag),
        metrics,
    };
    let app = router(state.clone()).layer(axum::middleware::from_fn_with_state(
        state.clone(),
        auth_middleware,
    ));
    // Outermost layer: HTTP RED metrics must also see the 401s answered by the auth middleware.
    let app = bliss_http_metrics::instrument(app);
    let listener = TcpListener::bind(("0.0.0.0", config.port))
        .await
        .map_err(|error| format!("cannot listen on port {}: {error}", config.port))?;
    tracing::info!(port = config.port, "task_svc_started");
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let deadline_worker = task_svc::deadlines::spawn_worker(
        db.clone(),
        Arc::clone(&state.auth),
        shutdown_rx.clone(),
    );
    let consumer = task_svc::consumer::spawn_consumer(
        task_svc::consumer::ConsumerDeps {
            db: db.clone(),
            cryptor: Arc::clone(&state.cryptor),
        },
        kafka_brokers.clone(),
        kafka_security.clone(),
        shutdown_rx.clone(),
    );
    // Single-drainer transactional outbox (advisory lock `taskboard:task:outbox-drain`): publishes
    // `task.events.v1` rows and only then marks them published.
    let outbox_worker = bliss_outbox_worker::OutboxWorker::new(
        db.clone(),
        bliss_outbox_worker::KafkaPublisher::new(kafka_brokers, kafka_security, "task-svc-outbox"),
        bliss_outbox_worker::WorkerConfig::new("task-svc", "taskboard:task:outbox-drain"),
    )
    .spawn(shutdown_rx);
    let served = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .map_err(|error| error.to_string());
    let _ = shutdown_tx.send(true);
    if let Err(error) = deadline_worker.await {
        tracing::error!(error = %error, "deadline_worker_shutdown_failed");
    }
    if let Err(error) = consumer.await {
        tracing::error!(error = %error, "consumer_shutdown_failed");
    }
    if let Err(error) = outbox_worker.await {
        tracing::error!(error = %error, "outbox_worker_shutdown_failed");
    }
    db.close().await;
    tracing::info!("task_svc_stopped");
    served
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let Ok(mut terminate) = signal(SignalKind::terminate()) else {
            return;
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = terminate.recv() => {},
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

fn main() -> ExitCode {
    let env = Env::from_process();
    let port = env
        .get_ci("PORT")
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(8002);
    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        return healthcheck(port);
    }
    match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => match runtime.block_on(run()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("task-svc: startup/runtime failed: {error}");
                ExitCode::FAILURE
            }
        },
        Err(error) => {
            eprintln!("task-svc: runtime initialization failed: {error}");
            ExitCode::FAILURE
        }
    }
}
