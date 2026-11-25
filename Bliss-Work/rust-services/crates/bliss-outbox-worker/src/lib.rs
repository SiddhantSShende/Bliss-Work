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
const DEAD_LETTER_METRIC: &str = "outbox_dead_lettered_total";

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
    producers: Mutex<HashMap<String, Producer>>,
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
        let mut producers = self.producers.lock().await;
        if !producers.contains_key(topic) {
            producers.insert(
                topic.to_owned(),
                Producer::new(
                    self.brokers.clone(),
                    topic.to_owned(),
                    self.security.clone(),
                )
                .client_id(&self.client_id)
                .partitioner(self.partitioner),
            );
        }
        let producer = producers
            .get(topic)
            .ok_or_else(|| "Kafka producer construction failed".to_owned())?;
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
        while !*shutdown.borrow() {
            match self.drain_once().await {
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

    /// One drain cycle: the number of rows published. Returns an error after publishing what it could when
    /// the broker refused a row, so the caller backs off.
    pub async fn drain_once(&self) -> Result<usize, WorkerError> {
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
