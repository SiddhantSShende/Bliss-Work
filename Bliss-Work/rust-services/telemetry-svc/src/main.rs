use std::net::SocketAddr;
use std::net::TcpStream;
use std::process::ExitCode;
use std::time::Duration;

use axum::extract::State as AxumState;
use axum::{Json, Router, routing::get};
use bliss_auth::authenticate::Authenticator;
use bliss_auth::jwks::{HttpJwksFetcher, JwksCache, JwksConfig};
use bliss_authz::{AuthzGuard, FailFastPolicy, GuardOptions};
use bliss_config::Env;
use bliss_db::config::PrivilegedRolePolicy;
use bliss_db::system::SystemPurpose;
use bliss_db::{Db, DbConfig};
use bliss_error::ApiError;
use bliss_redis::Redis;
use serde_json::{Value, json};
use std::sync::Arc;
use telemetry_svc::api::{self, ApiState, AuthFlow};
use telemetry_svc::config::Config;
use tokio::net::TcpListener;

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

#[derive(Clone)]
struct State {
    db: Db,
    api: ApiState,
    image_tag: String,
    metrics: metrics_exporter_prometheus::PrometheusHandle,
}

async fn health(AxumState(state): AxumState<State>) -> Json<Value> {
    Json(json!({"status":"ok","version":state.image_tag}))
}

/// Legacy `readyz`: a 3 s `SELECT 1`; any failure is `HTTPException(503, "database unavailable")`, which the service's
/// handler renders as the `{"error": ...}` envelope (not a bare status).
async fn ready(AxumState(state): AxumState<State>) -> Result<Json<Value>, ApiError> {
    let unavailable = |error: &dyn std::fmt::Display| {
        tracing::warn!(error = %error, "readiness_check_failed");
        ApiError::new(503, "database unavailable")
    };
    let check = async {
        let mut tx = state
            .db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(|error| unavailable(&error))?;
        sqlx::query("SELECT 1")
            .execute(tx.conn())
            .await
            .map_err(|error| unavailable(&error))?;
        tx.commit().await.map_err(|error| unavailable(&error))?;
        Ok::<(), ApiError>(())
    };
    tokio::time::timeout(Duration::from_secs(3), check)
        .await
        .map_err(|_| unavailable(&"timed out after 3s"))??;
    Ok(Json(json!({"status":"ready"})))
}

async fn metrics(AxumState(state): AxumState<State>) -> impl axum::response::IntoResponse {
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "text/plain; version=0.0.4",
        )],
        state.metrics.render(),
    )
}

fn app(state: State) -> Router {
    let api_router = api::router(state.api.clone());
    let api_state = state.api.clone();
    let routes = Router::new()
        .route("/healthz", get(health))
        .route("/readyz", get(ready))
        .route("/metrics", get(metrics))
        .with_state(state)
        .merge(api_router);
    // Legacy middleware stack (CORS, security headers, request id, body cap, principal, rate limit, JSON 404/405) ...
    let routes = telemetry_svc::http_layer::wrap(routes, &api_state);
    // ... and the metrics layer LAST, so it is the outermost and counts the 401/413/429 those layers answer.
    bliss_http_metrics::instrument(routes)
}

/// JSON logs at the level `LOG_LEVEL` names (legacy: an unknown name means INFO).
fn init_logging(config: &Config) -> Result<(), String> {
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(tracing_subscriber::EnvFilter::new(config.log_directive()))
        .try_init()
        .map_err(|error| error.to_string())
}

async fn run() -> Result<(), String> {
    let env = Env::from_process();
    let config = Config::from_env(&env).map_err(|error| error.to_string())?;
    init_logging(&config)?;
    // W3C traceparent propagation, gated exactly like the legacy `setup_tracing` (endpoint set and non-empty).
    telemetry_svc::trace::enable(&config.otel_endpoint);
    if telemetry_svc::trace::enabled() {
        tracing::info!(
            endpoint = %config.otel_endpoint,
            "tracing_context_propagation_enabled (spans are not exported by this build)"
        );
    }
    let mut db_config = DbConfig::new("telemetry-svc", config.database_url.clone());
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
        .map_err(|error| format!("telemetry-svc migrations failed: {error}"))?;
    db.require_forced_rls(&[
        "activity_events",
        "activity_sessions",
        "user_sessions",
        "activity_daily",
        "app_usage_daily",
        "site_usage_daily",
        "org_keys",
        "ingest_tokens",
        "beacon_batches",
        "activity_intervals",
        "org_tracking_settings",
        "meeting_stints",
        // NOT `meeting_sync_state`: it has no org_id and legacy 0014 deliberately gives it no RLS ("system-owned,
        // read and written under the service's bypass"); listing it would make this check refuse to start.
        "activity_devices",
        "activity_ingest_counters",
        "client_event_claims",
    ])
    .await
    .map_err(|error| format!("telemetry-svc RLS startup check failed: {error}"))?;
    let mut guard_options = GuardOptions::new("telemetry-svc");
    guard_options.policy = FailFastPolicy::RearmOnReject;
    let guard = AuthzGuard::<Redis>::build(&config.authz_redis_url, &config.tb_env, guard_options)
        .map_err(|error| format!("authorization guard configuration failed: {error}"))?;
    let jwks = JwksCache::new(
        HttpJwksFetcher::new(&config.jwks_url, Duration::from_secs(3)),
        JwksConfig::default(),
    );
    let auth: AuthFlow = Authenticator::new(jwks, guard, config.jwt_issuer.clone());
    let task_client = api::task_client()?;
    let metrics = bliss_http_metrics::install_recorder()
        .map_err(|error| format!("metrics recorder initialization failed: {error}"))?;

    let kek = bliss_crypto::DevKekProvider::new(
        &config.data_kek_passphrase,
        config.data_kek_salt.as_bytes(),
        1,
    )
    .map_err(|error| error.to_string())?;
    let cryptor = bliss_crypto::Cryptor::new(
        kek,
        bliss_crypto::pg::PgDekStore,
        bliss_crypto::BlindIndexKey::from_secret(&config.data_blind_index_key),
        bliss_crypto::DEFAULT_CACHE_TTL,
    );
    let cryptor = Arc::new(cryptor);
    let mut api_state = ApiState::from_config(db.clone(), Arc::new(auth), task_client, &config);
    api_state.cryptor = Some(Arc::clone(&cryptor));

    let state = State {
        db: db.clone(),
        api: api_state,
        image_tag: config.image_tag.clone(),
        metrics,
    };
    let listener = TcpListener::bind(("0.0.0.0", config.port))
        .await
        .map_err(|error| format!("cannot listen on port {}: {error}", config.port))?;

    // In-process workers: server-observed activity from Kafka, the session sweeper and the roller.
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let worker_settings = Arc::new(config.worker_settings());
    let consumer = telemetry_svc::consumer::spawn_consumer(
        telemetry_svc::consumer::ConsumerDeps {
            db: db.clone(),
            cryptor: Arc::clone(&cryptor),
            limits: state.api.limits,
        },
        config.kafka_brokers.clone(),
        config.kafka_security.clone(),
        shutdown_rx.clone(),
    );
    let sweeper = telemetry_svc::workers::spawn_sweeper(
        db.clone(),
        Arc::clone(&worker_settings),
        shutdown_rx.clone(),
    );
    let roller = telemetry_svc::workers::spawn_roller(
        db.clone(),
        Arc::clone(&worker_settings),
        telemetry_svc::meeting_sync::client()?,
        config.meeting_sync(),
        shutdown_rx,
    );
    tracing::info!(port = config.port, "telemetry_svc_started");
    let server = axum::serve(
        listener,
        app(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal());
    let served = server.await.map_err(|error| error.to_string());

    // Stop the workers (each finishes its in-flight batch or tick), then close the pool.
    let _ = shutdown_tx.send(true);
    for (name, handle) in [
        ("consumer", consumer),
        ("sweeper", sweeper),
        ("roller", roller),
    ] {
        if let Err(error) = handle.await {
            tracing::error!(worker = name, error = %error, "worker_shutdown_failed");
        }
    }
    db.close().await;
    tracing::info!("telemetry_svc_stopped");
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

/// `telemetry-svc rollup [--day=YYYY-MM-DD|yesterday | --from=YYYY-MM-DD --to=YYYY-MM-DD]` and
/// `telemetry-svc prune [--dry-run]`: the maintenance jobs the legacy service ran as `python -m app.jobs.*`
/// from a scheduler. They connect and run; they do not migrate. A prune that refuses because a day was never
/// rolled up exits NON-ZERO so the scheduler goes red.
async fn job(arguments: &[String]) -> Result<(), String> {
    use chrono::{Days, NaiveDate, Utc};
    let env = Env::from_process();
    let config = Config::from_env(&env).map_err(|error| error.to_string())?;
    init_logging(&config)?;
    let mut db_config = DbConfig::new("telemetry-svc", config.database_url.clone());
    db_config.privileged_role = if config.tb_env.eq_ignore_ascii_case("development") {
        PrivilegedRolePolicy::Warn
    } else {
        PrivilegedRolePolicy::Refuse
    };
    let db = Db::connect(&db_config)
        .await
        .map_err(|error| format!("database connection refused: {error}"))?;
    let settings = config.worker_settings();
    let flag = |name: &str| {
        arguments.iter().find_map(|argument| {
            argument
                .strip_prefix(&format!("--{name}="))
                .map(str::to_owned)
        })
    };
    let result = match arguments.first().map(String::as_str) {
        Some("prune") => {
            let dry_run = arguments.iter().any(|argument| argument == "--dry-run");
            telemetry_svc::workers::prune(&db, &settings, dry_run)
                .await
                .map(|_| ())
                .map_err(|error| error.to_string())
        }
        Some("rollup") => {
            let today = Utc::now().date_naive();
            let parse = |text: &str| {
                NaiveDate::parse_from_str(text, "%Y-%m-%d")
                    .map_err(|error| format!("invalid date {text}: {error}"))
            };
            let days: Result<Vec<NaiveDate>, String> = match (flag("day"), flag("from"), flag("to"))
            {
                (Some(day), _, _) if day == "yesterday" => {
                    Ok(vec![today.checked_sub_days(Days::new(1)).unwrap_or(today)])
                }
                (Some(day), _, _) => parse(&day).map(|day| vec![day]),
                (None, Some(from), Some(to)) => parse(&from).and_then(|from| {
                    let to = parse(&to)?;
                    Ok((0..=(to - from).num_days().max(-1))
                        .filter_map(|offset| from.checked_add_days(Days::new(offset as u64)))
                        .collect())
                }),
                _ => Ok(vec![today.checked_sub_days(Days::new(1)).unwrap_or(today)]),
            };
            match days {
                Ok(days) => {
                    let mut outcome = Ok(());
                    for day in days {
                        if let Err(error) =
                            telemetry_svc::workers::rollup_day(&db, &settings, day).await
                        {
                            outcome = Err(error.to_string());
                            break;
                        }
                    }
                    outcome
                }
                Err(error) => Err(error),
            }
        }
        _ => Err(
            "usage: telemetry-svc rollup [--day=...|--from=... --to=...] | prune [--dry-run]"
                .to_owned(),
        ),
    };
    db.close().await;
    result
}

fn main() -> ExitCode {
    let env = Env::from_process();
    let port = env
        .get_ci("PORT")
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(8006);
    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        return healthcheck(port);
    }
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if matches!(
        arguments.first().map(String::as_str),
        Some("rollup" | "prune")
    ) {
        return match tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => match runtime.block_on(job(&arguments)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("telemetry-svc: job failed: {error}");
                    ExitCode::FAILURE
                }
            },
            Err(error) => {
                eprintln!("telemetry-svc: runtime initialization failed: {error}");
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
                eprintln!("telemetry-svc: startup/runtime failed: {error}");
                ExitCode::FAILURE
            }
        },
        Err(error) => {
            eprintln!("telemetry-svc: runtime initialization failed: {error}");
            ExitCode::FAILURE
        }
    }
}
