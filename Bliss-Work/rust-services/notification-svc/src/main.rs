//! notification-svc binary.
//!
//! * `notification-svc` (no argument): the service. HTTP on the FIXED port 8003, the Kafka consumer, the
//!   outbox publisher and (when an FCM service account is configured) the push dispatcher, in one process
//!   like the legacy; SIGTERM/SIGINT stops them all and waits up to 10 s for them to drain.
//! * `notification-svc healthcheck`: GET `/readyz` on localhost (the image has no wget).
//! * `notification-svc prune-event-tables [--dry-run]`: the retention job. The same binary is installed under
//!   the legacy name `prune-event-tables`, which selects this mode by program name.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::net::{SocketAddr, TcpStream};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use bliss_auth::authenticate::Authenticator;
use bliss_auth::jwks::{HttpJwksFetcher, JwksCache, JwksConfig};
use bliss_authz::{AuthzGuard, GuardOptions};
use bliss_config::Env;
use bliss_db::config::PrivilegedRolePolicy;
use bliss_db::{Db, DbConfig};
use bliss_kafka::security::SecurityConfig;
use bliss_outbox_worker::{KafkaPublisher, OutboxWorker, WorkerConfig};
use bliss_redis::Redis;
use notification_svc::api::{self, AppState};
use notification_svc::config::Config;
use notification_svc::consumer::{KafkaLoop, Projector};
use notification_svc::orgadmins::OrgAdmins;
use notification_svc::push::{DeviceTokens, Fcm, spawn_dispatcher};
use notification_svc::repo::Repository;
use tokio::net::TcpListener;
use tokio::sync::watch;

/// Every replica of every service uses this key inside its own database (legacy `MigrationLockKey`).
const MIGRATION_LOCK_KEY: &str = "taskboard:migrations";
/// The outbox drain lock. The legacy had none (`FOR UPDATE SKIP LOCKED` only, so replicas drained different
/// batches concurrently); the shared Rust worker drains from ONE replica at a time, which also keeps a key's
/// events in order.
const OUTBOX_LOCK_KEY: &str = "taskboard:notification:outbox-drain";
const SHUTDOWN_GRACE: Duration = Duration::from_secs(10);

fn healthcheck(port: u16) -> ExitCode {
    let result = (|| -> std::io::Result<bool> {
        use std::io::{Read, Write};
        let address = SocketAddr::from(([127, 0, 0, 1], port));
        let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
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

fn init_logging(config: &Config) -> Result<(), String> {
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(tracing_subscriber::EnvFilter::new(config.tracing_level()))
        .try_init()
        .map_err(|e| e.to_string())
}

/// Legacy `connectWithRetry`: tolerate startup ordering for up to 60 s, 2 s apart.
async fn connect_with_retry(db_config: &DbConfig) -> Result<Db, String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        match Db::connect(db_config).await {
            Ok(db) => return Ok(db),
            Err(error) => {
                if tokio::time::Instant::now() >= deadline {
                    return Err(format!("db connect failed (giving up): {error}"));
                }
                tracing::warn!(error = %error, "db connect failed, retrying");
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }
}

fn db_config(config: &Config) -> DbConfig {
    let mut db_config = DbConfig::new("notification-svc", config.database_url.clone());
    // The Rust data layer refuses a role that bypasses RLS. The legacy had no such check (and has no policy
    // for it to protect); a privileged production role therefore fails startup here: see QUESTIONS.
    db_config.privileged_role = if config.tb_env.eq_ignore_ascii_case("development") {
        PrivilegedRolePolicy::Warn
    } else {
        PrivilegedRolePolicy::Refuse
    };
    db_config
}

/// `loadFCM`: `None` when push is not configured; a key that is SET but unusable is a deployment error.
fn load_fcm(config: &Config) -> Result<Option<Fcm>, String> {
    let mut raw = config.fcm_service_account.clone().into_bytes();
    if raw.is_empty() && !config.fcm_service_account_file.is_empty() {
        raw = std::fs::read(&config.fcm_service_account_file)
            .map_err(|e| format!("read FCM_SERVICE_ACCOUNT_FILE: {e}"))?;
    }
    if raw.is_empty() {
        return Ok(None);
    }
    Fcm::parse_service_account(&raw).map(Some)
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let Ok(mut terminate) = signal(SignalKind::terminate()) else {
            let _ = tokio::signal::ctrl_c().await;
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

async fn run(env: &Env) -> Result<(), String> {
    let config = Config::from_env(env).map_err(|e| e.to_string())?;
    init_logging(&config)?;
    // Kafka connection security is resolved and checked BEFORE any client is built: a protocol that names
    // SASL without credentials is a deployment mistake, not a broker outage.
    let security =
        SecurityConfig::from_env(env).map_err(|e| format!("kafka security config invalid: {e}"))?;
    tracing::info!(protocol = security.protocol().name(), "kafka security");

    let db = connect_with_retry(&db_config(&config)).await?;
    bliss_db::describe_metrics();
    bliss_db::migrate::run_with_lock_key(
        &db,
        std::path::Path::new(&config.migrations_dir),
        MIGRATION_LOCK_KEY,
    )
    .await
    .map_err(|e| format!("migrations failed: {e}"))?;
    tracing::info!("migrations applied");

    // Owners/administrators of a SUSPENDED organisation must still see billing notices, so this guard (and
    // only notification-svc and auth-svc) allows admins. The metric label is the legacy Go helper's `go-http`.
    let mut guard_options = GuardOptions::new("go-http");
    guard_options.allow_admins = true;
    let guard = AuthzGuard::<Redis>::from_env(env, guard_options)
        .map_err(|e| format!("authorization guard configuration failed: {e}"))?;
    let jwks = JwksCache::new(
        HttpJwksFetcher::new(&config.jwks_url, Duration::from_secs(3)),
        JwksConfig::default(),
    );
    let auth = Authenticator::new(jwks, guard, config.jwt_issuer.clone());

    let metrics = bliss_http_metrics::go::install_recorder()
        .map_err(|e| format!("metrics recorder initialization failed: {e}"))?;
    let repo = Repository::new(db.clone());
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let mut workers = Vec::new();
    let gauges = db.spawn_pool_gauges(Duration::from_secs(5));

    // The outbox publisher (topic and key come from each row; acknowledged by the broker before marked published).
    workers.push(
        OutboxWorker::new(
            db.clone(),
            KafkaPublisher::new(
                config.kafka_brokers.clone(),
                security.clone(),
                "notification-svc",
            ),
            WorkerConfig::new("notification-svc", OUTBOX_LOCK_KEY),
        )
        .spawn(shutdown_rx.clone()),
    );

    // Mobile push is optional: without a service account the service runs exactly as before.
    let mut push_enabled = false;
    let push_handle = match load_fcm(&config)
        .map_err(|e| format!("fcm service account invalid: {e}"))?
    {
        Some(fcm) => {
            tracing::info!(fcm_project = fcm.project_id(), "mobile push enabled");
            let (handle, handles) = spawn_dispatcher(
                fcm,
                DeviceTokens { repo: repo.clone() },
                Duration::from_secs(1),
                shutdown_rx.clone(),
            );
            workers.extend(handles);
            push_enabled = true;
            Some(handle)
        }
        None => {
            tracing::warn!(
                "mobile push disabled: FCM_SERVICE_ACCOUNT_JSON / FCM_SERVICE_ACCOUNT_FILE not set"
            );
            None
        }
    };

    let admins = OrgAdmins::from_config(&config.auth_internal_base, &config.auth_internal_token)?;
    let consumer = Arc::new(KafkaLoop {
        projector: Projector {
            repo: repo.clone(),
            admins,
            push: push_handle,
        },
        brokers: config.kafka_brokers.clone(),
        security,
    });
    workers.push(consumer.spawn(shutdown_rx.clone()));

    let state = Arc::new(AppState {
        repo,
        auth,
        web_origin: config.web_origin.clone(),
        push_enabled: AtomicBool::new(push_enabled),
        image_tag: config.image_tag.clone(),
        metrics,
    });
    let listener = TcpListener::bind(("0.0.0.0", config.port))
        .await
        .map_err(|e| format!("cannot listen on port {}: {e}", config.port))?;
    tracing::info!(addr = %format!("0.0.0.0:{}", config.port), "notification-svc listening");

    let mut serve_shutdown = shutdown_rx.clone();
    let server = tokio::spawn(async move {
        axum::serve(listener, api::router(state))
            .with_graceful_shutdown(async move {
                let _ = serve_shutdown.wait_for(|stop| *stop).await;
            })
            .await
    });

    shutdown_signal().await;
    tracing::info!("shutdown signal received");
    let _ = shutdown_tx.send(true);

    // Drain: HTTP first, then the workers, all bounded by one 10 s deadline (legacy `shutdownCtx`).
    let drained = tokio::time::timeout(SHUTDOWN_GRACE, async {
        match server.await {
            Ok(Err(error)) => tracing::error!(error = %error, "http shutdown error"),
            Err(error) => tracing::error!(error = %error, "http server task failed"),
            Ok(Ok(())) => {}
        }
        for worker in workers {
            let _ = worker.await;
        }
    })
    .await;
    gauges.abort();
    match drained {
        Ok(()) => tracing::info!("background workers drained"),
        Err(_) => tracing::warn!("background workers drain timed out"),
    }
    db.close().await;
    tracing::info!("notification-svc stopped");
    Ok(())
}

async fn prune(env: &Env, dry_run: bool) -> Result<bool, String> {
    let config = Config::from_env(env).map_err(|e| e.to_string())?;
    init_logging(&config)?;
    // The job connects and prunes; it does not migrate.
    let db = Db::connect(&db_config(&config))
        .await
        .map_err(|e| format!("connect failed: {e}"))?;
    let ok = notification_svc::prune::run(&db, dry_run).await;
    db.close().await;
    Ok(ok)
}

fn main() -> ExitCode {
    let env = Env::from_process();
    let arguments: Vec<String> = std::env::args().collect();
    let program = arguments
        .first()
        .and_then(|a| std::path::Path::new(a).file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_owned();
    let mode = arguments.get(1).map(String::as_str);
    if mode == Some("healthcheck") {
        return healthcheck(notification_svc::config::PORT);
    }
    let prune_mode = program == "prune-event-tables" || mode == Some("prune-event-tables");
    let dry_run = arguments
        .iter()
        .skip(1)
        .any(|a| a == "--dry-run" || a == "-dry-run");
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(error) => {
            eprintln!("notification-svc: runtime initialization failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    if prune_mode {
        return match runtime.block_on(prune(&env, dry_run)) {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::FAILURE,
            Err(error) => {
                eprintln!("notification-svc: prune failed: {error}");
                ExitCode::FAILURE
            }
        };
    }
    match runtime.block_on(run(&env)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // Logging may not be initialised yet (config failure), so this goes to stderr too.
            eprintln!("notification-svc: startup/runtime failed: {error}");
            ExitCode::FAILURE
        }
    }
}
