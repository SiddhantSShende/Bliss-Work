use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use bliss_db::Db;
use bliss_db::system::SystemPurpose;
use bliss_kafka::consumer::{Consumer, ReceivedMessage};
use bliss_kafka::producer::{Header, Message, Producer};
use bliss_kafka::security::SecurityConfig;
use bliss_kafka::stuck::StuckTracker;
use serde_json::Value;
use sqlx::{Row, postgres::PgDatabaseError};
use tokio::sync::{Mutex, watch};
use uuid::Uuid;

use crate::domain::{self, PinRow};

const GROUP_ID: &str = "sticky-svc";
const TOPICS: [&str; 2] = ["task.events.v1", "auth.events"];
const MAX_BATCH_SIZE: usize = 200;
const BATCH_LINGER: Duration = Duration::from_millis(250);
const RECONNECT_BASE: Duration = Duration::from_secs(1);
const RECONNECT_MAX: Duration = Duration::from_secs(30);
const RETRY_BASE: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(30);
const OUTBOX_POLL: Duration = Duration::from_millis(500);
const OUTBOX_BACKOFF_MAX: Duration = Duration::from_secs(30);
const OUTBOX_FAILURE_LOG_EVERY: u32 = 10;
const OUTBOX_LOCK_KEY: &str = "taskboard:sticky:outbox-drain";
const ORG_DELETED: &str = "org.deleted";
const PIN_CHANGED_METRIC: &str = "sticky_events_skipped_total";
const OUTBOX_DEAD_LETTER_METRIC: &str = "outbox_dead_lettered_total";

pub struct OutboxWorker {
    db: Db,
    brokers: Vec<String>,
    security: SecurityConfig,
    producers: Mutex<HashMap<String, Arc<Producer>>>,
    batch_size: i64,
    max_payload_bytes: usize,
    max_attempts: i32,
    /// Legacy `OTEL_EXPORTER_OTLP_ENDPOINT` set: stamp a W3C `traceparent` on every record (see `trace.rs`).
    trace_headers: bool,
}

impl OutboxWorker {
    pub fn new(
        db: Db,
        brokers: Vec<String>,
        security: SecurityConfig,
        config: bliss_outbox::OutboxConfig,
        max_attempts: i32,
    ) -> Self {
        Self {
            db,
            brokers,
            security,
            producers: Mutex::new(HashMap::new()),
            batch_size: config.batch_size,
            max_payload_bytes: config.max_payload_bytes,
            max_attempts,
            trace_headers: false,
        }
    }

    /// Enable the legacy tracing-on behaviour (a fresh `traceparent` per record). Default: no headers.
    pub fn with_trace_headers(mut self, enabled: bool) -> Self {
        self.trace_headers = enabled;
        self
    }

    pub fn spawn(self, shutdown: watch::Receiver<bool>) -> tokio::task::JoinHandle<()> {
        tokio::spawn(self.run(shutdown))
    }

    async fn run(self, mut shutdown: watch::Receiver<bool>) {
        let mut backoff = OUTBOX_POLL;
        let mut failures = 0u32;
        loop {
            if *shutdown.borrow() {
                break;
            }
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
                    // The full error once, then one line every FAILURE_LOG_EVERY-th repeat: a broker outage
                    // must not emit an error per backoff tick (the storm the backoff exists to prevent).
                    if failures == 1 {
                        tracing::error!(error = %error, backoff_ms = backoff.as_millis(), consecutive_failures = 1, "outbox_poll_error");
                    } else if failures.is_multiple_of(OUTBOX_FAILURE_LOG_EVERY) {
                        tracing::warn!(error = %error, backoff_ms = backoff.as_millis(), consecutive_failures = failures, "outbox_poll_error");
                    }
                    if wait_for(&mut shutdown, backoff).await {
                        break;
                    }
                    backoff = backoff.saturating_mul(2).min(OUTBOX_BACKOFF_MAX);
                }
            }
        }
    }

    pub async fn drain_once(&self) -> Result<usize, WorkerError> {
        // One replica drains per cycle (B-AUTH-16, per-key publish order). The lock is session-level on a dedicated
        // connection, so NO transaction is open across the Kafka publish; leases still recover a crashed drainer's rows.
        let Some(lock) = self
            .db
            .try_session_advisory_lock(OUTBOX_LOCK_KEY)
            .await
            .map_err(WorkerError::database)?
        else {
            return Ok(0);
        };
        let result = self.drain_locked().await;
        lock.release().await;
        result
    }

    async fn drain_locked(&self) -> Result<usize, WorkerError> {
        let owner = format!(
            "sticky-svc-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        );
        let mut tx = self
            .db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(WorkerError::database)?;
        let rows = bliss_outbox::OutboxTx::claim_with_lease_tx(tx.conn(), self.batch_size, &owner)
            .await
            .map_err(WorkerError::outbox)?;
        if rows.is_empty() {
            tx.commit().await.map_err(WorkerError::database)?;
            return Ok(0);
        }
        let oversized: Vec<Uuid> = rows
            .iter()
            .filter(|r| r.payload.len() > self.max_payload_bytes)
            .filter_map(|r| Uuid::parse_str(&r.id).ok())
            .collect();
        if !oversized.is_empty() {
            bliss_outbox::OutboxTx::quarantine_oversize(
                tx.conn(),
                &oversized,
                self.max_payload_bytes,
            )
            .await
            .map_err(WorkerError::outbox)?;
        }
        let skip: std::collections::HashSet<Uuid> = oversized.iter().copied().collect();
        tx.commit().await.map_err(WorkerError::database)?;
        let mut published = Vec::new();
        let mut failed = None;
        for row in rows {
            let id = Uuid::parse_str(&row.id)
                .map_err(|_| WorkerError::Outbox("invalid outbox UUID".to_owned()))?;
            if skip.contains(&id) {
                continue;
            }
            let key = row.kafka_key.as_deref().unwrap_or_default();
            match self
                .produce(&row.topic, key.as_bytes(), row.payload.as_bytes())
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
            .map_err(WorkerError::database)?;
        let ids: Vec<Uuid> = published
            .iter()
            .filter_map(|id| Uuid::parse_str(id).ok())
            .collect();
        bliss_outbox::OutboxTx::mark_published_with_lease_tx(completion.conn(), &ids, &owner)
            .await
            .map_err(WorkerError::outbox)?;
        if let Some((id, error)) = &failed {
            let dead = bliss_outbox::OutboxTx::record_publish_failure_with_lease_tx(
                completion.conn(),
                *id,
                &owner,
                error,
                self.max_attempts,
            )
            .await
            .map_err(WorkerError::outbox)?;
            if dead {
                metrics::counter!(OUTBOX_DEAD_LETTER_METRIC, "service" => "sticky-svc", "reason" => "poison").increment(1);
            }
        }
        completion.commit().await.map_err(WorkerError::database)?;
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
            .map_err(WorkerError::database)?;
        if !bliss_outbox::OutboxTx::try_advisory_lock(tx.conn(), OUTBOX_LOCK_KEY)
            .await
            .map_err(WorkerError::outbox)?
        {
            tx.rollback().await.map_err(WorkerError::database)?;
            return Ok(0);
        }

        let rows = bliss_outbox::OutboxTx::claim(tx.conn(), self.batch_size)
            .await
            .map_err(WorkerError::outbox)?;
        if rows.is_empty() {
            tx.commit().await.map_err(WorkerError::database)?;
            return Ok(0);
        }

        let oversized: Vec<Uuid> = rows
            .iter()
            .filter(|row| row.payload.len() > self.max_payload_bytes)
            .filter_map(|row| Uuid::parse_str(&row.id).ok())
            .collect();
        if !oversized.is_empty() {
            let count = bliss_outbox::OutboxTx::quarantine_oversize(
                tx.conn(),
                &oversized,
                self.max_payload_bytes,
            )
            .await
            .map_err(WorkerError::outbox)?;
            metrics::counter!(
                OUTBOX_DEAD_LETTER_METRIC,
                "service" => "sticky-svc",
                "reason" => "oversize"
            )
            .increment(count);
        }
        let oversized: std::collections::HashSet<Uuid> = oversized.into_iter().collect();
        let mut published = Vec::new();
        let mut failed: Option<(Uuid, String)> = None;
        for row in rows {
            let row_id = Uuid::parse_str(&row.id).map_err(|_| {
                WorkerError::Outbox("outbox row has an invalid UUID primary key".to_owned())
            })?;
            if oversized.contains(&row_id) {
                continue;
            }
            let key = row.kafka_key.as_deref().unwrap_or_default();
            let producer_result = self
                .produce(&row.topic, key.as_bytes(), row.payload.as_bytes())
                .await;
            match producer_result {
                Ok(()) => published.push(row_id),
                Err(error) => {
                    failed = Some((row_id, error));
                    break;
                }
            }
        }

        bliss_outbox::OutboxTx::mark_published(tx.conn(), &published)
            .await
            .map_err(WorkerError::outbox)?;
        let mut dead_lettered = false;
        if let Some((id, error)) = &failed {
            dead_lettered = bliss_outbox::OutboxTx::record_publish_failure(
                tx.conn(),
                *id,
                error,
                self.max_attempts,
            )
            .await
            .map_err(WorkerError::outbox)?;
            if dead_lettered {
                metrics::counter!(
                    OUTBOX_DEAD_LETTER_METRIC,
                    "service" => "sticky-svc",
                    "reason" => "poison"
                )
                .increment(1);
            }
        }
        tx.commit().await.map_err(WorkerError::database)?;

        if let Some((_, error)) = failed {
            if dead_lettered {
                tracing::error!(
                    attempts = self.max_attempts,
                    "outbox_dead_lettered_after_retries"
                );
            }
            return Err(WorkerError::Broker(error));
        }
        if !oversized.is_empty() {
            tracing::error!(
                count = oversized.len(),
                limit_bytes = self.max_payload_bytes,
                "outbox_dead_lettered_oversize"
            );
        }
        if !published.is_empty() {
            tracing::info!(count = published.len(), "outbox_published");
        }
        Ok(published.len())
    }

    async fn produce(&self, topic: &str, key: &[u8], payload: &[u8]) -> Result<(), String> {
        let mut producers = self.producers.lock().await;
        if !producers.contains_key(topic) {
            let producer = Arc::new(
                Producer::new(
                    self.brokers.clone(),
                    topic.to_owned(),
                    self.security.clone(),
                )
                .client_id("sticky-svc-outbox")
                // Legacy producer is Python/aiokafka (murmur2); keeps per-key ordering across a mixed rollout or rollback.
                .partitioner(bliss_kafka::partitioner::Partitioner::Murmur2),
            );
            producers.insert(topic.to_owned(), producer);
        }
        let producer = producers
            .get(topic)
            .ok_or_else(|| "Kafka producer construction failed".to_owned())?
            .clone();
        drop(producers);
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
                    &[Header {
                        key: "traceparent".to_owned(),
                        value: traceparent.into_bytes(),
                    }],
                )
                .await
        } else {
            producer.publish(&message).await
        };
        result.map_err(|error| error.to_string())
    }
}

pub fn spawn_consumer(
    db: Db,
    brokers: Vec<String>,
    security: SecurityConfig,
    shutdown: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        consumer_reconnect_loop(db, brokers, security, shutdown).await;
    })
}

async fn consumer_reconnect_loop(
    db: Db,
    brokers: Vec<String>,
    security: SecurityConfig,
    mut shutdown: watch::Receiver<bool>,
) {
    // Observation only (stuck-consumer gauges the PythonConsumerStuckOnOneEvent alert reads; `for: 30m`): no
    // commit, retry or seek-back decision depends on it. ONE tracker spans reconnects; it is zeroed only on
    // deliberate shutdown.
    let mut stuck = StuckTracker::new("sticky-svc", GROUP_ID);
    let mut attempt = 0u32;
    while !*shutdown.borrow() {
        let consumer = match Consumer::new(&brokers, GROUP_ID, &TOPICS, security.clone()) {
            Ok(consumer) => consumer,
            Err(error) => {
                attempt = attempt.saturating_add(1);
                let delay = bounded_backoff(RECONNECT_BASE, RECONNECT_MAX, attempt - 1);
                tracing::warn!(attempt, delay_ms = delay.as_millis(), error = %error, "kafka_connect_retry");
                if wait_for(&mut shutdown, delay).await {
                    break;
                }
                continue;
            }
        };
        attempt = 0;
        tracing::info!(topics = ?TOPICS, "consumer_connected");
        match consume_loop(&db, &consumer, &mut stuck, &mut shutdown).await {
            Ok(()) => {}
            Err(error) => {
                attempt = attempt.saturating_add(1);
                let delay = bounded_backoff(RECONNECT_BASE, RECONNECT_MAX, attempt - 1);
                tracing::warn!(attempt, delay_ms = delay.as_millis(), error = %error, "consume_loop_error_reconnecting");
                if wait_for(&mut shutdown, delay).await {
                    break;
                }
            }
        }
    }
    stuck.on_shutdown();
}

async fn consume_loop(
    db: &Db,
    consumer: &Consumer,
    stuck: &mut StuckTracker,
    shutdown: &mut watch::Receiver<bool>,
) -> Result<(), WorkerError> {
    let mut failures = 0u32;
    while !*shutdown.borrow() {
        let batch = tokio::select! {
            _ = shutdown.changed() => return Ok(()),
            result = consumer.recv_batch(MAX_BATCH_SIZE, BATCH_LINGER) => result.map_err(|e| WorkerError::Kafka(e.to_string()))?,
        };
        if batch.is_empty() {
            continue;
        }
        stuck.on_batch_fetched(&batch);
        let mut partitions: HashMap<(String, i32), Vec<&ReceivedMessage>> = HashMap::new();
        for message in &batch {
            partitions
                .entry((message.topic.clone(), message.partition))
                .or_default()
                .push(message);
        }
        for messages in partitions.values_mut() {
            messages.sort_by_key(|message| message.offset);
        }

        let mut failed = false;
        for messages in partitions.values() {
            for message in messages {
                match process_message(db, message).await {
                    Ok(()) => {}
                    Err(error) if error.permanent() => {
                        tracing::error!(
                            reason = error.reason(),
                            topic = %message.topic,
                            partition = message.partition,
                            offset = message.offset,
                            "sticky_event_skipped"
                        );
                        metrics::counter!(PIN_CHANGED_METRIC, "reason" => error.reason())
                            .increment(1);
                    }
                    Err(error) => {
                        tracing::warn!(
                            error = %error,
                            topic = %message.topic,
                            partition = message.partition,
                            offset = message.offset,
                            "sticky_event_failed"
                        );
                        failed = true;
                        break;
                    }
                }
            }
            if failed {
                break;
            }
        }

        if failed {
            for ((topic, partition), messages) in &partitions {
                if let Some(first) = messages.first() {
                    consumer
                        .seek(topic, *partition, first.offset)
                        .map_err(|error| WorkerError::Kafka(error.to_string()))?;
                }
            }
            failures = failures.saturating_add(1);
            let delay = bounded_backoff(RETRY_BASE, RETRY_MAX, failures - 1);
            if wait_for(shutdown, delay).await {
                return Ok(());
            }
            continue;
        }

        for ((topic, partition), messages) in &partitions {
            if let Some(last) = messages.last() {
                consumer
                    .commit_offset(topic, *partition, last.offset)
                    .map_err(|error| WorkerError::Kafka(error.to_string()))?;
            }
        }
        failures = 0;
        stuck.on_commit(partitions.keys().map(|(topic, _)| topic.as_str()));
    }
    Ok(())
}

pub async fn process_message(db: &Db, message: &ReceivedMessage) -> Result<(), ProcessError> {
    let Some(payload) = message.payload.as_deref() else {
        return Ok(());
    };
    let event: Value = match serde_json::from_slice(payload) {
        Ok(event) => event,
        Err(_) => {
            tracing::warn!(
                topic = %message.topic,
                partition = message.partition,
                offset = message.offset,
                "malformed_kafka_event_skipped"
            );
            return Ok(());
        }
    };
    let Some(object) = event.as_object() else {
        return Ok(());
    };
    let event_type = object
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if event_type == ORG_DELETED {
        // Legacy: `if org_id: await purge_org(str(org_id))` with no UUID check, so a malformed id is a database
        // DataError, classified permanent and counted as `rejected_by_db` (not `id_not_a_uuid`).
        let Some(org) = object.get("orgId").filter(|value| truthy(value)) else {
            return Ok(());
        };
        let org_id = match org.as_str().map(Uuid::parse_str) {
            Some(Ok(id)) => id,
            _ => return Err(ProcessError::Permanent("rejected_by_db")),
        };
        // Tombstone FIRST, in its own committed transaction (migration 007_purged_orgs_guard): from here the
        // database refuses every write that would put a row back for this org (see purge_org_tables.py).
        let mut guard = db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(ProcessError::transient)?;
        sqlx::query("INSERT INTO purged_orgs (org_id) VALUES ($1) ON CONFLICT (org_id) DO NOTHING")
            .bind(org_id)
            .execute(guard.conn())
            .await
            .map_err(ProcessError::database)?;
        guard.commit().await.map_err(ProcessError::transient)?;
        let mut tx = db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(ProcessError::transient)?;
        sqlx::query("DELETE FROM sticky_pins WHERE org_id = $1")
            .bind(org_id)
            .execute(tx.conn())
            .await
            .map_err(ProcessError::database)?;
        // The outbox has no org_id column; the event payload carries it.
        sqlx::query("DELETE FROM outbox WHERE payload->>'orgId' = $1")
            .bind(org_id.to_string())
            .execute(tx.conn())
            .await
            .map_err(ProcessError::database)?;
        tx.commit().await.map_err(ProcessError::transient)?;
        return Ok(());
    }

    // Legacy: `if not (event_id and org_id and task_id and assignee_id): return` (Python truthiness), then every
    // present id must satisfy `uuid.UUID(str(value))`; a truthy non-string never does in practice.
    let field = |key: &str| object.get(key).filter(|value| truthy(value));
    let (Some(event_id), Some(org), Some(task), Some(assignee)) = (
        field("eventId"),
        field("orgId"),
        field("taskId"),
        field("assigneeId"),
    ) else {
        return Ok(());
    };
    let event_id = parse_uuid_value(event_id)?;
    let org_id = parse_uuid_value(org)?;
    let task_id = parse_uuid_value(task)?;
    let assignee_id = parse_uuid_value(assignee)?;
    let sender_id = match object.get("senderId") {
        None | Some(Value::Null) => None,
        Some(value) => Some(parse_uuid_value(value)?),
    };
    // `version if isinstance(version, int) else 0` (bool is an int). Kept wide: a value that does not fit the
    // int4 column is only an error if the plan reaches a write (as in the legacy, where the claim rolls back).
    let version: i64 = match object.get("statusVersion") {
        Some(Value::Number(number)) => number.as_i64().unwrap_or(0),
        Some(Value::Bool(true)) => 1,
        _ => 0,
    };

    let mut tx = db
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .map_err(ProcessError::transient)?;
    let claimed: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO consumed_events (event_id) VALUES ($1) \
         ON CONFLICT (event_id) DO NOTHING RETURNING event_id",
    )
    .bind(event_id)
    .fetch_optional(tx.conn())
    .await
    .map_err(ProcessError::database)?;
    if claimed.is_none() {
        tx.commit().await.map_err(ProcessError::transient)?;
        return Ok(());
    }
    let current = sqlx::query(
        "SELECT status, assignee_status, status_version FROM sticky_pins \
         WHERE org_id = $1 AND assignee_id = $2 AND task_id = $3 FOR UPDATE",
    )
    .bind(org_id)
    .bind(assignee_id)
    .bind(task_id)
    .fetch_optional(tx.conn())
    .await
    .map_err(ProcessError::database)?;
    let current = current
        .map(|row| {
            Ok::<_, ProcessError>(PinRow {
                status: row.try_get(0).map_err(ProcessError::database)?,
                assignee_status: row.try_get(1).map_err(ProcessError::database)?,
                status_version: row.try_get(2).map_err(ProcessError::database)?,
            })
        })
        .transpose()?;
    let Some(plan) = domain::plan_transition(current.as_ref(), event_type, version) else {
        tx.commit().await.map_err(ProcessError::transient)?;
        return Ok(());
    };
    // int4 column: a larger value is a database DataError in the legacy (permanent, claim rolled back with the
    // dropped transaction), counted as `rejected_by_db`.
    let Ok(new_version) = i32::try_from(plan.status_version) else {
        return Err(ProcessError::Permanent("rejected_by_db"));
    };

    if current.is_none() {
        sqlx::query(
            "INSERT INTO sticky_pins \
             (org_id, assignee_id, task_id, sender_id, status, assignee_status, status_version) \
             VALUES ($1, $2, $3, $4, $5, $6, $7) \
             ON CONFLICT (org_id, assignee_id, task_id) DO NOTHING",
        )
        .bind(org_id)
        .bind(assignee_id)
        .bind(task_id)
        .bind(sender_id)
        .bind(plan.status)
        .bind(plan.assignee_status)
        .bind(new_version)
        .execute(tx.conn())
        .await
        .map_err(ProcessError::database)?;
    } else {
        let is_assignment = event_type == domain::ASSIGNED;
        sqlx::query(
            "UPDATE sticky_pins SET status = $1, assignee_status = $2, status_version = $3, \
                close_reason = $4, \
                closed_at = CASE WHEN $1 = 'CLOSED' THEN now() ELSE NULL END, \
                last_delivered_at = CASE WHEN $5 THEN NULL ELSE last_delivered_at END, \
                delivery_attempts = CASE WHEN $5 THEN 0 ELSE delivery_attempts END, \
                next_eligible_at = CASE WHEN $5 THEN now() ELSE next_eligible_at END, \
                pin_state = CASE WHEN $5 THEN 'PINNED' ELSE pin_state END, \
                pin_state_updated_at = CASE WHEN $5 AND pin_state <> 'PINNED' \
                    THEN now() ELSE pin_state_updated_at END, \
                last_event_at = now() \
             WHERE org_id = $6 AND assignee_id = $7 AND task_id = $8",
        )
        .bind(plan.status)
        .bind(plan.assignee_status)
        .bind(new_version)
        .bind(plan.close_reason)
        .bind(is_assignment)
        .bind(org_id)
        .bind(assignee_id)
        .bind(task_id)
        .execute(tx.conn())
        .await
        .map_err(ProcessError::database)?;
    }
    tx.commit().await.map_err(ProcessError::transient)?;
    Ok(())
}

/// Python truthiness of a JSON value (`if value:`).
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_none_or(|f| f != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// `uuid.UUID(str(value))`: a string must parse; any other JSON type is skipped as `id_not_a_uuid`.
fn parse_uuid_value(value: &Value) -> Result<Uuid, ProcessError> {
    value
        .as_str()
        .and_then(|text| Uuid::parse_str(text).ok())
        .ok_or(ProcessError::Permanent("id_not_a_uuid"))
}

async fn wait_for(shutdown: &mut watch::Receiver<bool>, duration: Duration) -> bool {
    tokio::select! {
        _ = tokio::time::sleep(duration) => false,
        _ = shutdown.changed() => *shutdown.borrow(),
    }
}

fn bounded_backoff(base: Duration, cap: Duration, exponent: u32) -> Duration {
    base.saturating_mul(1u32.checked_shl(exponent.min(30)).unwrap_or(u32::MAX))
        .min(cap)
}

#[derive(Debug)]
pub enum ProcessError {
    Permanent(&'static str),
    Transient(String),
}

impl ProcessError {
    fn database(error: sqlx::Error) -> Self {
        if let sqlx::Error::Database(database_error) = &error
            && let Some(pg_error) = database_error.try_downcast_ref::<PgDatabaseError>()
        {
            let code = pg_error.code();
            if code.starts_with("22") || code.starts_with("23") {
                return Self::Permanent("rejected_by_db");
            }
        }
        Self::Transient(error.to_string())
    }

    fn permanent(&self) -> bool {
        matches!(self, Self::Permanent(_))
    }

    fn reason(&self) -> &'static str {
        match self {
            Self::Permanent(reason) => reason,
            Self::Transient(_) => "transient",
        }
    }

    fn transient(error: impl std::fmt::Display) -> Self {
        Self::Transient(error.to_string())
    }
}

impl std::fmt::Display for ProcessError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Permanent(reason) => write!(f, "permanent event error: {reason}"),
            Self::Transient(message) => write!(f, "{message}"),
        }
    }
}

#[derive(Debug)]
pub enum WorkerError {
    Database(String),
    Outbox(String),
    Broker(String),
    Kafka(String),
}

impl WorkerError {
    fn database(error: impl std::fmt::Display) -> Self {
        Self::Database(error.to_string())
    }

    fn outbox(error: impl std::fmt::Display) -> Self {
        Self::Outbox(error.to_string())
    }
}

impl std::fmt::Display for WorkerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database: {error}"),
            Self::Outbox(error) => write!(f, "outbox: {error}"),
            Self::Broker(error) => write!(f, "broker: {error}"),
            Self::Kafka(error) => write!(f, "kafka: {error}"),
        }
    }
}

impl std::error::Error for WorkerError {}
