use std::net::{SocketAddr, TcpStream};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use bliss_auth::authenticate::Authenticator;
use bliss_auth::jwks::{HttpJwksFetcher, JwksCache, JwksConfig};
use bliss_authz::{AuthzGuard, FailFastPolicy, GuardOptions};
use bliss_config::Env;
use bliss_db::config::PrivilegedRolePolicy;
use bliss_db::{Db, DbConfig};
use bliss_redis::Redis;
use sticky_svc::app::{self, AppState, AuthFlow};
use sticky_svc::{config, maintenance, middleware, workers};
use tokio::net::TcpListener;
use tokio::sync::watch;

const MIGRATION_LOCK_KEY: &str = "taskboard:sticky:migrations";

fn healthcheck(port: u16) -> ExitCode {
    let result = (|| -> std::io::Result<bool> {
        let address = SocketAddr::from(([127, 0, 0, 1], port));
        let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        stream.set_write_timeout(Some(Duration::from_secs(2)))?;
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

fn configure_logging(env: &Env) -> Result<(), String> {
    // Legacy `configure_logging(settings.log_level)`: structlog JSON lines (see `structlog_layer.rs`).
    sticky_svc::structlog_layer::init(env.get_ci("LOG_LEVEL").unwrap_or("info"))
}

async fn run() -> Result<(), String> {
    let env = Env::from_process();
    configure_logging(&env)?;
    let config = config::Config::from_env(&env).map_err(|error| error.to_string())?;
    let mut db_config = DbConfig::new("sticky-svc", config.database_url.clone());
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
        .map_err(|error| format!("sticky-svc migrations failed: {error}"))?;
    db.require_forced_rls(&["sticky_pins"])
        .await
        .map_err(|error| format!("sticky-svc RLS startup check failed: {error}"))?;
    let _pool_metrics = db.spawn_pool_gauges(Duration::from_secs(15));

    let rate_limit_redis = config
        .rate_limit_redis()
        .map_err(|error| format!("rate limit Redis configuration failed: {error}"))?;
    let mut guard_options = GuardOptions::new("sticky-svc");
    guard_options.policy = FailFastPolicy::RearmOnReject;
    let guard = AuthzGuard::<Redis>::build(&config.authz_redis_url, &config.tb_env, guard_options)
        .map_err(|error| format!("authorization guard configuration failed: {error}"))?;
    let jwks = JwksCache::new(
        HttpJwksFetcher::new(&config.jwks_url, Duration::from_secs(3)),
        JwksConfig::default(),
    );
    let auth: AuthFlow = Authenticator::new(jwks, guard, config.jwt_issuer.clone());
    // Instrumentator-compatible HTTP RED metrics (names, labels, buckets), not the exporter defaults.
    let metrics = bliss_http_metrics::install_recorder()
        .map_err(|error| format!("metrics recorder initialization failed: {error}"))?;

    let state = AppState {
        db: db.clone(),
        auth: Arc::new(auth),
        internal_token: Arc::from(config.internal_token),
        image_tag: Arc::from(config.image_tag),
        web_origin: Arc::from(config.web_origin),
        production: matches!(
            config.tb_env.trim().to_ascii_lowercase().as_str(),
            "prod" | "production"
        ),
        trusted_proxy_hops: config.trusted_proxy_hops,
        metrics,
        rate_limiter: Arc::new(middleware::RateLimiter::new(rate_limit_redis)),
        brokers: config.kafka_brokers.clone(),
        kafka_security: config.kafka_security.clone(),
    };

    if config.tracing_enabled {
        // Legacy `setup_tracing` logs `tracing_enabled`; this build only stamps `traceparent` on outbox records.
        tracing::warn!(
            "tracing_enabled: OTEL_EXPORTER_OTLP_ENDPOINT is set but this build has no OpenTelemetry exporter; only Kafka traceparent headers are produced"
        );
    }
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let consumer = workers::spawn_consumer(
        db.clone(),
        config.kafka_brokers,
        config.kafka_security,
        shutdown_rx.clone(),
    );
    let outbox = app::outbox_worker(state.clone())
        .with_trace_headers(config.tracing_enabled)
        .spawn(shutdown_rx);

    let app = app::router(state.clone())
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
    // Outermost layer: HTTP RED metrics must see the 401/429/413 answered by the layers above.
    let app = bliss_http_metrics::instrument(app);
    // `http_request_size_bytes` / `http_response_size_bytes` (service-local; see `http_size.rs`).
    let app = app.layer(axum::middleware::from_fn(sticky_svc::http_size::track));
    // axum rewrites `Allow` on a 405 after the router's own layers (see `middleware::wrap_allow`).
    let app = middleware::wrap_allow(app);
    let listener = TcpListener::bind(("0.0.0.0", config.port))
        .await
        .map_err(|error| format!("cannot listen on port {}: {error}", config.port))?;
    tracing::info!(port = config.port, "sticky_svc_started");
    let server = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal());
    let server_result = server.await.map_err(|error| error.to_string());

    let _ = shutdown_tx.send(true);
    if let Err(error) = consumer.await {
        tracing::error!(error = %error, "consumer_shutdown_failed");
    }
    if let Err(error) = outbox.await {
        tracing::error!(error = %error, "outbox_shutdown_failed");
    }
    db.close().await;
    tracing::info!("sticky_svc_stopped");
    server_result
}

async fn prune_event_tables(dry_run: bool) -> Result<(), String> {
    let env = Env::from_process();
    configure_logging(&env)?;
    let config = config::Config::from_env(&env).map_err(|error| error.to_string())?;
    let mut db_config = DbConfig::new("sticky-svc", config.database_url);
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
        .unwrap_or(8008);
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
            eprintln!("sticky-svc: usage: sticky-svc prune-event-tables [--dry-run]");
            return ExitCode::from(2);
        }
        return match tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => match runtime.block_on(prune_event_tables(dry_run)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("sticky-svc: event-table prune failed: {error}");
                    ExitCode::FAILURE
                }
            },
            Err(error) => {
                eprintln!("sticky-svc: runtime initialization failed: {error}");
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
                eprintln!("sticky-svc: startup/runtime failed: {error}");
                ExitCode::FAILURE
            }
        },
        Err(error) => {
            eprintln!("sticky-svc: runtime initialization failed: {error}");
            ExitCode::FAILURE
        }
    }
}
