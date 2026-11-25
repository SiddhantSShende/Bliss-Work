//! billing-svc entry point.
//!
//! * `billing-svc`                      HTTP server + outbox publisher (legacy `uvicorn app.main:app`).
//! * `billing-svc healthcheck`          `GET /readyz` on 127.0.0.1 (Docker HEALTHCHECK).
//! * `billing-svc run-renewals [--dry-run]`
//! * `billing-svc run-reconciliation [--dry-run] [--max-age-minutes N] [--limit N]`
//!
//! Startup order (legacy `lifespan`): settings validation (production refuses insecure configuration), database
//! connection, migrations under the legacy advisory-lock key `billing-svc:migrations`, outbox poller, serve.
//! `require_forced_rls` is deliberately NOT called: billing has no RLS and D-01 is open.
//! Shutdown (SIGTERM / Ctrl-C): stop accepting, drain in-flight requests, stop the outbox worker, close the pool.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::net::{SocketAddr, TcpStream};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use billing_svc::config::{DB_POOL_RECYCLE_SECONDS, MIGRATION_LOCK_KEY, Settings};
use billing_svc::exemptions::Exemptions;
use billing_svc::fx::Fx;
use billing_svc::jobs;
use billing_svc::razorpay::Razorpay;
use billing_svc::state::{AppState, AuthFlow, JobDeps};
use billing_svc::store::Store;
use billing_svc::store::outbox::DRAIN_LOCK_KEY;
use billing_svc::{app, log_event, logx};
use bliss_auth::authenticate::Authenticator;
use bliss_auth::jwks::{HttpJwksFetcher, JwksCache, JwksConfig};
use bliss_authz::{AuthzGuard, FailFastPolicy, GuardOptions};
use bliss_config::Env;
use bliss_db::config::PrivilegedRolePolicy;
use bliss_db::{Db, DbConfig};
use bliss_redis::Redis;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tracing_subscriber::EnvFilter;

fn healthcheck(port: u16) -> ExitCode {
    let result = (|| -> std::io::Result<bool> {
        let address = SocketAddr::from(([127, 0, 0, 1], port));
        let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))?;
        stream.set_read_timeout(Some(Duration::from_secs(4)))?;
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

/// Logging: service lines are Python-structlog JSON (`logx`); shared crates (outbox worker, bliss-db) log through
/// `tracing`, installed here as JSON on stdout.
fn configure_logging(settings: &Settings) {
    logx::init(&settings.log_level);
    let filter = EnvFilter::try_new(settings.log_level.to_lowercase())
        .unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .json()
        .with_env_filter(filter)
        .try_init();
}

async fn connect_db(settings: &Settings) -> Result<Db, String> {
    let mut db_config = DbConfig::new("billing-svc", settings.sqlx_database_url());
    // Same policy as every sibling service: warn in development, refuse a BYPASSRLS/superuser role elsewhere.
    db_config.privileged_role = if settings.tb_env.eq_ignore_ascii_case("development") {
        PrivilegedRolePolicy::Warn
    } else {
        PrivilegedRolePolicy::Refuse
    };
    db_config.max_lifetime = Duration::from_secs(DB_POOL_RECYCLE_SECONDS);
    Db::connect(&db_config)
        .await
        .map_err(|error| format!("database connection refused: {error}"))
}

fn load_settings() -> Result<Settings, String> {
    let env = Env::from_process();
    Settings::from_env(&env).map_err(|error| error.to_string())
}

async fn run() -> Result<(), String> {
    let env = Env::from_process();
    let settings = Arc::new(Settings::from_env(&env).map_err(|error| error.to_string())?);
    configure_logging(&settings);
    let port = settings.listen_port().ok_or("PORT is out of range")?;

    let db = connect_db(&settings).await?;
    let migration_dir = env
        .get_ci("MIGRATIONS_DIR")
        .filter(|value| !value.is_empty())
        .map_or_else(
            || std::path::PathBuf::from("/migrations"),
            std::path::PathBuf::from,
        );
    bliss_db::migrate::run_with_lock_key(&db, &migration_dir, MIGRATION_LOCK_KEY)
        .await
        .map_err(|error| format!("billing-svc migrations failed: {error}"))?;
    bliss_db::describe_metrics();
    let _pool_gauges = db.spawn_pool_gauges(Duration::from_secs(15));
    let store = Store::new(db.clone());

    // Authz guard: AUTHZ_REDIS_URL / REDIS_URL / TB_ENV from the environment (a production start without Redis
    // is refused); Python `RearmOnReject` fail-fast policy, as the legacy service.
    let mut guard_options = GuardOptions::new("billing-svc");
    guard_options.policy = FailFastPolicy::RearmOnReject;
    let guard = AuthzGuard::<Redis>::from_env(&env, guard_options)
        .map_err(|error| format!("authorization guard configuration failed: {error}"))?;
    let jwks = JwksCache::new(
        HttpJwksFetcher::new(&settings.jwks_url, Duration::from_secs(3)),
        JwksConfig::default(),
    );
    let auth: AuthFlow = Authenticator::new(jwks, guard, settings.jwt_issuer.clone());
    let metrics = bliss_http_metrics::install_recorder()
        .map_err(|error| format!("metrics recorder initialization failed: {error}"))?;
    billing_svc::donation_metrics::init();

    let state = AppState {
        store: store.clone(),
        settings: Arc::clone(&settings),
        auth: Arc::new(auth),
        razorpay: Arc::new(Razorpay::new(Arc::clone(&settings))),
        fx: Arc::new(Fx::new()),
        exemptions: Arc::new(Exemptions::new(Arc::clone(&settings))),
        metrics,
    };

    // Outbox -> Kafka: the ONLY path that emits billing.events.v1 / billing.pricing_changed.v1. Single drainer via
    // the legacy advisory lock; a row is marked published only after the broker acknowledged it; the producer
    // connects lazily (a broker that is down at boot delays publishing, it does not crash-loop the service).
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let outbox = bliss_outbox_worker::OutboxWorker::new(
        db.clone(),
        bliss_outbox_worker::KafkaPublisher::new(
            settings.kafka_broker_list(),
            settings.kafka_security.clone(),
            "billing-svc-outbox",
        )
        // Legacy producer is Python/aiokafka (murmur2): keeps per-key ordering across a mixed rollout or rollback.
        .partitioner(bliss_kafka::partitioner::Partitioner::Murmur2),
        bliss_outbox_worker::WorkerConfig::new("billing-svc", DRAIN_LOCK_KEY),
    )
    .spawn(shutdown_rx);

    let router = app::router(state);
    let listener = TcpListener::bind(("0.0.0.0", port))
        .await
        .map_err(|error| format!("cannot listen on port {port}: {error}"))?;
    log_event!(info, "billing_svc_started", port = port);
    let served = axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .map_err(|error| error.to_string());

    let _ = shutdown_tx.send(true);
    if let Err(error) = outbox.await {
        log_event!(error, "outbox_shutdown_failed", error = error.to_string());
    }
    store.close().await;
    log_event!(info, "billing_svc_stopped");
    served
}

async fn run_job(command: &str, args: &[String]) -> Result<ExitCode, String> {
    let settings = Arc::new(load_settings()?);
    configure_logging(&settings);
    let deps = JobDeps {
        store: Store::new(connect_db(&settings).await?),
        settings: Arc::clone(&settings),
        razorpay: Arc::new(Razorpay::new(Arc::clone(&settings))),
        exemptions: Arc::new(Exemptions::new(Arc::clone(&settings))),
    };
    let outcome = match command {
        "run-renewals" => jobs::run_renewals(&deps, jobs::parse_renewals_args(args)).await,
        _ => {
            let parsed = match jobs::parse_reconciliation_args(args) {
                Ok(parsed) => parsed,
                Err(message) => {
                    eprintln!(
                        "usage: billing-svc run-reconciliation [--dry-run] [--max-age-minutes N] [--limit N]"
                    );
                    eprintln!("billing-svc run-reconciliation: error: {message}");
                    deps.store.close().await;
                    return Ok(ExitCode::from(2));
                }
            };
            jobs::run_reconciliation(&deps, parsed.dry_run, parsed.max_age_minutes, parsed.limit)
                .await
        }
    };
    deps.store.close().await;
    match outcome {
        Ok(()) => Ok(ExitCode::SUCCESS),
        Err(error) => Err(error.to_string()),
    }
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
        .and_then(|value| value.trim().parse::<u16>().ok())
        .unwrap_or(8010);
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let command = arguments.first().map(String::as_str);
    if command == Some("healthcheck") {
        return healthcheck(port);
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("billing-svc: runtime initialization failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    match command {
        Some(job @ ("run-renewals" | "run-reconciliation")) => {
            match runtime.block_on(run_job(job, &arguments[1..])) {
                Ok(code) => code,
                Err(error) => {
                    eprintln!("billing-svc: {job} failed: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        Some(other) => {
            eprintln!(
                "billing-svc: unknown command {other:?}; expected healthcheck, run-renewals or run-reconciliation"
            );
            ExitCode::from(2)
        }
        None => match runtime.block_on(run()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("billing-svc: startup/runtime failed: {error}");
                ExitCode::FAILURE
            }
        },
    }
}
