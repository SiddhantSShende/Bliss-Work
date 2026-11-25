use std::net::SocketAddr;
use std::net::TcpStream;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use bliss_auth::authenticate::Authenticator;
use bliss_auth::jwks::{HttpJwksFetcher, JwksCache, JwksConfig};
use bliss_authz::{AuthzGuard, FailFastPolicy, GuardOptions};
use bliss_config::Env;
use bliss_crypto::pg::PgDekStore;
use bliss_crypto::{BlindIndexKey, Cryptor, DEFAULT_CACHE_TTL, DevKekProvider};
use bliss_db::config::PrivilegedRolePolicy;
use bliss_db::{Db, DbConfig};
use bliss_redis::Redis;
use task_svc::app::{AppState, AuthFlow, CachedAuth, router};
use task_svc::config::Config;
use task_svc::deadline_rules::UnconfiguredResolver;
use task_svc::middleware;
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

async fn run() -> Result<(), String> {
    let env = Env::from_process();
    let config = Config::from_env(&env).map_err(|error| error.to_string())?;
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_new(&config.log_level)
                .map_err(|_| "invalid LOG_LEVEL".to_owned())?,
        )
        .try_init()
        .map_err(|error| error.to_string())?;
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
    let auth: AuthFlow = Authenticator::new(jwks, guard, config.jwt_issuer.clone());
    let auth_inner = Arc::new(auth);
    let rate_limit_redis = config
        .rate_limit_redis()
        .map_err(|error| format!("rate limit Redis configuration failed: {error}"))?;
    let kek = DevKekProvider::new(
        &config.data_kek_passphrase,
        config.data_kek_salt.as_bytes(),
        config.data_kek_version,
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
    let zones: Arc<dyn task_svc::deadline_rules::TimeZoneResolver> = Arc::new(UnconfiguredResolver);
    let state = AppState {
        db: db.clone(),
        auth: Arc::new(CachedAuth::new(Arc::clone(&auth_inner))),
        cryptor: Arc::new(cryptor),
        messaging: Arc::new(messaging),
        internal_token: Arc::from(config.internal_token),
        image_tag: Arc::from(config.image_tag),
        metrics,
        web_origin: Arc::from(config.web_origin),
        production: matches!(
            config.tb_env.trim().to_ascii_lowercase().as_str(),
            "prod" | "production"
        ),
        trusted_proxy_hops: config.trusted_proxy_hops,
        rate_limiter: Arc::new(middleware::RateLimiter::new(rate_limit_redis)),
        zones: Arc::clone(&zones),
    };
    // Layers apply innermost first, in the legacy order (outermost: CORS, body size, security headers,
    // request id, principal, rate limit, router); the 404/405 JSON mapper is innermost.
    let app = router(state.clone())
        .layer(axum::middleware::from_fn(
            middleware::json_not_found_middleware,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            middleware::rate_limit_middleware,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            middleware::auth_middleware,
        ))
        .layer(axum::middleware::from_fn(middleware::request_id_middleware))
        .layer(axum::middleware::from_fn(
            middleware::security_headers_middleware,
        ))
        .layer(axum::middleware::from_fn(middleware::body_size_middleware))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            middleware::cors_middleware,
        ));
    // Outermost layer: HTTP RED metrics must also see the 401 / 429 / 413 answered by the layers above.
    let app = bliss_http_metrics::instrument(app);
    let listener = TcpListener::bind(("0.0.0.0", config.port))
        .await
        .map_err(|error| format!("cannot listen on port {}: {error}", config.port))?;
    tracing::info!(port = config.port, "task_svc_started");
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let deadline_worker =
        task_svc::deadlines::spawn_worker(db.clone(), Arc::clone(&auth_inner), shutdown_rx.clone());
    let schedule_worker = task_svc::schedule_worker::spawn_worker(
        task_svc::schedule_worker::WorkerDeps {
            db: db.clone(),
            auth: Arc::clone(&auth_inner),
            cryptor: Arc::clone(&state.cryptor),
            messaging: Arc::clone(&state.messaging),
            zones: Arc::clone(&zones),
        },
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
        bliss_outbox_worker::KafkaPublisher::new(kafka_brokers, kafka_security, "task-svc-outbox")
            // aiokafka's default partitioner (murmur2): keeps per-key ordering across a Python/Rust rollout.
            .partitioner(bliss_kafka::partitioner::Partitioner::Murmur2),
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
    if let Err(error) = schedule_worker.await {
        tracing::error!(error = %error, "schedule_worker_shutdown_failed");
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

async fn prune_event_tables(dry_run: bool) -> Result<(), String> {
    let env = Env::from_process();
    let config = Config::from_env(&env).map_err(|error| error.to_string())?;
    tracing_subscriber::fmt()
        .json()
        .try_init()
        .map_err(|error| error.to_string())?;
    let mut db_config = DbConfig::new("task-svc", config.database_url.clone());
    db_config.privileged_role = if config.tb_env.eq_ignore_ascii_case("development") {
        PrivilegedRolePolicy::Warn
    } else {
        PrivilegedRolePolicy::Refuse
    };
    let db = Db::connect(&db_config)
        .await
        .map_err(|error| format!("database connection refused: {error}"))?;
    let result = task_svc::maintenance::run(&db, dry_run).await;
    db.close().await;
    result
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
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments
        .first()
        .is_some_and(|argument| argument == "prune-event-tables")
    {
        let dry_run = arguments
            .iter()
            .skip(1)
            .any(|argument| argument == "--dry-run");
        if arguments
            .iter()
            .skip(1)
            .any(|argument| argument != "--dry-run")
        {
            eprintln!("task-svc: usage: task-svc prune-event-tables [--dry-run]");
            return ExitCode::from(2);
        }
        return match tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => match runtime.block_on(prune_event_tables(dry_run)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("task-svc: event-table prune failed: {error}");
                    ExitCode::FAILURE
                }
            },
            Err(error) => {
                eprintln!("task-svc: runtime initialization failed: {error}");
                ExitCode::FAILURE
            }
        };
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
