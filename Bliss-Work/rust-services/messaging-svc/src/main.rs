//! messaging-svc entrypoint (`cmd/server/main.go`): config, cryptor (fails closed), database + migrations (same ledger
//! and lock key as the Go runner), forced-RLS startup check, optional read cache, authenticator, background workers
//! (outbox poller, `auth.events` consumer, task projector, backlog gauges), HTTP server and ordered shutdown.
//!
//! `messaging-svc healthcheck` probes `/readyz` on the loopback port (the Go image used `wget`).
//!
//! Not ported at boot: read replica pool (the ported routes read the primary only; the variable is accepted and
//! ignored with a log line), OpenTelemetry tracing, LiveKit, previews, maps, call sweepers.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::net::{SocketAddr, TcpStream};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use bliss_config::Env;
use bliss_db::config::PrivilegedRolePolicy;
use bliss_db::{Db, DbConfig};
use messaging_svc::app::{AppState, build_authenticator, build_cache, default_limiter, router};
use messaging_svc::config::Config;
use messaging_svc::consumer::{AuthConsumerConfig, spawn as spawn_auth_consumer};
use messaging_svc::middleware::CorsConfig;
use messaging_svc::outbox_poller::OutboxPoller;
use messaging_svc::store::Store;
use messaging_svc::task_projector::{TaskProjectorConfig, spawn as spawn_task_projector};
use messaging_svc::{crypto_boundary, metrics, slog};
use serde_json::json;
use tokio::net::TcpListener;
use tokio::sync::watch;

const MIGRATION_LOCK_KEY: &str = "taskboard:migrations";

/// The org tables `0007_rls.sql` forces RLS on (`conversations` ... `user_projection`).
const FORCED_RLS_TABLES: [&str; 14] = [
    "conversations",
    "conversation_members",
    "messages",
    "channels",
    "channel_members",
    "channel_messages",
    "channel_member_history",
    "threads",
    "thread_members",
    "inbox_items",
    "message_forwards",
    "attachments",
    "org_keys",
    "user_projection",
];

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

async fn connect_with_retry(config: &DbConfig) -> Result<Db, String> {
    let mut last = String::new();
    for attempt in 1..=30 {
        match Db::connect(config).await {
            Ok(db) => return Ok(db),
            Err(error) => {
                last = error.to_string();
                slog::warn(
                    "db not ready, retrying",
                    &[("attempt", json!(attempt)), ("err", json!(last))],
                );
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }
    Err(format!("db connect failed: {last}"))
}

async fn run() -> Result<(), String> {
    let env = Env::from_process();
    tracing_subscriber::fmt()
        .json()
        .try_init()
        .map_err(|error| error.to_string())?;
    let config = Config::from_env(&env).map_err(|error| format!("config load failed: {error}"))?;

    let metrics_handle = metrics::install_recorder()
        .map_err(|error| format!("metrics recorder initialization failed: {error}"))?;
    metrics::preinit();
    bliss_db::describe_metrics();

    // At-rest column encryption, built once; fails closed on misconfiguration (BW2-03 boundary).
    let cryptor = Arc::new(
        crypto_boundary::build(&config.data)
            .map_err(|error| format!("cryptor init failed: {error}"))?,
    );

    let mut db_config = DbConfig::new("messaging-svc", config.database_url.clone());
    db_config.privileged_role = if config.tb_env == "development" {
        PrivilegedRolePolicy::Warn
    } else {
        PrivilegedRolePolicy::Refuse
    };
    let db = connect_with_retry(&db_config).await?;
    bliss_db::migrate::run_with_lock_key(
        &db,
        std::path::Path::new(&config.migrations_dir),
        MIGRATION_LOCK_KEY,
    )
    .await
    .map_err(|error| format!("migrations failed: {error}"))?;
    slog::info("migrations applied", &[]);
    db.require_forced_rls(&FORCED_RLS_TABLES)
        .await
        .map_err(|error| format!("messaging-svc RLS startup check failed: {error}"))?;
    if !config.database_replica_url.is_empty() {
        slog::warn(
            "MESSAGING_DATABASE_REPLICA_URL is set but the Rust service reads the primary only",
            &[],
        );
    }
    let _pool_gauges = db.spawn_pool_gauges(Duration::from_secs(15));

    let cache = build_cache(&config.redis_url)?;
    if cache.is_none() {
        slog::warn(
            "REDIS_URL is not set — no read cache. Every name lookup on the message send path goes to the Postgres primary.",
            &[],
        );
    }
    let auth = Arc::new(build_authenticator(&config)?);
    let limiter = default_limiter(&config);
    limiter.spawn_sweeper();
    slog::warn(
        "rate limits are PER POD (the fleet-wide Redis bucket is not ported yet): with N replicas a caller's real allowance is N times the configured one",
        &[],
    );

    // Attachment storage: prove the volume is writable at boot (a read-only mount fails here, not on a user's first upload).
    let blobs = messaging_svc::media::BlobStore::new(&config.media.root);
    blobs
        .ensure_ready()
        .await
        .map_err(|error| format!("media blob store init failed: {error}"))?;
    slog::info(
        "media blob store ready",
        &[("backend", json!(config.media.backend))],
    );
    let signer = messaging_svc::media::Signer::new(&config.media.url_secret)?;

    if config.maps.api_key.is_empty() {
        slog::info(
            "static map thumbnails disabled (MAPS_STATIC_API_KEY unset); shared locations will render as a coordinates card",
            &[],
        );
    }
    let maps = messaging_svc::maps::MapsState::new(config.maps.clone())?;
    // In-app Office previews: off unless CONVERTER_URL names the Office Document Sandbox (services/doc-converter).
    let preview = if config.preview.converter_url.is_empty() {
        None
    } else {
        let service = messaging_svc::preview::PreviewService::new(blobs.clone(), &config.preview)?;
        slog::info(
            "document previews enabled",
            &[("max_in_flight", json!(config.preview.max_in_flight))],
        );
        Some(service)
    };

    let livekit = messaging_svc::livekit::LiveKit::new(&config.livekit)?;
    if livekit.is_some() {
        slog::info(
            "group calling enabled",
            &[("sfu", json!(config.livekit.url))],
        );
    } else {
        slog::warn(
            "group calling disabled — LIVEKIT_* not set; 1:1 calls still work",
            &[],
        );
    }
    messaging_svc::metrics::preregister_call_metrics();

    let store = Store::new(db.clone(), Arc::clone(&cryptor), cache);
    if !store.zones.is_configured() {
        slog::warn(
            "recurring meetings are disabled: no time-zone resolver is configured (owner decision D-T1); one-off meetings and every other call route work",
            &[],
        );
    }
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let outbox = OutboxPoller::new(
        db.clone(),
        config.kafka_brokers.clone(),
        config.kafka_security.clone(),
        config.database_url.clone(),
        config.outbox_poll_interval_ms,
        config.outbox_listen,
    )
    .spawn(shutdown_rx.clone());
    let consumer = spawn_auth_consumer(
        store.clone(),
        AuthConsumerConfig {
            brokers: config.kafka_brokers.clone(),
            security: config.kafka_security.clone(),
            media_root: config.media.root.clone(),
        },
        shutdown_rx.clone(),
    );
    let projector = spawn_task_projector(
        store.clone(),
        TaskProjectorConfig {
            brokers: config.kafka_brokers.clone(),
            security: config.kafka_security.clone(),
        },
        shutdown_rx.clone(),
    );
    messaging_svc::store::calls_sweep::set_reconnect_grace_seconds(
        config.call_reconnect_grace_seconds,
    );
    messaging_svc::store::calls_sweep::set_presence_reconcile(config.call_presence_reconcile);
    // Both call sweepers run in EVERY replica on purpose: their claims are `FOR UPDATE SKIP LOCKED`.
    let call_sweeper = messaging_svc::calls_sweeper::spawn_call_sweeper(
        store.clone(),
        livekit.clone(),
        shutdown_rx.clone(),
    );
    let ring_sweeper = messaging_svc::calls_sweeper::spawn_ring_sweeper(
        store.clone(),
        livekit.clone(),
        shutdown_rx.clone(),
    );
    let gauges = metrics::spawn_backlog_gauges(db.clone(), shutdown_rx);

    // Caps meeting length by the org's subscription (auth-svc is the source of truth).
    let meeting_limits = Arc::new(messaging_svc::meeting_limits::MeetingLimiter::from_config(
        &config.meeting_limits,
    )?);
    let state = AppState {
        store,
        internal_token: Arc::from(config.internal_token.as_str()),
        image_tag: Arc::from(config.image_tag.as_str()),
        media_root: Arc::from(config.media.root.as_str()),
        upload_ttl_seconds: config.media.upload_ttl_seconds as f64,
        media_max_bytes: config.media.max_bytes,
        media_org_daily_bytes: config.media.org_daily_bytes,
        media_url_ttl_seconds: config.media.url_ttl_seconds,
        blobs,
        signer,
        auth: Arc::clone(&auth),
        metrics: metrics_handle,
        limiter: Arc::clone(&limiter),
        preview,
        preview_cfg: config.preview.clone(),
        maps,
        livekit,
        meeting_limits: Some(meeting_limits),
    };
    let app = router(
        state,
        auth,
        limiter,
        CorsConfig {
            web_origin: config.web_origin.clone(),
        },
    );
    let listener = TcpListener::bind(("0.0.0.0", config.port))
        .await
        .map_err(|error| format!("cannot listen on port {}: {error}", config.port))?;
    slog::info(
        "messaging-svc listening",
        &[("addr", json!(format!("0.0.0.0:{}", config.port)))],
    );
    let served = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .map_err(|error| error.to_string());

    slog::info("shutting down", &[]);
    let _ = shutdown_tx.send(true);
    // Workers must stop touching the pool before it closes; bounded like the Go 10 s shutdown context.
    let stopped = tokio::time::timeout(Duration::from_secs(10), async {
        let _ = outbox.await;
        let _ = consumer.await;
        let _ = projector.await;
        let _ = call_sweeper.await;
        let _ = ring_sweeper.await;
        let _ = gauges.await;
    })
    .await;
    match stopped {
        Ok(()) => slog::info("workers stopped cleanly", &[]),
        Err(_) => slog::warn("workers did not stop in time; exiting anyway", &[]),
    }
    db.close().await;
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
        .get("MESSAGING_PORT")
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(8004);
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
                eprintln!("messaging-svc: startup/runtime failed: {error}");
                ExitCode::FAILURE
            }
        },
        Err(error) => {
            eprintln!("messaging-svc: runtime initialization failed: {error}");
            ExitCode::FAILURE
        }
    }
}
