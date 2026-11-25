//! Process wiring: the Rust port of `app/__main__.py`.
//!
//! One process, two concurrent consumers (the legacy `asyncio.gather(invite_worker.run(), relay_worker.run())`).
//! ONE shutdown handler for SIGINT/SIGTERM stops BOTH (the legacy comment: `add_signal_handler` keeps a single
//! callback per signal, so registering one per worker silently dropped the first). On stop each consumer
//! finishes the message in hand, stops fetching, zeroes its stuck-consumer gauge and returns; the pool then
//! closes.
//!
//! Startup order: configuration (fail-closed in production) -> Kafka security -> SMTP transport (refuse to start
//! if this build has none) -> database (30 attempts, 2 s apart) -> migrations (locked, shared ledger with any
//! Python replica) -> heartbeats reset -> consumers. The legacy ran migrations from the relay consumer only;
//! doing them once up front removes the window where the invite worker's first claim could precede the schema.
//!
//! Not ported: OpenTelemetry spans (`setup_tracing`, Kafka `traceparent` extract/inject).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use bliss_config::Env;
use bliss_db::config::PrivilegedRolePolicy;
use bliss_db::{Db, DbConfig};
use bliss_kafka::security::SecurityConfig;
use tracing_subscriber::EnvFilter;

use crate::clients::{HttpAttachments, HttpIdentity, HttpProviderMail};
use crate::config::Settings;
use crate::dlq::KafkaDlq;
use crate::health::Heartbeats;
use crate::kafka_loop::KafkaParams;
use crate::mail::{SmtpMailer, build_transport};
use crate::pg_store::PgStore;
use crate::presence::RedisPresence;
use crate::relay::RelayConsumer;
use crate::stop::{StopTrigger, channel};
use crate::worker::EmailWorker;

/// `MIGRATION_LOCK_KEY` of `app/migrations.py`.
pub const MIGRATION_LOCK_KEY: &str = "taskboard:email-worker:migrations";

fn configure_logging(level: &str) -> Result<(), String> {
    let directive = match level.trim().to_ascii_lowercase().as_str() {
        "warning" => "warn".to_owned(),
        "critical" | "fatal" => "error".to_owned(),
        other => other.to_owned(),
    };
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(EnvFilter::try_new(directive).map_err(|_| "invalid LOG_LEVEL".to_owned())?)
        .try_init()
        .map_err(|e| e.to_string())
}

async fn connect_db(settings: &Settings) -> Result<Db, String> {
    let mut cfg = DbConfig::new("email-worker", settings.email_db_url.clone());
    // Legacy pools: invite worker 4, relay max(4, relay_max_concurrency // 2).
    let relay_pool = std::cmp::max(4, settings.relay_concurrency() / 2);
    cfg.max_connections = u32::try_from(4 + relay_pool).unwrap_or(12);
    cfg.privileged_role = if settings.tb_env.eq_ignore_ascii_case("development") {
        PrivilegedRolePolicy::Warn
    } else {
        PrivilegedRolePolicy::Refuse
    };
    // Retry briefly while Postgres warms up alongside the rest of the stack.
    let mut last = String::new();
    for attempt in 1..=30u32 {
        match Db::connect(&cfg).await {
            Ok(db) => return Ok(db),
            Err(e) => {
                last = e.to_string();
                tracing::warn!(attempt, error = %last, "db_connect_retry");
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    }
    Err(format!("could not connect to emaildb: {last}"))
}

async fn wait_for_signal(trigger: StopTrigger) {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let Ok(mut term) = signal(SignalKind::terminate()) else {
            return;
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = term.recv() => {},
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
    trigger.stop();
}

pub async fn run() -> Result<(), String> {
    let env = Env::from_process();
    let settings = Arc::new(Settings::from_env(&env).map_err(|e| e.to_string())?);
    configure_logging(&settings.log_level)?;
    crate::metrics::install_if_requested(&env)?;

    let security = SecurityConfig::from_env(&env).map_err(|e| e.to_string())?;
    let brokers = settings.broker_list();
    if brokers.is_empty() {
        return Err("invalid KAFKA_BROKERS".to_owned());
    }
    let kafka = KafkaParams { brokers, security };

    let transport = build_transport(&settings)?;
    let mailer = Arc::new(SmtpMailer::new(settings.smtp_from.clone(), transport));

    let db = connect_db(&settings).await?;
    let migrations_dir = env
        .get_ci("MIGRATIONS_DIR")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("/migrations"), PathBuf::from);
    bliss_db::migrate::run_with_lock_key(&db, &migrations_dir, MIGRATION_LOCK_KEY)
        .await
        .map_err(|e| format!("email-worker migrations failed: {e}"))?;
    let _pool_gauges = db.spawn_pool_gauges(Duration::from_secs(15));

    let heartbeats = Heartbeats::default();
    heartbeats.reset();

    let store = Arc::new(PgStore::new(db.clone()));
    let identity = Arc::new(HttpIdentity::new(
        &settings.auth_internal_base,
        &settings.auth_internal_token,
    )?);
    let provider = Arc::new(HttpProviderMail::new(
        &settings.integrations_internal_base,
        &settings.integrations_internal_token,
    )?);
    let attachments = Arc::new(HttpAttachments::new(
        &settings.messaging_internal_base,
        &settings.messaging_internal_token,
    )?);
    let presence = Arc::new(RedisPresence::open(&settings.redis_url)?);

    let (trigger, stop) = channel();
    tokio::spawn(wait_for_signal(trigger));

    let worker = EmailWorker::new(
        settings.clone(),
        store.clone(),
        store.clone(),
        mailer.clone(),
        identity.clone(),
        Arc::new(KafkaDlq::new(
            kafka.brokers.clone(),
            &settings.dlq_topic,
            kafka.security.clone(),
        )),
        heartbeats.clone(),
    );
    let relay = RelayConsumer::new(
        settings.clone(),
        store.clone(),
        store,
        mailer,
        identity,
        provider,
        attachments,
        presence,
        Arc::new(KafkaDlq::new(
            kafka.brokers.clone(),
            &settings.dlq_topic,
            kafka.security.clone(),
        )),
        heartbeats,
        stop.clone(),
    );

    tracing::info!(invite_group = %settings.consumer_group, relay_group = %settings.relay_consumer_group, "starting workers");
    tokio::join!(worker.run(kafka.clone(), stop), relay.run(kafka));
    db.close().await;
    tracing::info!("email_worker_stopped");
    Ok(())
}
