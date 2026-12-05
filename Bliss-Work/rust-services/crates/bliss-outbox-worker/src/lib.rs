//! The transactional-outbox publish loop, shared by services: claim a bounded batch, publish each row to
//! its topic with its key, and mark a row published ONLY after the broker acknowledged it. This is the only
//! path that emits events to Kafka. Delivery is at-least-once; consumers dedup on `eventId`.
//!
//! Database mechanics (advisory lock, `FOR UPDATE SKIP LOCKED` claim, publish-state, quarantine, attempt
//! counting) are `bliss-outbox`'s; this crate adds the loop, the Kafka publisher and the backoff. It was
//! extracted from integrations-svc's worker (itself a port of the Python `OutboxPoller` shared by every
//! service); integrations-svc and sticky-svc still carry their own copies, which should be moved onto this
//! crate when the first real build exists.
//!
//! Invariants, all from the legacy poller:
//! * ONE replica drains at a time (a transaction-level advisory lock). `SKIP LOCKED` alone would let a
//!   second replica publish a key's NEWER rows while the first is still retrying its OLDER ones, so a
//!   consumer could see a deactivation before the creation. The lock is released at commit, rollback, or
//!   when the process or its connection dies, so a crash never leaves the outbox stuck.
//! * An oversized row (known from its length) is split out BEFORE producing and quarantined: a producer
//!   that refuses one message refuses the request it travelled in, so it would block healthy rows.
//! * The batch stops at the first failed publish to preserve per-key order, and ONLY the refused row is
//!   charged an attempt (the rows behind it were never offered; charging them dead-letters a whole batch
//!   together). A row that reaches `max_publish_attempts` is quarantined, loudly.
//! * Rows published before a failure are durable (marked and committed). A failure is returned so the loop
//!   backs off exponentially (500 ms doubling to 30 s) instead of hammering a dead broker; the full error is
//!   logged once, then a one-line warning every tenth repeat.
//! * Producers are created lazily per topic and never connect on construction: a broker that is down at boot
//!   delays publishing instead of crash-looping the service.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use bliss_db::Db;
use bliss_db::system::SystemPurpose;
use bliss_kafka::producer::{Message, Producer};
use bliss_kafka::security::SecurityConfig;
use bliss_outbox::OutboxTx;
use tokio::sync::{Mutex, watch};
use tokio::task::JoinHandle;
use uuid::Uuid;

pub const DEFAULT_MAX_PUBLISH_BYTES: usize = 1 << 20;
pub const DEFAULT_MAX_PUBLISH_ATTEMPTS: i32 = 600;
pub const DEFAULT_BATCH: i64 = 100;
pub const DEFAULT_POLL: Duration = Duration::from_millis(500);
pub const DEFAULT_BACKOFF_MAX: Duration = Duration::from_secs(30);
pub const DEFAULT_LEASE_RENEW: Duration = Duration::from_secs(10);
/// A publish is bounded by the producer's timeouts; a claim is never renewed for longer than this.
const LEASE_RENEW_MAX: Duration = Duration::from_secs(300);
const DEAD_LETTER_METRIC: &str = "outbox_dead_lettered_total";
/// `worker_queue_depth` is sampled at most this often, and saturates at the cap (a bounded count, not a table scan).
const DEPTH_SAMPLE_INTERVAL: Duration = Duration::from_secs(5);
const DEPTH_SAMPLE_CAP: i64 = 10_000;

/// Where one outbox row is sent. A trait so tests can record or fail without a broker.
pub trait Publish: Send + Sync {
    fn publish(
        &self,
        topic: &str,
        key: &[u8],
        payload: &[u8],
    ) -> impl Future<Output = Result<(), String>> + Send;
}

/// The production publisher: one lazily-created `bliss-kafka` producer per topic.
pub struct KafkaPublisher {
    brokers: Vec<String>,
    security: SecurityConfig,
    client_id: String,
    partitioner: bliss_kafka::partitioner::Partitioner,
    producers: Mutex<HashMap<String, Arc<Producer>>>,
}

impl KafkaPublisher {
    pub fn new(
        brokers: Vec<String>,
        security: SecurityConfig,
        client_id: impl Into<String>,
    ) -> Self {
        Self {
            brokers,
            security,
            client_id: client_id.into(),
            partitioner: bliss_kafka::partitioner::Partitioner::default(),
            producers: Mutex::new(HashMap::new()),
        }
    }

    /// Reproduce the legacy producer's key-to-partition mapping: `Murmur2` where the service being replaced is
    /// Python/aiokafka, the default (kafka-go `Hash`) where it is Go.
    pub fn partitioner(mut self, partitioner: bliss_kafka::partitioner::Partitioner) -> Self {
        self.partitioner = partitioner;
        self
    }
}

impl Publish for KafkaPublisher {
    async fn publish(&self, topic: &str, key: &[u8], payload: &[u8]) -> Result<(), String> {
        let producer = {
            let mut producers = self.producers.lock().await;
            Arc::clone(producers.entry(topic.to_owned()).or_insert_with(|| {
                Arc::new(
                    Producer::new(
                        self.brokers.clone(),
                        topic.to_owned(),
                        self.security.clone(),
                    )
                    .client_id(&self.client_id)
                    .partitioner(self.partitioner),
                )
            }))
        };
        producer
            .publish(&[Message {
                key: key.to_vec(),
                value: payload.to_vec(),
            }])
            .await
            .map_err(|error| error.to_string())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum WorkerError {
    #[error("database: {0}")]
    Database(String),
    #[error("broker: {0}")]
    Broker(String),
}

/// Resolves when shutdown is signalled. A dropped sender never counts as a stop (it parks forever instead of firing spuriously).
async fn stop_requested(rx: &mut watch::Receiver<bool>) {
    while !*rx.borrow() {
        if rx.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

/// Aborts the renewal task when dropped: every exit path of a drain cycle (normal, `?`, or the future being dropped on
/// cancellation) stops renewing.
struct RenewalGuard(JoinHandle<()>);

impl Drop for RenewalGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Keep `owner`'s lease alive while its batch is published. Each renewal is its OWN short transaction — nothing is held open
/// across the broker call. Ends by itself when the claim is gone (completed/released/reclaimed) or after `LEASE_RENEW_MAX`.
/// Renewal only delays reclaim; it never publishes or completes, so at-least-once and per-key order are unchanged.
fn spawn_lease_renewal(db: Db, owner: String, every: Duration) -> RenewalGuard {
    RenewalGuard(tokio::spawn(async move {
        let deadline = std::time::Instant::now() + LEASE_RENEW_MAX;
        while std::time::Instant::now() < deadline {
            tokio::time::sleep(every).await;
            let Ok(mut tx) = db.begin_system(SystemPurpose::CrossOrgWorker).await else {
                continue;
            };
            let renewed = OutboxTx::renew_lease_with_lease_tx(tx.conn(), &owner).await;
            let _ = tx.commit().await;
            if matches!(renewed, Ok(0)) {
                return;
            }
        }
    }))
}

fn db_error(error: impl std::fmt::Display) -> WorkerError {
    WorkerError::Database(error.to_string())
}

#[derive(Debug, Clone)]
pub struct WorkerConfig {
    /// Metric label and log context, e.g. `task-svc`.
    pub service: &'static str,
    /// The advisory-lock key, service-specific so a shared database shows up as contention rather than two
    /// services silently skipping each other's cycles (e.g. `taskboard:task:outbox-drain`).
    pub lock_key: String,
    pub max_publish_bytes: usize,
    pub max_publish_attempts: i32,
    pub batch: i64,
    pub poll: Duration,
    pub backoff_max: Duration,
    /// How often a live claim's lease is renewed while its batch is being published (default: a third of the lease).
    pub lease_renew_interval: Duration,
}

impl WorkerConfig {
    pub fn new(service: &'static str, lock_key: impl Into<String>) -> Self {
        Self {
            service,
            lock_key: lock_key.into(),
            max_publish_bytes: DEFAULT_MAX_PUBLISH_BYTES,
            max_publish_attempts: DEFAULT_MAX_PUBLISH_ATTEMPTS,
            batch: DEFAULT_BATCH,
            poll: DEFAULT_POLL,
            backoff_max: DEFAULT_BACKOFF_MAX,
            lease_renew_interval: DEFAULT_LEASE_RENEW,
        }
    }
}

pub struct OutboxWorker<P> {
    db: Db,
    publisher: P,
    config: WorkerConfig,
}

impl<P: Publish + 'static> OutboxWorker<P> {
    pub fn new(db: Db, publisher: P, config: WorkerConfig) -> Self {
        Self {
            db,
            publisher,
            config,
        }
    }

    pub fn spawn(self, shutdown: watch::Receiver<bool>) -> JoinHandle<()> {
        tokio::spawn(self.run(shutdown))
    }

    async fn run(self, mut shutdown: watch::Receiver<bool>) {
        let poll = self.config.poll;
        let mut backoff = poll;
        let mut failures = 0u32;
        tracing::info!(service = self.config.service, "outbox_poller_started");
        bliss_worker_metrics::spawn_process_sampler(self.config.service);
        let mut last_depth_sample: Option<std::time::Instant> = None;
        while !*shutdown.borrow() {
            let result = self.drain_cycle(Some(shutdown.clone())).await;
            self.sample_depth(&mut last_depth_sample).await;
            match result {
                Ok(published) => {
                    if failures > 0 {
                        tracing::info!(after_failures = failures, "outbox_poll_recovered");
                    }
                    failures = 0;
                    backoff = poll;
                    if published == 0 && wait_for(&mut shutdown, poll).await {
                        break;
                    }
                }
                Err(error) => {
                    failures = failures.saturating_add(1);
                    if failures == 1 || failures.is_multiple_of(10) {
                        tracing::error!(
                            error = %error, backoff_ms = backoff.as_millis() as u64,
                            consecutive_failures = failures, "outbox_poll_error"
                        );
                    }
                    if wait_for(&mut shutdown, backoff).await {
                        break;
                    }
                    backoff = backoff.saturating_mul(2).min(self.config.backoff_max);
                }
            }
        }
        tracing::info!(service = self.config.service, "outbox_poller_stopped");
    }

    /// Refresh `worker_queue_depth{worker="outbox"}` from a bounded count, at most every
    /// [`DEPTH_SAMPLE_INTERVAL`]. A failed sample keeps the previous value and never affects publishing.
    async fn sample_depth(&self, last: &mut Option<std::time::Instant>) {
        if last.is_some_and(|at| at.elapsed() < DEPTH_SAMPLE_INTERVAL) {
            return;
        }
        *last = Some(std::time::Instant::now());
        let Ok(mut tx) = self.db.begin_system(SystemPurpose::CrossOrgWorker).await else {
            return;
        };
        if let Ok(depth) = OutboxTx::pending_count(tx.conn(), DEPTH_SAMPLE_CAP).await {
            bliss_worker_metrics::set_queue_depth(
                self.config.service,
                "outbox",
                depth.max(0) as u64,
            );
        }
        let _ = tx.rollback().await;
    }

    /// One drain cycle: the number of rows published. Returns an error after publishing what it could when
    /// the broker refused a row, so the caller backs off.
    pub async fn drain_once(&self) -> Result<usize, WorkerError> {
        self.drain_cycle(None).await
    }

    /// One drain cycle that, when given the shutdown receiver, stops waiting for a publish that never returns once shutdown is
    /// signalled: rows already acknowledged are marked published and the rest of the claim is released (no attempt charged).
    async fn drain_cycle(
        &self,
        shutdown: Option<watch::Receiver<bool>>,
    ) -> Result<usize, WorkerError> {
        // One replica drains per cycle (B-AUTH-16, per-key publish order). The lock is session-level on a dedicated
        // connection, so NO transaction is open across the Kafka publish; leases still recover a crashed drainer's rows.
        let Some(lock) = self.db
            .try_session_advisory_lock(&self.config.lock_key)
            .await
            .map_err(db_error)?
        else {
            return Ok(0);
        };
        let result = self.drain_locked(shutdown).await;
        lock.release().await;
        result
    }

    async fn drain_locked(
        &self,
        mut shutdown: Option<watch::Receiver<bool>>,
    ) -> Result<usize, WorkerError> {
        let service = self.config.service;
        let owner = format!(
            "{}-{}-{}",
            service,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        );
        let mut tx = self
            .db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(db_error)?;
        let rows = OutboxTx::claim_with_lease_tx(tx.conn(), self.config.batch, &owner)
            .await
            .map_err(db_error)?;
        if rows.is_empty() {
            tx.commit().await.map_err(db_error)?;
            return Ok(0);
        }
        let oversized: Vec<Uuid> = rows
            .iter()
            .filter(|row| row.payload.len() > self.config.max_publish_bytes)
            .filter_map(|row| Uuid::parse_str(&row.id).ok())
            .collect();
        if !oversized.is_empty() {
            OutboxTx::quarantine_oversize(tx.conn(), &oversized, self.config.max_publish_bytes)
                .await
                .map_err(db_error)?;
            metrics::counter!(DEAD_LETTER_METRIC, "service" => service, "reason" => "oversize")
                .increment(oversized.len() as u64);
        }
        let oversized_set: HashSet<Uuid> = oversized.iter().copied().collect();
        tx.commit().await.map_err(db_error)?;

        let _renewal = spawn_lease_renewal(self.db.clone(), owner.clone(), self.config.lease_renew_interval);
        let mut published: Vec<String> = Vec::new();
        let mut failed: Option<(String, String)> = None;
        let mut interrupted = false;
        for row in rows {
            let id = Uuid::parse_str(&row.id)
                .map_err(|_| db_error("outbox row has an invalid UUID primary key"))?;
            if oversized_set.contains(&id) {
                continue;
            }
            let key = row.kafka_key.as_deref().unwrap_or_default();
            let publish = self
                .publisher
                .publish(&row.topic, key.as_bytes(), row.payload.as_bytes());
            let outcome = match shutdown.as_mut() {
                Some(rx) => tokio::select! {
                    result = publish => Some(result),
                    () = stop_requested(rx) => None,
                },
                None => Some(publish.await),
            };
            match outcome {
                Some(Ok(())) => published.push(row.id),
                Some(Err(error)) => {
                    failed = Some((row.id, error));
                    break;
                }
                None => {
                    interrupted = true;
                    break;
                }
            }
        }

        let mut completion = self
            .db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(db_error)?;
        let published_uuids: Vec<Uuid> = published
            .iter()
            .filter_map(|id| Uuid::parse_str(id).ok())
            .collect();
        OutboxTx::mark_published_with_lease_tx(completion.conn(), &published_uuids, &owner)
            .await
            .map_err(db_error)?;
        let mut dead_lettered = false;
        if let Some((id, error)) = &failed {
            dead_lettered = OutboxTx::record_publish_failure_with_lease_tx(
                completion.conn(),
                Uuid::parse_str(id)
                    .map_err(|_| db_error("outbox row has an invalid UUID primary key"))?,
                &owner,
                error,
                self.config.max_publish_attempts,
            )
            .await
            .map_err(db_error)?;
        }
        if interrupted {
            // Shutdown while a publish was in flight: not a broker verdict. Hand the rest of the claim back at once (a restarted
            // worker would otherwise wait for the lease to expire). The in-flight row may already be on the broker; it is
            // republished later (at-least-once).
            OutboxTx::release_claim_with_lease_tx(completion.conn(), &owner)
                .await
                .map_err(db_error)?;
        }
        completion.commit().await.map_err(db_error)?;
        if dead_lettered {
            metrics::counter!(DEAD_LETTER_METRIC, "service" => service, "reason" => "poison")
                .increment(1);
        }
        if let Some((_, error)) = failed {
            return Err(WorkerError::Broker(error));
        }
        Ok(published.len())
    }

    pub async fn drain_once_legacy(&self) -> Result<usize, WorkerError> {
        let service = self.config.service;
        // Cross-org background worker: the outbox table carries no org, but the system scope keeps this
        // correct if it ever touches an org-scoped table.
        let mut tx = self
            .db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(db_error)?;
        if !OutboxTx::try_advisory_lock(tx.conn(), &self.config.lock_key)
            .await
            .map_err(db_error)?
        {
            tx.rollback().await.map_err(db_error)?;
            return Ok(0);
        }
        let rows = OutboxTx::claim(tx.conn(), self.config.batch)
            .await
            .map_err(db_error)?;
        if rows.is_empty() {
            tx.commit().await.map_err(db_error)?;
            return Ok(0);
        }
        let oversized: Vec<Uuid> = rows
            .iter()
            .filter(|row| row.payload.len() > self.config.max_publish_bytes)
            .filter_map(|row| Uuid::parse_str(&row.id).ok())
            .collect();
        if !oversized.is_empty() {
            // On THIS transaction, deliberately: it holds FOR UPDATE locks on the whole batch, so a second
            // connection UPDATEing these rows would wait on them (self-deadlock), and committing here would
            // release the locks and the drain lock on the rest of the batch while it is still queued.
            let count =
                OutboxTx::quarantine_oversize(tx.conn(), &oversized, self.config.max_publish_bytes)
                    .await
                    .map_err(db_error)?;
            metrics::counter!(DEAD_LETTER_METRIC, "service" => service, "reason" => "oversize")
                .increment(count);
        }
        let oversized_set: HashSet<Uuid> = oversized.iter().copied().collect();
        let mut published: Vec<Uuid> = Vec::new();
        let mut failed: Option<(Uuid, String)> = None;
        for row in rows {
            let id = Uuid::parse_str(&row.id)
                .map_err(|_| db_error("outbox row has an invalid UUID primary key"))?;
            if oversized_set.contains(&id) {
                continue;
            }
            let key = row.kafka_key.as_deref().unwrap_or_default();
            match self
                .publisher
                .publish(&row.topic, key.as_bytes(), row.payload.as_bytes())
                .await
            {
                // Recorded as published ONLY after the broker acknowledged it.
                Ok(()) => published.push(id),
                Err(error) => {
                    failed = Some((id, error));
                    break;
                }
            }
        }
        OutboxTx::mark_published(tx.conn(), &published)
            .await
            .map_err(db_error)?;
        let mut dead_lettered = false;
        if let Some((id, error)) = &failed {
            dead_lettered = OutboxTx::record_publish_failure(
                tx.conn(),
                *id,
                error,
                self.config.max_publish_attempts,
            )
            .await
            .map_err(db_error)?;
            if dead_lettered {
                metrics::counter!(DEAD_LETTER_METRIC, "service" => service, "reason" => "poison")
                    .increment(1);
            }
        }
        tx.commit().await.map_err(db_error)?;
        if !oversized.is_empty() {
            // ERROR, not warning: events a user's action produced that no consumer will ever see.
            tracing::error!(
                count = oversized.len(),
                limit_bytes = self.config.max_publish_bytes,
                "outbox_dead_lettered_oversize: events accepted but never published"
            );
        }
        if let Some((_, error)) = failed {
            if dead_lettered {
                tracing::error!(
                    attempts = self.config.max_publish_attempts,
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

async fn wait_for(shutdown: &mut watch::Receiver<bool>, duration: Duration) -> bool {
    tokio::select! {
        () = tokio::time::sleep(duration) => false,
        _ = shutdown.changed() => *shutdown.borrow(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_the_legacy_shared_poller_constants() {
        let config = WorkerConfig::new("svc", "taskboard:svc:outbox-drain");
        assert_eq!(config.max_publish_bytes, 1 << 20);
        assert_eq!(config.max_publish_attempts, 600);
        assert_eq!(
            (config.batch, config.poll),
            (100, Duration::from_millis(500))
        );
        assert_eq!(config.backoff_max, Duration::from_secs(30));
    }

    #[test]
    fn backoff_doubles_to_the_cap() {
        let mut backoff = DEFAULT_POLL;
        let mut seen = Vec::new();
        for _ in 0..9 {
            seen.push(backoff.as_millis());
            backoff = backoff.saturating_mul(2).min(DEFAULT_BACKOFF_MAX);
        }
        assert_eq!(
            seen,
            [500, 1000, 2000, 4000, 8000, 16_000, 30_000, 30_000, 30_000]
        );
    }
}
