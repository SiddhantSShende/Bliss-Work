use std::net::{SocketAddr, TcpStream};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use bliss_auth::authenticate::Authenticator;
use bliss_auth::jwks::{HttpJwksFetcher, JwksCache, JwksConfig};
use bliss_authz::{AuthzGuard, FailFastPolicy, GuardOptions};
use bliss_config::Env;
use bliss_crypto::pg::PgDekStore;
use bliss_crypto::{BlindIndexKey, Cryptor, DevKekProvider};
use bliss_db::config::PrivilegedRolePolicy;
use bliss_db::{Db, DbConfig};
use bliss_redis::Redis;
use integrations_svc::app::{AppState, AuthFlow, router};
use integrations_svc::config::Config;
use integrations_svc::creds::ServerCreds;
use integrations_svc::provider::{Endpoints, ProviderHttp};
use integrations_svc::refresh::RefreshWorker;
use integrations_svc::workers::{KafkaPublisher, OutboxWorker, spawn_org_consumer};
use integrations_svc::{maintenance, middleware};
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
    // Legacy `configure_logging(settings.log_level)`: structlog JSON lines (see `structlog_layer.rs`).
    integrations_svc::structlog_layer::init(env.get_ci("LOG_LEVEL").unwrap_or("info"))?;
    let config = Config::from_env(&env).map_err(|error| error.to_string())?;
    let mut db_config = DbConfig::new("integrations-svc", config.database_url.clone());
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
        .map_err(|error| format!("integrations-svc migrations failed: {error}"))?;
    // Legacy `instrument_pool(engine, service="integrations-svc")`: `db_pool_*` gauges (the db-pool alerts read them).
    let _pool_metrics = db.spawn_pool_gauges(Duration::from_secs(15));
    db.require_forced_rls(&[
        "integration_connections",
        "oauth_states",
        "provider_app_credentials",
        "provider_activity",
        "provider_identities",
        "message_send_attempts",
    ])
    .await
    .map_err(|error| format!("integrations-svc RLS startup check failed: {error}"))?;

    let rate_limit_redis = config
        .rate_limit_redis()
        .map_err(|error| format!("rate limit Redis configuration failed: {error}"))?;
    let mut guard_options = GuardOptions::new("integrations-svc");
    guard_options.policy = FailFastPolicy::RearmOnReject;
    let guard = AuthzGuard::<Redis>::build(&config.authz_redis_url, &config.tb_env, guard_options)
        .map_err(|error| format!("authorization guard configuration failed: {error}"))?;
    let jwks = JwksCache::new(
        HttpJwksFetcher::new(&config.jwks_url, Duration::from_secs(3)),
        JwksConfig::default(),
    );
    let auth: AuthFlow = Authenticator::new(jwks, guard, config.jwt_issuer.clone());
    let kek = DevKekProvider::new(
        &config.data_kek_passphrase,
        config.data_kek_salt.as_bytes(),
        config.data_kek_version,
    )
    .map_err(|error| error.to_string())?;
    let cryptor = Arc::new(Cryptor::new(
        kek,
        PgDekStore,
        BlindIndexKey::from_secret(&config.data_blind_index_key),
        config.data_dek_cache_ttl,
    ));
    let metrics = bliss_http_metrics::install_recorder()
        .map_err(|error| format!("metrics recorder initialization failed: {error}"))?;
    let http =
        Arc::new(ProviderHttp::new(Endpoints::default()).map_err(|error| error.to_string())?);
    let server_creds = Arc::new(ServerCreds {
        google_client_id: config.google_client_id.clone(),
        google_client_secret: config.google_client_secret.clone(),
        ms_client_id: config.ms_client_id.clone(),
        ms_client_secret: config.ms_client_secret.clone(),
        ms_tenant: config.ms_tenant.clone(),
    });
    let production = config.production();
    let state = AppState {
        db: db.clone(),
        auth: Arc::new(auth),
        cryptor: Arc::clone(&cryptor),
        http: Arc::clone(&http),
        server_creds: Arc::clone(&server_creds),
        public_base_url: Arc::from(config.public_base_url.as_str()),
        web_origin: Arc::from(config.web_origin.as_str()),
        internal_token: Arc::from(config.internal_token.as_str()),
        image_tag: Arc::from(config.image_tag.as_str()),
        production,
        trusted_proxy_hops: config.trusted_proxy_hops,
        rate_limiter: Arc::new(middleware::RateLimiter::new(rate_limit_redis)),
        metrics,
    };

    // Workers: the legacy starts the outbox publisher, the token-refresh worker and the
    // org.deleted consumer on its lifespan and stops them (consumer, refresh, outbox) on shutdown.
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let outbox = OutboxWorker::new(
        db.clone(),
        KafkaPublisher::new(config.kafka_brokers.clone(), config.kafka_security.clone())
            .with_trace_headers(config.tracing_enabled),
    )
    .spawn(shutdown_rx.clone());
    let refresh = RefreshWorker {
        db: db.clone(),
        cryptor: Arc::clone(&cryptor),
        http: Arc::clone(&http),
        server_creds,
    }
    .spawn(shutdown_rx.clone());
    let org_consumer = spawn_org_consumer(
        db.clone(),
        Arc::clone(&cryptor),
        config.kafka_brokers.clone(),
        config.kafka_security.clone(),
        shutdown_rx,
    );

    let app = router(state.clone())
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
    // Outermost layer of the application router (inside `wrap_allow`, which only rewrites the `Allow` header of
    // the final response): HTTP RED metrics must also see the 401/429/413 answered by the layers above.
    let app = bliss_http_metrics::instrument(app);
    // `http_request_size_bytes` / `http_response_size_bytes`: not ported (see docs/migration/rust/integrations-svc-migration.md (section "Merged record: integrations-svc REQUESTS (for the lead)"); nothing reads them).
    let app = middleware::wrap_allow(app);
    let listener = TcpListener::bind(("0.0.0.0", config.port))
        .await
        .map_err(|error| format!("cannot listen on port {}: {error}", config.port))?;
    tracing::info!(port = config.port, "integrations_svc_started");
    let server = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal());
    let server_result = server.await.map_err(|error| error.to_string());

    // Stop workers before closing the pool they use; the shared HTTP client drops last.
    let _ = shutdown_tx.send(true);
    for (name, handle) in [
        ("org_consumer", org_consumer),
        ("refresh", refresh),
        ("outbox", outbox),
    ] {
        if let Err(error) = handle.await {
            tracing::error!(worker = name, error = %error, "worker_shutdown_failed");
        }
    }
    db.close().await;
    tracing::info!("integrations_svc_stopped");
    server_result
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
    let mut db_config = DbConfig::new("integrations-svc", config.database_url.clone());
    db_config.privileged_role = if config.tb_env.eq_ignore_ascii_case("development") {
        PrivilegedRolePolicy::Warn
    } else {
        PrivilegedRolePolicy::Refuse
    };
    let db = Db::connect(&db_config)
        .await
        .map_err(|error| format!("database connection refused: {error}"))?;
    let result = maintenance::run(&db, dry_run).await;
    db.close().await;
    result
}

fn main() -> ExitCode {
    let env = Env::from_process();
    let port = env
        .get_ci("PORT")
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(8005);
    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        return healthcheck(port);
    }
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments.first().is_some_and(|a| a == "prune-event-tables") {
        let rest = &arguments[1..];
        if rest.iter().any(|a| a != "--dry-run") {
            eprintln!("integrations-svc: usage: integrations-svc prune-event-tables [--dry-run]");
            return ExitCode::from(2);
        }
        let dry_run = !rest.is_empty();
        return match tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => match runtime.block_on(async {
                let _ = integrations_svc::structlog_layer::init(
                    env.get_ci("LOG_LEVEL").unwrap_or("info"),
                );
                prune_event_tables(dry_run).await
            }) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("integrations-svc: event-table prune failed: {error}");
                    ExitCode::FAILURE
                }
            },
            Err(error) => {
                eprintln!("integrations-svc: runtime initialization failed: {error}");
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
                eprintln!("integrations-svc: startup/runtime failed: {error}");
                ExitCode::FAILURE
            }
        },
        Err(error) => {
            eprintln!("integrations-svc: runtime initialization failed: {error}");
            ExitCode::FAILURE
        }
    }
}
