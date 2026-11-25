//! auth-svc binary: `auth-svc` (serve), `auth-svc healthcheck` (container HEALTHCHECK against `/readyz`) and the operational jobs
//! `auth-svc <prune-refresh-tokens|prune-event-tables|redact-expired-secrets|expire-pending-secrets-once|warn-expiring-org-deletions> [--dry-run]`
//! (see `jobs.rs`; each connects to the database, does its work and exits, as the legacy `python -m app.jobs.*` entrypoints), plus
//! `auth-svc billing-sync [--check [--max-age-minutes N]]` (`billing_sync.rs`) and
//! `auth-svc grant-complimentary <grant|revoke|show> --org-id ID ...` (`complimentary.rs`; platform-owner CLI, no HTTP route).
//!
//! Startup order mirrors the legacy lifespan: migrations (advisory-locked ledger), RLS check, signing key load (fail fast),
//! cryptor build (fail fast on a bad KEK / blind-index secret), production warnings, outbox poller, authz reconcile loop.
//! Also started, as in the legacy lifespan: the routing consumer (only with a configured peer), the capacity reporter and the audit-archive exporter.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::net::{SocketAddr, TcpStream};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use auth_svc::authz_publish::Publisher;
use auth_svc::config::Settings;
use auth_svc::events::{KafkaSink, Poller};
use auth_svc::keys::SigningKeys;
use auth_svc::password::HashParams;
use auth_svc::ratelimit::RateLimiter;
use auth_svc::state::{AppState, build_cryptor};
use auth_svc::{adminsrc, captcha, jobs, middleware, routes};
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
        use std::io::{Read, Write};
        let address = SocketAddr::from(([127, 0, 0, 1], port));
        let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        stream.set_write_timeout(Some(Duration::from_secs(2)))?;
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

fn configure_logging(level: &str) -> Result<(), String> {
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(EnvFilter::try_new(level).map_err(|_| "invalid LOG_LEVEL")?)
        .try_init()
        .map_err(|e| e.to_string())
}

/// Everything the HTTP layer and the notice job need. Fails fast if the signing key cannot be loaded or the cryptor is misconfigured.
fn build_state(settings: Settings, db: &Db) -> Result<AppState, String> {
    let keys = Arc::new(SigningKeys::load(&settings).map_err(|e| e.to_string())?);
    let cryptor = Arc::new(build_cryptor(&settings).map_err(|e| e.to_string())?);
    if settings.internal_token.is_empty() {
        tracing::warn!(
            detail = "internal service endpoints will reject all callers",
            "auth_internal_token_unset"
        );
    }
    if settings.web_origin.starts_with("https://") && !settings.cookie_secure {
        tracing::warn!(
            detail = "set COOKIE_SECURE=true so refresh cookies are TLS-only",
            "cookie_secure_false_behind_tls"
        );
    }
    let mut guard_options = GuardOptions::new("auth-svc");
    guard_options.allow_admins = true;
    guard_options.policy = FailFastPolicy::RearmOnReject;
    let guard =
        AuthzGuard::<Redis>::build(&settings.authz_redis_url, &settings.tb_env, guard_options)
            .map_err(|e| format!("authorization guard configuration failed: {e}"))?;
    let jwks = JwksCache::new(
        HttpJwksFetcher::new(&settings.jwks_url, Duration::from_secs(3)),
        JwksConfig::default(),
    );
    let publisher = Arc::new(Publisher::build(
        db.clone(),
        &settings.authz_redis_url,
        settings.production(),
    )?);
    let metrics = bliss_http_metrics::install_recorder()
        .map_err(|e| format!("metrics recorder initialization failed: {e}"))?;
    auth_svc::routes::billing::init_webhook_metrics();
    let limiter = RateLimiter::new(
        &settings.sensitive_limiter_redis_url(),
        &settings.default_limiter_storage_uri(),
    );
    let captcha_store = captcha::Store::new(&settings);
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;
    let hash_params = HashParams::from_settings(
        settings.argon2_time_cost,
        settings.argon2_memory_kib,
        settings.argon2_parallelism,
    );
    let admin = Arc::new(adminsrc::AdminSources::new(&settings));
    Ok(AppState {
        settings: Arc::new(settings),
        db: db.clone(),
        cryptor,
        keys,
        jwks: Arc::new(jwks),
        guard: Arc::new(guard),
        publisher,
        limiter: Arc::new(limiter),
        captcha: Arc::new(captcha_store),
        metrics,
        hash_params,
        http,
        admin,
    })
}

async fn run() -> Result<(), String> {
    let env = Env::from_process();
    let settings = Settings::from_env(&env).map_err(|e| e.to_string())?;
    configure_logging(&settings.log_level)?;
    tracing::info!("auth_svc_starting");

    let mut db_config = DbConfig::new("auth-svc", settings.auth_database_url.clone());
    db_config.privileged_role = if settings.tb_env.eq_ignore_ascii_case("development") {
        PrivilegedRolePolicy::Warn
    } else {
        PrivilegedRolePolicy::Refuse
    };
    // Legacy engine: pool 5 + overflow 5 (so 10), 30 min recycle, 30 s statement timeout: the `bliss-db` defaults.
    let db = Db::connect(&db_config)
        .await
        .map_err(|e| format!("database connection refused: {e}"))?;
    bliss_db::migrate::run(&db, std::path::Path::new(&settings.migrations_dir))
        .await
        .map_err(|e| format!("auth-svc migrations failed: {e}"))?;
    db.require_forced_rls(&[
        "orgs",
        "users",
        "user_roles",
        "invites",
        "audit_log",
        "org_keys",
        "user_tokens",
        "invite_batches",
    ])
    .await
    .map_err(|e| format!("auth-svc RLS startup check failed: {e}"))?;
    let _pool_metrics = db.spawn_pool_gauges(Duration::from_secs(15));

    let state = build_state(settings, &db)?;
    let publisher = Arc::clone(&state.publisher);
    let port = state.settings.port;
    let brokers: Vec<String> = state
        .settings
        .kafka_brokers
        .split(',')
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .map(str::to_owned)
        .collect();
    let kafka_security = state.settings.kafka_security.clone();

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let poller = Poller::new(
        db.clone(),
        KafkaSink::new(brokers.clone(), kafka_security.clone()),
    )
    .spawn(shutdown_rx.clone());
    // Cross-site routing: the consumer only applies events replicated FROM a peer, so it starts only when a peer is configured; the reporter always
    // runs (placement reads this site's own `site_capacity` row even single-site).
    let routing_consumer = (!state.settings.site_endpoint_map().is_empty()).then(|| {
        tokio::spawn(auth_svc::routing_workers::consume(
            db.clone(),
            brokers.clone(),
            kafka_security.clone(),
            state.settings.site_id.clone(),
            shutdown_rx.clone(),
        ))
    });
    if routing_consumer.is_none() {
        tracing::info!(
            detail = "no site_endpoints configured",
            "routing_consumer_skipped"
        );
    }
    let capacity_reporter = tokio::spawn(auth_svc::routing_workers::report(
        db.clone(),
        Arc::clone(&state.settings),
        shutdown_rx.clone(),
    ));
    let archive_task = tokio::spawn(auth_svc::archive::run(
        db.clone(),
        state.settings.audit_archive_database_url.clone(),
        shutdown_rx.clone(),
    ));
    let authz_task = publisher
        .enabled()
        .then(|| tokio::spawn(Arc::clone(&publisher).run(shutdown_rx.clone())));

    let app = middleware::apply(routes::router(state.clone()), state);
    let listener = TcpListener::bind(("0.0.0.0", port))
        .await
        .map_err(|e| format!("cannot listen on port {port}: {e}"))?;
    tracing::info!(port = port, "auth_svc_ready");
    let served = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .map_err(|e| e.to_string());

    let _ = shutdown_tx.send(true);
    if let Some(task) = authz_task {
        let _ = task.await;
    }
    let _ = archive_task.await;
    let _ = capacity_reporter.await;
    if let Some(task) = routing_consumer {
        let _ = task.await;
    }
    let _ = poller.await;
    db.close().await;
    tracing::info!("auth_svc_stopped");
    served
}

async fn run_job(command: &str, args: &[String]) -> Result<(), String> {
    let dry_run = args.iter().any(|a| a == "--dry-run");
    let env = Env::from_process();
    let settings = Settings::from_env(&env).map_err(|e| e.to_string())?;
    configure_logging(&settings.log_level)?;
    let mut db_config = DbConfig::new("auth-svc", settings.auth_database_url.clone());
    db_config.privileged_role = if settings.tb_env.eq_ignore_ascii_case("development") {
        PrivilegedRolePolicy::Warn
    } else {
        PrivilegedRolePolicy::Refuse
    };
    let db = Db::connect(&db_config)
        .await
        .map_err(|e| format!("database connection refused: {e}"))?;
    let result = match command {
        "prune-refresh-tokens" => jobs::prune_refresh_tokens(&db, dry_run).await.map(|n| {
            println!(
                "{} {n} refresh token(s)",
                if dry_run { "would delete" } else { "deleted" }
            );
        }),
        "prune-event-tables" => jobs::prune_event_tables(&db, dry_run).await,
        "redact-expired-secrets" => jobs::redact_expired_secrets(&db, dry_run).await.map(|n| {
            println!(
                "{} {n} outbox row(s)",
                if dry_run { "would redact" } else { "redacted" }
            );
        }),
        "expire-pending-secrets-once" => {
            jobs::expire_pending_secrets_once(&db, dry_run)
                .await
                .map(|(t, i)| {
                    println!(
                        "{} {t} token(s) and {i} invite(s)",
                        if dry_run { "would expire" } else { "expired" }
                    );
                })
        }
        "warn-expiring-org-deletions" => match build_state(settings, &db) {
            Ok(state) => routes::org::warn_expiring(&state, dry_run)
                .await
                .map(|n| println!("{n} org(s)"))
                .map_err(|e| e.to_string()),
            Err(e) => Err(e),
        },
        "billing-sync" => {
            // `billing-sync [--check [--max-age-minutes N]]`: argparse errors are exit code 2.
            let parsed = match auth_svc::billing_sync::parse_args(args) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("billing-sync: error: {e}");
                    db.close().await;
                    std::process::exit(2);
                }
            };
            if parsed.check {
                // The health check needs only the database (no signing keys, cryptor or Redis).
                let code = auth_svc::billing_sync::check(&db, parsed.max_age_minutes).await;
                db.close().await;
                std::process::exit(code?);
            }
            match build_state(settings, &db) {
                Ok(state) => {
                    let code = auth_svc::billing_sync::run(&state).await;
                    db.close().await;
                    std::process::exit(code);
                }
                Err(e) => Err(e),
            }
        }
        "grant-complimentary" => {
            // Owner-only provisioning of complimentary subscriptions. No HTTP route exists for this, by design.
            let cli = match auth_svc::complimentary::parse_cli(args) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!(
                        "{}\ngrant-complimentary: error: {e}",
                        auth_svc::complimentary::USAGE
                    );
                    db.close().await;
                    std::process::exit(2);
                }
            };
            match build_state(settings, &db) {
                Ok(state) => {
                    let code = auth_svc::complimentary::run_cli(&state, &cli).await;
                    db.close().await;
                    std::process::exit(code);
                }
                Err(e) => Err(e),
            }
        }
        "purge-orgs" => match build_state(settings, &db) {
            Ok(state) => jobs::purge_orgs(&state, dry_run).await.map(|n| {
                println!(
                    "{}: {n} org(s)",
                    if dry_run { "would purge" } else { "purged" }
                )
            }),
            Err(e) => Err(e),
        },
        "audit-reconcile" => {
            // Exit 0 consistent, 1 tampering evidence, 2 not configured (printed JSON as legacy).
            let url = settings.audit_archive_database_url.clone();
            if url.is_empty() {
                eprintln!("AUDIT_ARCHIVE_DATABASE_URL is not set");
                db.close().await;
                std::process::exit(2);
            }
            let org = args
                .iter()
                .position(|a| a == "--org")
                .and_then(|i| args.get(i + 1))
                .cloned();
            let anchor = args.iter().any(|a| a == "--anchor");
            let arc = auth_svc::archive::connect(&url).await.map_err(|e| e.0)?;
            let report = auth_svc::archive::reconcile(&db, &arc, org.as_deref())
                .await
                .map_err(|e| e.0);
            arc.close().await;
            let report = report?;
            let mut out = serde_json::json!({"ok": report.ok(), "orgs": report.orgs, "lagEntries": report.lag,
                "discrepancies": report.discrepancies.iter().map(auth_svc::archive::Discrepancy::to_json).collect::<Vec<_>>()});
            if anchor {
                out["anchors"] = serde_json::json!(report.anchors);
            }
            println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
            db.close().await;
            std::process::exit(if report.ok() { 0 } else { 1 });
        }
        other => Err(format!("unknown command: {other}")),
    };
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
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(8001);
    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        return healthcheck(port);
    }
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if let Some(command) = arguments.first().filter(|a| !a.starts_with('-')) {
        return match tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => match runtime.block_on(run_job(command, &arguments[1..])) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("auth-svc: {command} failed: {error}");
                    ExitCode::FAILURE
                }
            },
            Err(error) => {
                eprintln!("auth-svc: runtime initialization failed: {error}");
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
                eprintln!("auth-svc: startup/runtime failed: {error}");
                ExitCode::FAILURE
            }
        },
        Err(error) => {
            eprintln!("auth-svc: runtime initialization failed: {error}");
            ExitCode::FAILURE
        }
    }
}
