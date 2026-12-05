//! Canonical events and the transactional outbox (`app/events/outbox.py`, `events/poller.py`).
//!
//! * Topic `auth.events` (key = `userId`, except where a builder passes another key); the topic and key
//!   are part of the cross-service contract (telemetry-svc, messaging-svc, ws-gateway, email-worker,
//!   task-svc, integrations-svc, sticky-svc consume it).
//! * Envelope: `eventId` (UUIDv7), `orgId`, `occurredAt` (UTC, milliseconds, `Z`), `type`, then the
//!   payload keys whose value is not null.
//! * [`enqueue_event`] inserts the outbox row in the caller's transaction (`id` UUIDv7).
//! * [`redact_for_publish`]: for [`SECRET_EVENT_TYPES`] the raw secret/PII fields
//!   (`resetUrl`, `verifyUrl`, `inviteUrl`, `ownerEmail`, `recipientEmail`) are stripped before Kafka and
//!   `outboxId` is added; email-worker pulls the secret back over the authenticated internal route
//!   `GET /internal/outbox-events/{outboxId}`. The stored row keeps its full payload.
//! * [`Poller`] drains the outbox exactly as the legacy `OutboxPoller` (advisory lock key
//!   `taskboard:auth:outbox-drain`, batch 100, 500 ms poll, backoff doubling to 60 s, oversize (> 1 MiB) quarantine, failure counted in a SEPARATE transaction, 600 attempts).
//!
//! The shared `bliss-outbox-worker` cannot be used as is because its `Publish` trait does not pass the row id, which
//! `redact_for_publish` needs for `outboxId` (docs/migration/rust/auth-svc-migration.md (section "Merged record: auth-svc requests to the lead"): SHARED-CRATE-REQUESTS).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use bliss_db::{Db, Tx};
use bliss_kafka::partitioner::Partitioner;
use bliss_kafka::producer::{Message, Producer};
use bliss_kafka::security::SecurityConfig;
use bliss_observability::time::UtcTime;
use bliss_outbox::OutboxTx;
use serde_json::{Map, Value};
use tokio::sync::{Mutex, watch};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::dbx;
use crate::error::ApiResult;
use crate::pyjson;

pub const TOPIC_AUTH: &str = "auth.events";
pub const DRAIN_LOCK_KEY: &str = "taskboard:auth:outbox-drain";
pub const BATCH_LIMIT: i64 = 100;
pub const POLL_INTERVAL: Duration = Duration::from_millis(500);
pub const BACKOFF_CAP: Duration = Duration::from_secs(60);
pub const FAILURE_LOG_EVERY: u32 = 10;
/// `outbox_dlq.MAX_PUBLISH_BYTES` / `MAX_PUBLISH_ATTEMPTS` (shared Python module; the shared Rust crates
/// carry the same constants).
pub const MAX_PUBLISH_BYTES: usize = 1 << 20;
pub const MAX_PUBLISH_ATTEMPTS: i32 = 600;

pub const SECRET_EVENT_TYPES: &[&str] = &[
    "password.reset.requested",
    "email.verification.requested",
    "invite.created",
    "org.delete_requested",
    "org.delete_cancelled",
    "org.delete_expiring",
    "billing.notice",
];

const SECRET_URL_FIELDS: &[&str] = &[
    "resetUrl",
    "verifyUrl",
    "inviteUrl",
    "ownerEmail",
    "recipientEmail",
];

/// `build_event`: payload entries that are `Value::Null` are dropped.
pub fn build_event(event_type: &str, org_id: &str, payload: Vec<(&str, Value)>) -> Value {
    let mut event = Map::new();
    event.insert(
        "eventId".into(),
        Value::String(dbx::new_uuid().hyphenated().to_string()),
    );
    event.insert("orgId".into(), Value::String(org_id.to_owned()));
    event.insert(
        "occurredAt".into(),
        Value::String(UtcTime::now().rfc3339_millis()),
    );
    event.insert("type".into(), Value::String(event_type.to_owned()));
    for (key, value) in payload {
        if !value.is_null() {
            event.insert(key.to_owned(), value);
        }
    }
    Value::Object(event)
}

/// The routing-event envelope (`routing/events.py::_envelope`): `eventId`, `type`, `occurredAt`, then the fields; NO `orgId`.
pub fn build_event_raw(event_type: &str, payload: Vec<(&str, Value)>) -> Value {
    let mut event = Map::new();
    event.insert(
        "eventId".into(),
        Value::String(dbx::new_uuid().hyphenated().to_string()),
    );
    event.insert("type".into(), Value::String(event_type.to_owned()));
    event.insert(
        "occurredAt".into(),
        Value::String(UtcTime::now().rfc3339_millis()),
    );
    for (key, value) in payload {
        event.insert(key.to_owned(), value);
    }
    Value::Object(event)
}

/// `enqueue_event`: the outbox INSERT in the caller's transaction. Returns the outbox row id.
pub async fn enqueue_event(
    tx: &mut Tx,
    topic: &str,
    kafka_key: &str,
    event: &Value,
) -> ApiResult<Uuid> {
    let id = dbx::new_uuid();
    sqlx::query(
        "INSERT INTO outbox (id, topic, kafka_key, payload) VALUES ($1, $2, $3, CAST($4 AS jsonb))",
    )
    .bind(id)
    .bind(topic)
    .bind(kafka_key)
    .bind(pyjson::dumps_default(event))
    .execute(tx.conn())
    .await?;
    Ok(id)
}

/// Shorthand for the `auth.events` topic keyed by `userId`.
pub async fn emit_auth_event(
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
    event_type: &str,
    extra: Vec<(&str, Value)>,
) -> ApiResult<()> {
    let mut payload = vec![("userId", Value::String(user_id.to_owned()))];
    payload.extend(extra);
    let event = build_event(event_type, org_id, payload);
    enqueue_event(tx, TOPIC_AUTH, user_id, &event).await?;
    Ok(())
}

/// `_redact_for_publish`.
pub fn redact_for_publish(row_id: Uuid, payload: &Value) -> Value {
    let Some(object) = payload.as_object() else {
        return payload.clone();
    };
    let is_secret = object
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|t| SECRET_EVENT_TYPES.contains(&t));
    if !is_secret {
        return payload.clone();
    }
    let mut redacted: Map<String, Value> = object
        .iter()
        .filter(|(k, _)| !SECRET_URL_FIELDS.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    redacted.insert(
        "outboxId".into(),
        Value::String(row_id.hyphenated().to_string()),
    );
    Value::Object(redacted)
}

/// Where a drained row goes; a trait so tests can record or fail without a broker.
pub trait Sink: Send + Sync {
    fn send(
        &self,
        topic: &str,
        key: &[u8],
        value: &[u8],
    ) -> impl std::future::Future<Output = Result<(), String>> + Send;
}

/// One lazily-created `bliss-kafka` producer per topic (never connects at construction).
pub struct KafkaSink {
    brokers: Vec<String>,
    security: SecurityConfig,
    producers: Mutex<std::collections::HashMap<String, Arc<Producer>>>,
}

impl KafkaSink {
    pub fn new(brokers: Vec<String>, security: SecurityConfig) -> Self {
        Self {
            brokers,
            security,
            producers: Mutex::new(Default::default()),
        }
    }
}

impl Sink for KafkaSink {
    async fn send(&self, topic: &str, key: &[u8], value: &[u8]) -> Result<(), String> {
        let mut producers = self.producers.lock().await;
        if !producers.contains_key(topic) {
            producers.insert(
                topic.to_owned(),
                Arc::new(
                    Producer::new(
                        self.brokers.clone(),
                        topic.to_owned(),
                        self.security.clone(),
                    )
                    .client_id("auth-svc")
                    // The legacy producer is Python/aiokafka: its default partitioner is murmur2, and per-key order depends on
                    // a key keeping its partition across the Python -> Rust switch.
                    .partitioner(Partitioner::Murmur2),
                ),
            );
        }
        let producer = producers
            .get(topic)
            .ok_or_else(|| "producer construction failed".to_owned())?
            .clone();
        drop(producers);
        producer
            .publish(&[Message {
                key: key.to_vec(),
                value: value.to_vec(),
            }])
            .await
            .map_err(|e| e.to_string())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DrainError {
    #[error("database: {0}")]
    Database(String),
    #[error("broker: {0}")]
    Broker(String),
}

fn db_err(e: impl std::fmt::Display) -> DrainError {
    DrainError::Database(e.to_string())
}

pub struct Poller<S> {
    db: Db,
    sink: S,
}

impl<S: Sink + 'static> Poller<S> {
    pub fn new(db: Db, sink: S) -> Self {
        Self { db, sink }
    }

    pub fn spawn(self, shutdown: watch::Receiver<bool>) -> JoinHandle<()> {
        tokio::spawn(self.run(shutdown))
    }

    async fn run(self, mut shutdown: watch::Receiver<bool>) {
        let mut failures = 0u32;
        tracing::info!("outbox_poller_started");
        while !*shutdown.borrow() {
            let sleep = match self.drain_once().await {
                Ok(_) => {
                    failures = 0;
                    POLL_INTERVAL
                }
                Err(error) => {
                    failures = failures.saturating_add(1);
                    if failures == 1 || failures.is_multiple_of(FAILURE_LOG_EVERY) {
                        tracing::warn!(error = %error, consecutive_failures = failures, "outbox_drain_error");
                    }
                    let factor = 1u32 << (failures - 1).min(10);
                    (POLL_INTERVAL * factor).min(BACKOFF_CAP)
                }
            };
            tokio::select! {
                () = tokio::time::sleep(sleep) => {}
                _ = shutdown.changed() => {}
            }
        }
        tracing::info!("outbox_poller_stopped");
    }

    /// `_drain_once`: the number of rows published.
    pub async fn drain_once(&self) -> Result<usize, DrainError> {
        // One replica drains per cycle (B-AUTH-16, per-key publish order). The lock is session-level on a dedicated
        // connection, so NO transaction is open across the Kafka publish; leases still recover a crashed drainer's rows.
        let Some(lock) = self.db
            .try_session_advisory_lock(DRAIN_LOCK_KEY)
            .await
            .map_err(db_err)?
        else {
            return Ok(0);
        };
        let result = self.drain_locked().await;
        lock.release().await;
        result
    }

    async fn drain_locked(&self) -> Result<usize, DrainError> {
        let owner = format!(
            "auth-svc-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |duration| duration.as_nanos())
        );
        let mut tx = self
            .db
            .begin_system(bliss_db::system::SystemPurpose::CrossOrgWorker)
            .await
            .map_err(db_err)?;
        let rows = OutboxTx::claim_with_lease_tx(tx.conn(), BATCH_LIMIT, &owner)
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
            let n = OutboxTx::quarantine_oversize(tx.conn(), &oversized, MAX_PUBLISH_BYTES)
                .await
                .map_err(db_err)?;
            metrics::counter!("outbox_dead_lettered_total", "service" => "auth-svc", "reason" => "oversize").increment(n);
        }
        let skip: HashSet<Uuid> = oversized.iter().copied().collect();
        tx.commit().await.map_err(db_err)?;

        let mut published: Vec<String> = Vec::new();
        let mut failure: Option<(Uuid, String)> = None;
        for row in rows {
            let id = Uuid::parse_str(&row.id)
                .map_err(|_| db_err("outbox row has an invalid UUID primary key"))?;
            if skip.contains(&id) {
                continue;
            }
            let payload: Value =
                serde_json::from_str(&row.payload).unwrap_or(Value::String(row.payload.clone()));
            let redacted = redact_for_publish(id, &payload);
            let value = match &redacted {
                Value::Object(_) | Value::Array(_) => pyjson::dumps_default(&redacted),
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            let key = row.kafka_key.as_deref().unwrap_or_default();
            match self
                .sink
                .send(&row.topic, key.as_bytes(), value.as_bytes())
                .await
            {
                Ok(()) => published.push(row.id),
                Err(error) => {
                    failure = Some((id, error));
                    break;
                }
            }
        }
        let mut completion = self
            .db
            .begin_system(bliss_db::system::SystemPurpose::CrossOrgWorker)
            .await
            .map_err(db_err)?;
        let published_ids: Vec<Uuid> = published
            .iter()
            .filter_map(|id| Uuid::parse_str(id).ok())
            .collect();
        OutboxTx::mark_published_with_lease_tx(completion.conn(), &published_ids, &owner)
            .await
            .map_err(db_err)?;
        if let Some((id, error)) = &failure {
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
                metrics::counter!("outbox_dead_lettered_total", "service" => "auth-svc", "reason" => "poison").increment(1);
            }
        }
        completion.commit().await.map_err(db_err)?;
        if let Some((_, error)) = failure {
            return Err(DrainError::Broker(error));
        }
        Ok(published.len())
    }

    pub async fn drain_once_legacy(&self) -> Result<usize, DrainError> {
        let mut tx = self
            .db
            .begin_system(bliss_db::system::SystemPurpose::CrossOrgWorker)
            .await
            .map_err(db_err)?;
        if !OutboxTx::try_advisory_lock(tx.conn(), DRAIN_LOCK_KEY)
            .await
            .map_err(db_err)?
        {
            tx.rollback().await.map_err(db_err)?;
            return Ok(0);
        }
        let rows = OutboxTx::claim(tx.conn(), BATCH_LIMIT)
            .await
            .map_err(db_err)?;
        if rows.is_empty() {
            tx.commit().await.map_err(db_err)?;
            return Ok(0);
        }
        let oversize: Vec<Uuid> = rows
            .iter()
            .filter(|r| r.payload.len() > MAX_PUBLISH_BYTES)
            .filter_map(|r| Uuid::parse_str(&r.id).ok())
            .collect();
        if !oversize.is_empty() {
            let n = OutboxTx::quarantine_oversize(tx.conn(), &oversize, MAX_PUBLISH_BYTES)
                .await
                .map_err(db_err)?;
            metrics::counter!("outbox_dead_lettered_total", "service" => "auth-svc", "reason" => "oversize").increment(n);
            tracing::error!(
                count = oversize.len(),
                limit_bytes = MAX_PUBLISH_BYTES,
                "outbox_dead_lettered_oversize: events accepted but never published"
            );
        }
        let skip: HashSet<Uuid> = oversize.iter().copied().collect();
        let mut published: Vec<Uuid> = Vec::new();
        let mut failure: Option<(Uuid, String)> = None;
        for row in rows {
            let id = Uuid::parse_str(&row.id)
                .map_err(|_| db_err("outbox row has an invalid UUID primary key"))?;
            if skip.contains(&id) {
                continue;
            }
            let payload: Value =
                serde_json::from_str(&row.payload).unwrap_or(Value::String(row.payload.clone()));
            let redacted = redact_for_publish(id, &payload);
            let value = match &redacted {
                Value::Object(_) | Value::Array(_) => pyjson::dumps_default(&redacted),
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            let key = row.kafka_key.as_deref().unwrap_or_default();
            match self
                .sink
                .send(&row.topic, key.as_bytes(), value.as_bytes())
                .await
            {
                Ok(()) => published.push(id),
                Err(e) => {
                    failure = Some((id, e));
                    break;
                }
            }
        }
        OutboxTx::mark_published(tx.conn(), &published)
            .await
            .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;
        if !published.is_empty() {
            tracing::info!(count = published.len(), "outbox_published");
        }
        let Some((id, error)) = failure else {
            return Ok(published.len());
        };
        // A SEPARATE transaction, deliberately: the attempt counter must be committed even though the row stays unpublished.
        let mut tx = self
            .db
            .begin_system(bliss_db::system::SystemPurpose::CrossOrgWorker)
            .await
            .map_err(db_err)?;
        let quarantined =
            OutboxTx::record_publish_failure(tx.conn(), id, &error, MAX_PUBLISH_ATTEMPTS)
                .await
                .map_err(db_err)?;
        tx.commit().await.map_err(db_err)?;
        if quarantined {
            metrics::counter!("outbox_dead_lettered_total", "service" => "auth-svc", "reason" => "poison").increment(1);
            tracing::error!(attempts = MAX_PUBLISH_ATTEMPTS, error = %error.chars().take(200).collect::<String>(), "outbox_dead_lettered_after_retries: events accepted but never published");
        }
        Err(DrainError::Broker(error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn envelope_has_the_canonical_keys_and_drops_nulls() {
        let e = build_event(
            "user.created",
            "org-1",
            vec![("userId", json!("u")), ("avatar", Value::Null)],
        );
        assert_eq!(e["type"], "user.created");
        assert_eq!(e["orgId"], "org-1");
        assert_eq!(e["userId"], "u");
        assert!(e.get("avatar").is_none());
        assert!(e["occurredAt"].as_str().is_some_and(|s| s.ends_with('Z')));
        assert_eq!(e["eventId"].as_str().map(str::len), Some(36));
    }

    #[test]
    fn secret_event_types_are_stripped_and_get_an_outbox_id() {
        let id = Uuid::nil();
        let payload = json!({"type": "invite.created", "inviteUrl": "https://x", "recipientEmail": "a@b", "orgId": "o"});
        let out = redact_for_publish(id, &payload);
        assert!(out.get("inviteUrl").is_none() && out.get("recipientEmail").is_none());
        assert_eq!(out["outboxId"], "00000000-0000-0000-0000-000000000000");
        assert_eq!(out["orgId"], "o");
        let other = json!({"type": "user.created", "email": "a@b"});
        assert_eq!(redact_for_publish(id, &other), other);
    }

    #[test]
    fn the_secret_type_list_matches_legacy() {
        assert_eq!(SECRET_EVENT_TYPES.len(), 7);
        assert!(SECRET_EVENT_TYPES.contains(&"billing.notice"));
    }
}
