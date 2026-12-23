//! Background workers: the transactional-outbox publisher (`app/outbox.py`, `outbox_drain.py`)
//! and the `org.deleted` consumer (`app/org_consumer.py`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use bliss_db::Db;
use bliss_db::system::SystemPurpose;
use bliss_kafka::consumer::{Consumer, ReceivedMessage};
use bliss_kafka::producer::{Message, Producer};
use bliss_kafka::security::SecurityConfig;
use bliss_kafka::stuck::StuckTracker;
use bliss_outbox::OutboxTx;
use serde_json::Value;
use tokio::sync::{Mutex, watch};
use uuid::Uuid;

use crate::app::IntegrationCryptor;

// ── outbox ──────────────────────────────────────────────────────────────────────────────────

pub const OUTBOX_LOCK_KEY: &str = "taskboard:integrations:outbox-drain";
const OUTBOX_POLL: Duration = Duration::from_millis(500);
const OUTBOX_BACKOFF_MAX: Duration = Duration::from_secs(30);
pub const MAX_PUBLISH_BYTES: usize = 1 << 20;
pub const MAX_PUBLISH_ATTEMPTS: i32 = 600;
const BATCH: i64 = 100;
const DEAD_LETTER_METRIC: &str = "outbox_dead_lettered_total";

/// Where one outbox row is sent. A trait so tests can record or fail without a broker; the
/// production implementation is a real `bliss-kafka` producer.
pub trait Publish: Send + Sync {
    fn publish(
        &self,
        topic: &str,
        key: &[u8],
        payload: &[u8],
    ) -> impl Future<Output = Result<(), String>> + Send;
}

pub struct KafkaPublisher {
    brokers: Vec<String>,
    security: SecurityConfig,
    producers: Mutex<HashMap<String, Arc<Producer>>>,
    trace_headers: bool,
}

impl KafkaPublisher {
    pub fn new(brokers: Vec<String>, security: SecurityConfig) -> Self {
        Self {
            brokers,
            security,
            producers: Mutex::new(HashMap::new()),
            trace_headers: false,
        }
    }

    /// Legacy tracing-on behaviour (owner decision D-I8): a fresh W3C `traceparent` per record, only when
    /// `OTEL_EXPORTER_OTLP_ENDPOINT` is set. Default (and the legacy default): no headers.
    pub fn with_trace_headers(mut self, enabled: bool) -> Self {
        self.trace_headers = enabled;
        self
    }
}

impl Publish for KafkaPublisher {
    async fn publish(&self, topic: &str, key: &[u8], payload: &[u8]) -> Result<(), String> {
        let mut producers = self.producers.lock().await;
        if !producers.contains_key(topic) {
            // Lazy: constructing a producer never connects, so a broker that is down at boot (a
            // reboot races the broker) delays publishing instead of crash-looping the service.
            producers.insert(
                topic.to_owned(),
                Arc::new(
                    Producer::new(
                        self.brokers.clone(),
                        topic.to_owned(),
                        self.security.clone(),
                    )
                    .client_id("integrations-svc-outbox")
                    // Legacy producer is Python/aiokafka (murmur2); see bliss-kafka partitioner.
                    .partitioner(bliss_kafka::partitioner::Partitioner::Murmur2),
                ),
            );
        }
        let producer = producers
            .get(topic)
            .ok_or_else(|| "Kafka producer construction failed".to_owned())?
            .clone();
        drop(producers);
        // The legacy sends no Kafka headers unless OpenTelemetry tracing is enabled
        // (`OTEL_EXPORTER_OTLP_ENDPOINT`); then `inject_headers()` adds `traceparent` of a fresh PRODUCER span.
        let message = [Message {
            key: key.to_vec(),
            value: payload.to_vec(),
        }];
        let result = if self.trace_headers
            && let Some(traceparent) = crate::trace::new_traceparent()
        {
            producer
                .publish_with_headers(
                    &message,
                    &[bliss_kafka::producer::Header {
                        key: "traceparent".to_owned(),
                        value: traceparent.into_bytes(),
                    }],
                )
                .await
        } else {
            producer.publish(&message).await
        };
        result.map_err(|e| e.to_string())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum WorkerError {
    #[error("database: {0}")]
    Database(String),
    #[error("broker: {0}")]
    Broker(String),
}

fn db_err(e: impl std::fmt::Display) -> WorkerError {
    WorkerError::Database(e.to_string())
}

pub struct OutboxWorker<P> {
    db: Db,
    publisher: P,
}

impl<P: Publish + 'static> OutboxWorker<P> {
    pub fn new(db: Db, publisher: P) -> Self {
        Self { db, publisher }
    }

    pub fn spawn(self, shutdown: watch::Receiver<bool>) -> tokio::task::JoinHandle<()> {
        tokio::spawn(self.run(shutdown))
    }

    async fn run(self, mut shutdown: watch::Receiver<bool>) {
        let mut backoff = OUTBOX_POLL;
        let mut failures = 0u32;
        tracing::info!("outbox_poller_started");
        while !*shutdown.borrow() {
            match self.drain_once().await {
                Ok(published) => {
                    if failures > 0 {
                        tracing::info!(after_failures = failures, "outbox_poll_recovered");
                    }
                    failures = 0;
                    backoff = OUTBOX_POLL;
                    if published == 0 && wait_for(&mut shutdown, OUTBOX_POLL).await {
                        break;
                    }
                }
                Err(error) => {
                    failures = failures.saturating_add(1);
                    // Full detail once, then a one-line warning every 10th repeat: a broker outage
                    // must not turn into the error storm the backoff exists to prevent.
                    if failures == 1 || failures.is_multiple_of(10) {
                        tracing::error!(error = %error, backoff_ms = backoff.as_millis(), consecutive_failures = failures, "outbox_poll_error");
                    }
                    if wait_for(&mut shutdown, backoff).await {
                        break;
                    }
                    backoff = backoff.saturating_mul(2).min(OUTBOX_BACKOFF_MAX);
                }
            }
        }
        tracing::info!("outbox_poller_stopped");
    }

    /// One drain cycle. One replica drains at a time (advisory lock): per-key ordering depends on
    /// it, because SKIP LOCKED alone would let a second replica publish a key's NEWER rows while
    /// the first is still retrying its OLDER ones.
    pub async fn drain_once(&self) -> Result<usize, WorkerError> {
        // One replica drains per cycle (B-AUTH-16, per-key publish order). The lock is session-level on a dedicated
        // connection, so NO transaction is open across the Kafka publish; leases still recover a crashed drainer's rows.
        let Some(lock) = self
            .db
            .try_session_advisory_lock(OUTBOX_LOCK_KEY)
            .await
            .map_err(db_err)?
        else {
            return Ok(0);
        };
        let result = self.drain_locked().await;
        lock.release().await;
        result
    }

    async fn drain_locked(&self) -> Result<usize, WorkerError> {
        let owner = format!(
            "integrations-svc-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        );
        let mut tx = self
            .db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(db_err)?;
        let rows = OutboxTx::claim_with_lease_tx(tx.conn(), BATCH, &owner)
            .await
            .map_err(db_err)?;
        if rows.is_empty() {
            tx.commit().await.map_err(db_err)?;
            return Ok(0);
        }
        let oversized: Vec<Uuid> = rows
            .iter()
            .filter(|r| r.payload.len() > MAX_PUBLISH_BYTES)
            .filter_map(|r| Uuid::parse_str(&r.id).ok())
            .collect();
        if !oversized.is_empty() {
            OutboxTx::quarantine_oversize(tx.conn(), &oversized, MAX_PUBLISH_BYTES)
                .await
                .map_err(db_err)?;
        }
        let skip: HashSet<Uuid> = oversized.iter().copied().collect();
        tx.commit().await.map_err(db_err)?;
        let mut published = Vec::new();
        let mut failed = None;
        for row in rows {
            let id = Uuid::parse_str(&row.id)
                .map_err(|_| db_err("outbox row has an invalid UUID primary key"))?;
            if skip.contains(&id) {
                continue;
            }
            let key = row.kafka_key.as_deref().unwrap_or_default();
            match self
                .publisher
                .publish(&row.topic, key.as_bytes(), row.payload.as_bytes())
                .await
            {
                Ok(()) => published.push(row.id),
                Err(error) => {
                    failed = Some((id, error));
                    break;
                }
            }
        }
        let mut completion = self
            .db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(db_err)?;
        let ids: Vec<Uuid> = published
            .iter()
            .filter_map(|id| Uuid::parse_str(id).ok())
            .collect();
        OutboxTx::mark_published_with_lease_tx(completion.conn(), &ids, &owner)
            .await
            .map_err(db_err)?;
        if let Some((id, error)) = &failed {
            let dead = OutboxTx::record_publish_failure_with_lease_tx(
                completion.conn(),
                *id,
                &owner,
                error,
                MAX_PUBLISH_ATTEMPTS,
            )
            .await
            .map_err(db_err)?;
            if dead {
                metrics::counter!(DEAD_LETTER_METRIC, "service" => "integrations-svc", "reason" => "poison").increment(1);
            }
        }
        completion.commit().await.map_err(db_err)?;
        if let Some((_, error)) = failed {
            return Err(WorkerError::Broker(error));
        }
        Ok(published.len())
    }

    pub async fn drain_once_legacy(&self) -> Result<usize, WorkerError> {
        let mut tx = self
            .db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(db_err)?;
        if !OutboxTx::try_advisory_lock(tx.conn(), OUTBOX_LOCK_KEY)
            .await
            .map_err(db_err)?
        {
            tx.rollback().await.map_err(db_err)?;
            return Ok(0);
        }
        let rows = OutboxTx::claim(tx.conn(), BATCH).await.map_err(db_err)?;
        if rows.is_empty() {
            tx.commit().await.map_err(db_err)?;
            return Ok(0);
        }
        // An oversized row is knowable from its length: split it out before producing, because a
        // producer that refuses one message refuses the request it travelled in.
        let oversized: Vec<Uuid> = rows
            .iter()
            .filter(|row| row.payload.len() > MAX_PUBLISH_BYTES)
            .filter_map(|row| Uuid::parse_str(&row.id).ok())
            .collect();
        if !oversized.is_empty() {
            let count = OutboxTx::quarantine_oversize(tx.conn(), &oversized, MAX_PUBLISH_BYTES)
                .await
                .map_err(db_err)?;
            metrics::counter!(DEAD_LETTER_METRIC, "service" => "integrations-svc", "reason" => "oversize")
                .increment(count);
        }
        let oversized_set: HashSet<Uuid> = oversized.iter().copied().collect();
        let mut published: Vec<Uuid> = Vec::new();
        let mut failed: Option<(Uuid, String)> = None;
        for row in rows {
            let id = Uuid::parse_str(&row.id)
                .map_err(|_| db_err("outbox row has an invalid UUID primary key"))?;
            if oversized_set.contains(&id) {
                continue;
            }
            let key = row.kafka_key.as_deref().unwrap_or_default();
            match self
                .publisher
                .publish(&row.topic, key.as_bytes(), row.payload.as_bytes())
                .await
            {
                Ok(()) => published.push(id),
                Err(error) => {
                    // Leave published_at NULL so it retries; stop the batch to keep per-key
                    // order. Only the refused row is charged an attempt - the rows behind it were
                    // never offered, and charging them dead-letters a whole batch together.
                    failed = Some((id, error));
                    break;
                }
            }
        }
        OutboxTx::mark_published(tx.conn(), &published)
            .await
            .map_err(db_err)?;
        let mut dead_lettered = false;
        if let Some((id, error)) = &failed {
            dead_lettered =
                OutboxTx::record_publish_failure(tx.conn(), *id, error, MAX_PUBLISH_ATTEMPTS)
                    .await
                    .map_err(db_err)?;
            if dead_lettered {
                metrics::counter!(DEAD_LETTER_METRIC, "service" => "integrations-svc", "reason" => "poison")
                    .increment(1);
            }
        }
        tx.commit().await.map_err(db_err)?;
        if !oversized.is_empty() {
            tracing::error!(
                count = oversized.len(),
                limit_bytes = MAX_PUBLISH_BYTES,
                "outbox_dead_lettered_oversize: events accepted but never published"
            );
        }
        if let Some((_, error)) = failed {
            if dead_lettered {
                tracing::error!(
                    attempts = MAX_PUBLISH_ATTEMPTS,
                    "outbox_dead_lettered_after_retries: events accepted but never published"
                );
            }
            return Err(WorkerError::Broker(error));
        }
        if !published.is_empty() {
            tracing::info!(count = published.len(), "outbox_published");
        }
        Ok(published.len())
    }
}

// ── org.deleted consumer ────────────────────────────────────────────────────────────────────

pub const ORG_TOPIC: &str = "auth.events";
/// Owner decision D-I9. Legacy `AIOKafkaConsumer(..., auto_offset_reset="latest")`; the shared consumer default is
/// `earliest`. `false` keeps the Rust default; flipping this one constant reproduces the legacy exactly (it only
/// matters for a consumer group with no committed offset; the purge is idempotent either way).
pub const ORG_CONSUMER_LEGACY_OFFSET_RESET: bool = false;

fn org_offset_reset() -> &'static str {
    if ORG_CONSUMER_LEGACY_OFFSET_RESET {
        "latest"
    } else {
        "earliest"
    }
}
pub const ORG_GROUP: &str = "integrations-svc";
const MAX_BATCH_SIZE: usize = 200;
const BATCH_LINGER: Duration = Duration::from_millis(250);
const RECONNECT_BASE: Duration = Duration::from_secs(1);
const RECONNECT_MAX: Duration = Duration::from_secs(30);

/// Children before parents: `provider_identities` and `provider_activity` reference a connection;
/// `oauth_states` is an in-flight record against one; `org_keys` goes last so the crypto-shred
/// completes only after everything encrypted under it is gone.
pub const PURGE_TABLES: [&str; 7] = [
    "provider_activity",
    "provider_identities",
    "oauth_states",
    "integration_connections",
    "provider_app_credentials",
    "message_send_attempts",
    "org_keys",
];

/// Delete one org's integration rows. Idempotent: a redelivery after a rebalance is a no-op.
pub async fn purge_org(
    db: &Db,
    cryptor: &IntegrationCryptor,
    org: Uuid,
) -> Result<BTreeMap<&'static str, u64>, WorkerError> {
    // Tombstone FIRST, in its own committed transaction (migration *_purged_orgs_guard): from here the database
    // refuses every INSERT / UPDATE that would put a row back for this org, so a delayed event, a background job
    // or a stale access token cannot recreate what the deletes below remove. Committed before the deletes so a
    // crash part-way leaves the org guarded AND still to be purged (the redelivered event finishes the job).
    let mut guard = db
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .map_err(|error| db_err(error))?;
    sqlx::query("INSERT INTO purged_orgs (org_id) VALUES ($1) ON CONFLICT (org_id) DO NOTHING")
        .bind(org)
        .execute(guard.conn())
        .await
        .map_err(|error| db_err(error))?;
    guard.commit().await.map_err(|error| db_err(error))?;
    let mut tx = db
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .map_err(db_err)?;
    let mut deleted = BTreeMap::new();
    for table in PURGE_TABLES {
        // Fixed table list (never input), so identifier formatting is safe.
        let result = sqlx::query(&format!("DELETE FROM {table} WHERE org_id = $1"))
            .bind(org)
            .execute(tx.conn())
            .await
            .map_err(db_err)?;
        if result.rows_affected() > 0 {
            deleted.insert(table, result.rows_affected());
        }
    }
    // The outbox has no org_id column; the event payload carries it. Published rows are plaintext JSON copies of what
    // the tables above held, and unpublished ones would announce changes to an organization that no longer exists.
    let outbox = sqlx::query("DELETE FROM outbox WHERE payload->>'orgId' = $1")
        .bind(org.to_string())
        .execute(tx.conn())
        .await
        .map_err(|error| db_err(error))?;
    if outbox.rows_affected() > 0 {
        deleted.insert("outbox", outbox.rows_affected());
    }
    tx.commit().await.map_err(db_err)?;
    tracing::warn!(org_id = %org, deleted = ?deleted, "org_purged");
    // org_keys is committed-gone: drop this process's cached plaintext DEK too, or the org stays
    // decryptable from memory until the cache TTL despite the crypto-shred.
    cryptor.purge_org(&org.to_string());
    Ok(deleted)
}

/// What an `auth.events` record asks of this service.
#[derive(Debug, PartialEq, Eq)]
pub enum OrgEvent {
    Ignore,
    InvalidOrg,
    Purge(Uuid),
}

/// Unrelated or malformed events are skipped: this consumer reads one event type off a topic full
/// of others, so "cannot parse" is the common case and never actionable here.
pub fn classify(raw: Option<&[u8]>) -> OrgEvent {
    let Some(raw) = raw.filter(|r| !r.is_empty()) else {
        return OrgEvent::Ignore;
    };
    let Ok(Value::Object(event)) = serde_json::from_slice::<Value>(raw) else {
        return OrgEvent::Ignore;
    };
    if event.get("type").and_then(Value::as_str) != Some("org.deleted") {
        return OrgEvent::Ignore;
    }
    let org = match event.get("orgId") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    };
    match Uuid::parse_str(&org) {
        Ok(id) => OrgEvent::Purge(id),
        Err(_) => OrgEvent::InvalidOrg,
    }
}

pub async fn handle_org_message(
    db: &Db,
    cryptor: &IntegrationCryptor,
    message: &ReceivedMessage,
) -> Result<(), WorkerError> {
    match classify(message.payload.as_deref()) {
        OrgEvent::Ignore => Ok(()),
        OrgEvent::InvalidOrg => {
            tracing::error!("org_purge_event_invalid_org_id");
            Ok(())
        }
        OrgEvent::Purge(org) => purge_org(db, cryptor, org).await.map(|_| ()),
    }
}

pub fn spawn_org_consumer(
    db: Db,
    cryptor: Arc<IntegrationCryptor>,
    brokers: Vec<String>,
    security: SecurityConfig,
    mut shutdown: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        // Observation only (stuck-consumer gauges the PythonConsumerStuckOnOneEvent alert reads; `for: 30m`): no
        // commit, retry or seek-back decision depends on it. ONE tracker spans reconnects; it is zeroed only on
        // deliberate shutdown.
        let mut stuck = StuckTracker::new("integrations-svc", ORG_GROUP);
        let mut attempt = 0u32;
        while !*shutdown.borrow() {
            let consumer = match Consumer::with_offset_reset(
                &brokers,
                ORG_GROUP,
                &[ORG_TOPIC],
                security.clone(),
                org_offset_reset(),
            ) {
                Ok(consumer) => consumer,
                Err(error) => {
                    attempt = attempt.saturating_add(1);
                    let delay = backoff(attempt - 1);
                    tracing::warn!(attempt, delay_ms = delay.as_millis(), error = %error, "org_consumer_connect_retry");
                    if wait_for(&mut shutdown, delay).await {
                        break;
                    }
                    continue;
                }
            };
            attempt = 0;
            tracing::info!(topic = ORG_TOPIC, group = ORG_GROUP, "org_consumer_started");
            if let Err(error) = consume(&db, &cryptor, &consumer, &mut stuck, &mut shutdown).await {
                attempt = attempt.saturating_add(1);
                let delay = backoff(attempt - 1);
                tracing::warn!(delay_ms = delay.as_millis(), error = %error, "org_consumer_failed");
                if wait_for(&mut shutdown, delay).await {
                    break;
                }
            }
        }
        stuck.on_shutdown();
        tracing::info!("org_consumer_stopped");
    })
}

async fn consume(
    db: &Db,
    cryptor: &IntegrationCryptor,
    consumer: &Consumer,
    stuck: &mut StuckTracker,
    shutdown: &mut watch::Receiver<bool>,
) -> Result<(), WorkerError> {
    while !*shutdown.borrow() {
        let batch = tokio::select! {
            _ = shutdown.changed() => return Ok(()),
            result = consumer.recv_batch(MAX_BATCH_SIZE, BATCH_LINGER) => {
                result.map_err(|e| WorkerError::Broker(e.to_string()))?
            }
        };
        if batch.is_empty() {
            continue;
        }
        stuck.on_batch_fetched(&batch);
        let mut by_partition: HashMap<(String, i32), Vec<&ReceivedMessage>> = HashMap::new();
        for message in &batch {
            by_partition
                .entry((message.topic.clone(), message.partition))
                .or_default()
                .push(message);
        }
        for messages in by_partition.values_mut() {
            messages.sort_by_key(|m| m.offset);
        }
        // Commit once per fetch, AFTER handling. An uncommitted message redelivers, which is safe
        // because the handler is idempotent; a throw anywhere skips the commit for the whole
        // batch (it is re-purged harmlessly).
        for ((topic, partition), messages) in &by_partition {
            for message in messages {
                if let Err(error) = handle_org_message(db, cryptor, message).await {
                    for ((t, p), ms) in &by_partition {
                        if let Some(first) = ms.first() {
                            let _ = consumer.seek(t, *p, first.offset);
                        }
                    }
                    return Err(error);
                }
            }
            if let Some(last) = messages.last() {
                consumer
                    .commit_offset(topic, *partition, last.offset)
                    .map_err(|e| WorkerError::Broker(e.to_string()))?;
            }
        }
        // After every partition of this fetch is handled and committed (not per partition: a topic with
        // several partitions must not read idle while a later one is still in flight).
        stuck.on_commit(by_partition.keys().map(|(topic, _)| topic.as_str()));
    }
    Ok(())
}

fn backoff(exponent: u32) -> Duration {
    RECONNECT_BASE
        .saturating_mul(1u32.checked_shl(exponent.min(30)).unwrap_or(u32::MAX))
        .min(RECONNECT_MAX)
}

async fn wait_for(shutdown: &mut watch::Receiver<bool>, duration: Duration) -> bool {
    tokio::select! {
        _ = tokio::time::sleep(duration) => false,
        _ = shutdown.changed() => *shutdown.borrow(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORG: &str = "11111111-1111-4111-8111-111111111111";

    #[test]
    fn only_well_formed_org_deleted_events_purge() {
        let event = format!(r#"{{"type":"org.deleted","orgId":"{ORG}"}}"#);
        assert_eq!(
            classify(Some(event.as_bytes())),
            OrgEvent::Purge(Uuid::parse_str(ORG).unwrap())
        );
        let upper = format!(
            r#"{{"type":"org.deleted","orgId":"{}"}}"#,
            ORG.to_uppercase()
        );
        assert_eq!(
            classify(Some(upper.as_bytes())),
            OrgEvent::Purge(Uuid::parse_str(ORG).unwrap())
        );
        for ignored in [
            &br#"{"type":"user.created","orgId":"x"}"#[..],
            br#"not json"#,
            br#"[1]"#,
            br#"{"orgId":"x"}"#,
            b"",
        ] {
            assert_eq!(classify(Some(ignored)), OrgEvent::Ignore, "{ignored:?}");
        }
        assert_eq!(classify(None), OrgEvent::Ignore);
        assert_eq!(
            classify(Some(br#"{"type":"org.deleted","orgId":"nope"}"#)),
            OrgEvent::InvalidOrg
        );
        assert_eq!(
            classify(Some(br#"{"type":"org.deleted"}"#)),
            OrgEvent::InvalidOrg
        );
    }

    #[test]
    fn purge_order_is_children_before_parents_with_org_keys_last() {
        assert_eq!(PURGE_TABLES.last(), Some(&"org_keys"));
        let position = |t: &str| PURGE_TABLES.iter().position(|x| *x == t).unwrap();
        assert!(position("provider_activity") < position("integration_connections"));
        assert!(position("provider_identities") < position("integration_connections"));
        assert!(position("oauth_states") < position("integration_connections"));
    }

    #[test]
    fn reconnect_backoff_is_bounded() {
        assert_eq!(backoff(0), Duration::from_secs(1));
        assert_eq!(backoff(3), Duration::from_secs(8));
        assert_eq!(backoff(40), RECONNECT_MAX);
    }
}
