//! Kafka -> `activity_events`: the Rust port of `services/telemetry-svc/app/consumer.py` and
//! `consumer_batch.py`.
//!
//! Group `telemetry-svc`, FIVE topics (the activity record spans the whole product): `auth.events`,
//! `task.events.v1`, `messaging.events.v1`, `notification.events.v1`, `integration.events.v1`. What each event
//! becomes is declared in `event_mapping.rs`.
//!
//! `auto.offset.reset` is `latest`, NOT `earliest`: a brand-new group pointed at `earliest` would replay every
//! event these topics ever held into partitions never created for those dates, turning a routine first deploy
//! into a flood. Telemetry starts when it is switched on; it is not a backfill tool.
//!
//! Delivery guarantees (batching is an efficiency change and must not become a correctness one):
//! * offsets advance only AFTER the database transaction commits (manual commit);
//! * every row is claimed in `consumed_events` inside that same transaction, so a redelivered batch writes
//!   nothing twice (and one fetch can legitimately carry the same event id twice: producer retry; only the
//!   first occurrence is written);
//! * a message that cannot become a row is SKIPPED, never failed: an unmapped type is ordinary traffic and a
//!   malformed one must not block its own partition forever;
//! * a TRANSIENT error abandons the whole batch uncommitted and SEEKS every partition back to the batch's
//!   first message (not committing alone is not enough: the fetch position has already moved, so the next
//!   fetch would succeed and its commit would advance the offset past the failed batch, skipping it
//!   permanently); dedup makes the redo free;
//! * a PERMANENT rejection by PostgreSQL (SQLSTATE class 22/23) rolls back the transaction and would fail
//!   identically forever, so the batch is retried row by row, each in its own transaction, and the rejected
//!   row is logged, counted and skipped;
//! * ordering is preserved: rows accumulate into a pending batch, but a control event (`org.deleted`)
//!   FLUSHES it first, so a purge still lands after the rows that preceded it and before the rows that follow.
//!
//! `org.deleted` is deliberately NOT dedup-claimed: a claim writes to `consumed_events`, which the purge is
//! about to empty for the org, so a claim would be deleted by its own handler and a redelivery would look
//! new. The purge is idempotent, which is the property that matters.
//!
//! Connect failures back off exponentially (1 s to 30 s) and keep reconnecting; the consumer does not
//! connect at startup because the broker may not be up yet when the daemon restarts containers.
//!
//! Not ported (observability only, no semantics): the OpenTelemetry CONSUMER span per message (no OpenTelemetry crate is
//! in `Cargo.lock`); `trace::from_kafka_headers` implements the `traceparent` extraction the legacy `extract_context`
//! does, and nothing here produces Kafka messages, so there is no producer-side injection to port. The stuck-consumer
//! gauges (`bliss_kafka::stuck`) are published.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use bliss_db::Db;
use bliss_db::system::SystemPurpose;
use bliss_kafka::consumer::{Consumer, ReceivedMessage};
use bliss_kafka::security::SecurityConfig;
use bliss_kafka::stuck::StuckTracker;
use chrono::Utc;
use serde_json::Value;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::activity::{ActivityRow, InsertError, insert_events_classified};
use crate::api::{TelemetryCryptor, WriteLimits};
use crate::event_mapping::to_claimable;
use crate::purge::purge_org;

pub const GROUP_ID: &str = "telemetry-svc";
pub const TOPICS: [&str; 5] = [
    "auth.events",
    "task.events.v1",
    "messaging.events.v1",
    "notification.events.v1",
    "integration.events.v1",
];
/// Events that are NOT timeline rows and keep their own transaction.
const CONTROL_TYPES: [&str; 1] = ["org.deleted"];

const MAX_BATCH_SIZE: usize = 200;
/// A latency budget, not a throughput knob: activity events feed a timeline that is read later, so a quarter
/// second of extra batching costs nothing observable and collects a much fuller batch.
const BATCH_LINGER: Duration = Duration::from_millis(250);
/// Backoff after a transient failure, paired with the seek-back (without a pause a batch that fails
/// instantly would spin at full speed).
const RETRY_BACKOFF: Duration = Duration::from_secs(1);
const RECONNECT_BASE: Duration = Duration::from_secs(1);
const RECONNECT_MAX: Duration = Duration::from_secs(30);

#[derive(Debug, thiserror::Error)]
pub enum ConsumeError {
    #[error("database: {0}")]
    Database(String),
    #[error("broker: {0}")]
    Broker(String),
}

#[derive(Clone)]
pub struct ConsumerDeps {
    pub db: Db,
    pub cryptor: Arc<TelemetryCryptor>,
    pub limits: WriteLimits,
}

pub fn spawn_consumer(
    deps: ConsumerDeps,
    brokers: Vec<String>,
    security: SecurityConfig,
    mut shutdown: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        // Observation only (stuck-consumer gauges the PythonConsumerStuckOnOneEvent alert reads; `for: 30m`): no
        // commit, retry or seek-back decision depends on it. ONE tracker spans reconnects; it is zeroed only on
        // deliberate shutdown.
        let mut stuck = StuckTracker::new("telemetry-svc", GROUP_ID);
        let mut attempt = 0u32;
        while !*shutdown.borrow() {
            let consumer = match Consumer::with_offset_reset(
                &brokers,
                GROUP_ID,
                &TOPICS,
                security.clone(),
                "latest",
            ) {
                Ok(consumer) => consumer,
                Err(error) => {
                    attempt = attempt.saturating_add(1);
                    let delay = backoff(attempt - 1);
                    tracing::warn!(attempt, next_delay_s = delay.as_secs(), error = %error, "kafka_connect_retry");
                    if wait_for(&mut shutdown, delay).await {
                        break;
                    }
                    continue;
                }
            };
            attempt = 0;
            tracing::info!(topics = ?TOPICS, "consumer_connected");
            if let Err(error) = consume_loop(&deps, &consumer, &mut stuck, &mut shutdown).await {
                tracing::warn!(error = %error, "consume_loop_error_reconnecting");
            }
        }
        stuck.on_shutdown();
        tracing::info!("consumer_stopped");
    })
}

async fn consume_loop(
    deps: &ConsumerDeps,
    consumer: &Consumer,
    stuck: &mut StuckTracker,
    shutdown: &mut watch::Receiver<bool>,
) -> Result<(), ConsumeError> {
    while !*shutdown.borrow() {
        let batch = tokio::select! {
            _ = shutdown.changed() => return Ok(()),
            result = consumer.recv_batch(MAX_BATCH_SIZE, BATCH_LINGER) => {
                result.map_err(|error| ConsumeError::Broker(error.to_string()))?
            }
        };
        if batch.is_empty() {
            continue;
        }
        stuck.on_batch_fetched(&batch);
        let partitions = by_partition(&batch);
        if process_batch(deps, &partitions).await {
            for ((topic, partition), messages) in &partitions {
                if let Some(last) = messages.last() {
                    consumer
                        .commit_offset(topic, *partition, last.offset)
                        .map_err(|error| ConsumeError::Broker(error.to_string()))?;
                }
            }
            stuck.on_commit(partitions.iter().map(|((topic, _), _)| topic.as_str()));
            continue;
        }
        // Transient failure: rewind every partition to the first message of this batch so it is genuinely
        // retried, then pause.
        for ((topic, partition), messages) in &partitions {
            if let Some(first) = messages.first() {
                let _ = consumer.seek(topic, *partition, first.offset);
            }
        }
        if wait_for(shutdown, RETRY_BACKOFF).await {
            return Ok(());
        }
    }
    Ok(())
}

/// Handle one fetch of already-received messages (the unit the loop commits or rewinds). `true` if the
/// offsets may advance. Exposed so the batch semantics can be exercised without a broker.
pub async fn process_messages(deps: &ConsumerDeps, batch: &[ReceivedMessage]) -> bool {
    let partitions = by_partition(batch);
    process_batch(deps, &partitions).await
}

type Partitions<'a> = Vec<((String, i32), Vec<&'a ReceivedMessage>)>;

/// Group a fetch by `(topic, partition)` in first-seen order, each partition's messages in offset order.
fn by_partition(batch: &[ReceivedMessage]) -> Partitions<'_> {
    let mut grouped: Partitions<'_> = Vec::new();
    for message in batch {
        let key = (message.topic.clone(), message.partition);
        match grouped.iter_mut().find(|(existing, _)| *existing == key) {
            Some((_, messages)) => messages.push(message),
            None => grouped.push((key, vec![message])),
        }
    }
    for (_, messages) in &mut grouped {
        messages.sort_by_key(|message| message.offset);
    }
    grouped
}

/// Handle one fetch. `true` if the offsets may advance.
async fn process_batch(deps: &ConsumerDeps, partitions: &Partitions<'_>) -> bool {
    let mut pending: Vec<(ActivityRow, Uuid)> = Vec::new();
    let result: Result<(), ConsumeError> = async {
        for (_, messages) in partitions {
            for message in messages {
                // A malformed record is skippable, never a fetch failure.
                let Some(event) = decode_event(message) else {
                    continue;
                };
                let Some(kind) = event.get("type").and_then(Value::as_str) else {
                    if let Some(claimable) = to_claimable(&event, Utc::now(), &deps.limits) {
                        pending.push(claimable);
                    }
                    continue;
                };
                if CONTROL_TYPES.contains(&kind) {
                    flush_isolating(deps, &pending).await?;
                    pending.clear();
                    handle_control(deps, &event).await?;
                    continue;
                }
                if let Some(claimable) = to_claimable(&event, Utc::now(), &deps.limits) {
                    pending.push(claimable);
                }
            }
        }
        flush_isolating(deps, &pending).await
    }
    .await;
    match result {
        Ok(()) => true,
        Err(error) => {
            // Never kill the consume loop.
            tracing::error!(
                error = %error,
                messages = partitions.iter().map(|(_, m)| m.len()).sum::<usize>(),
                "event_batch_error"
            );
            false
        }
    }
}

/// Keep malformed Kafka records skippable instead of failing the fetch. Only a JSON OBJECT is an event.
fn decode_event(message: &ReceivedMessage) -> Option<Value> {
    let payload = message.payload.as_deref()?;
    match serde_json::from_slice::<Value>(payload) {
        Ok(value @ Value::Object(_)) => Some(value),
        Ok(_) => None,
        Err(_) => {
            tracing::warn!("malformed_kafka_event_skipped");
            None
        }
    }
}

/// `_flush`, but one row the database rejects cannot fail the batch (see the module docs).
async fn flush_isolating(
    deps: &ConsumerDeps,
    pending: &[(ActivityRow, Uuid)],
) -> Result<(), ConsumeError> {
    match flush(deps, pending).await {
        Ok(()) => return Ok(()),
        Err(error) if !error.is_permanent() => {
            return Err(ConsumeError::Database(error.to_string()));
        }
        Err(error) => {
            tracing::warn!(rows = pending.len(), sqlstate = ?error.sqlstate(), "event_batch_rejected_isolating");
        }
    }
    for item in pending {
        match flush(deps, std::slice::from_ref(item)).await {
            Ok(()) => {}
            Err(error) if error.is_permanent() => {
                metrics::counter!("telemetry_events_skipped_total", "reason" => "rejected_by_db")
                    .increment(1);
                tracing::error!(
                    reason = "rejected_by_db", sqlstate = ?error.sqlstate(), event_id = %item.1, "event_skipped"
                );
            }
            Err(error) => return Err(ConsumeError::Database(error.to_string())),
        }
    }
    Ok(())
}

/// Write one transaction's worth of activity rows. Raises on failure, which the caller turns into "do not
/// advance the offsets": a half-written batch that reported success is the one outcome that would break the
/// dedup contract.
async fn flush(deps: &ConsumerDeps, pending: &[(ActivityRow, Uuid)]) -> Result<(), InsertError> {
    if pending.is_empty() {
        return Ok(());
    }
    // Cross-org background worker: it projects events for EVERY org off one stream, so there is no single
    // request org to scope to.
    let mut tx = deps
        .db
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .map_err(|error| InsertError::Other(format!("begin: {error}")))?;
    let ids: Vec<Uuid> = pending.iter().map(|(_, id)| *id).collect();
    let claimed = claim_many(&mut tx, &ids).await?;
    // A single fetch can carry the same event id twice (producer retry). These are server-observed rows
    // (no client_event_id), so the unique index would not catch the duplicate: keep the first occurrence.
    let mut seen: HashSet<Uuid> = HashSet::new();
    let rows: Vec<ActivityRow> = pending
        .iter()
        .filter(|(_, id)| claimed.contains(id) && seen.insert(*id))
        .map(|(row, _)| row.clone())
        .collect();
    if !rows.is_empty() {
        insert_events_classified(&mut tx, &deps.cryptor, &deps.limits, &rows).await?;
    }
    tx.commit()
        .await
        .map_err(|error| InsertError::Other(format!("commit: {error}")))
}

/// Claim many events in ONE statement and return the ids this process won. `ON CONFLICT DO NOTHING` has no
/// rollback side effect (the old per-event helper's rollback on a duplicate would discard the whole batch's
/// work, including the transaction-local RLS setting), and `RETURNING` says exactly which ids were new.
/// DISTINCT because one fetch can carry the same event twice.
async fn claim_many(tx: &mut bliss_db::Tx, ids: &[Uuid]) -> Result<HashSet<Uuid>, sqlx::Error> {
    if ids.is_empty() {
        return Ok(HashSet::new());
    }
    let won = sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO consumed_events (event_id) \
         SELECT DISTINCT unnest(CAST($1 AS uuid[])) ON CONFLICT DO NOTHING RETURNING event_id",
    )
    .bind(ids)
    .fetch_all(tx.conn())
    .await?;
    Ok(won.into_iter().collect())
}

/// The one event type that is not a timeline row, kept in its own transaction. The whole workspace is gone:
/// deleting the org's rows is the half crypto-shred cannot do. A non-UUID `orgId` makes the purge fail on
/// every attempt, which would wedge the consumer, so it is skipped and counted instead.
async fn handle_control(deps: &ConsumerDeps, event: &Value) -> Result<(), ConsumeError> {
    if event.get("type").and_then(Value::as_str) != Some("org.deleted") {
        return Ok(());
    }
    let Some(raw) = event
        .get("orgId")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
    else {
        return Ok(());
    };
    match Uuid::parse_str(raw) {
        Ok(org) => purge_org(&deps.db, &deps.cryptor, org)
            .await
            .map(|_| ())
            .map_err(|error| ConsumeError::Database(error.to_string())),
        Err(_) => {
            metrics::counter!("telemetry_events_skipped_total", "reason" => "id_not_a_uuid")
                .increment(1);
            tracing::warn!(field = "orgId", "event_id_not_a_uuid");
            Ok(())
        }
    }
}

fn backoff(exponent: u32) -> Duration {
    RECONNECT_BASE
        .saturating_mul(1u32.checked_shl(exponent.min(30)).unwrap_or(u32::MAX))
        .min(RECONNECT_MAX)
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
    use bliss_kafka::consumer::Header;

    fn message(topic: &str, partition: i32, offset: i64, payload: Option<&str>) -> ReceivedMessage {
        ReceivedMessage {
            topic: topic.into(),
            partition,
            offset,
            key: None,
            payload: payload.map(|text| text.as_bytes().to_vec()),
            headers: Vec::<Header>::new(),
            timestamp: None,
        }
    }

    #[test]
    fn a_fetch_is_grouped_by_partition_in_offset_order() {
        let batch = vec![
            message("auth.events", 1, 7, None),
            message("task.events.v1", 0, 3, None),
            message("auth.events", 1, 5, None),
            message("auth.events", 0, 9, None),
        ];
        let grouped = by_partition(&batch);
        let keys: Vec<(&str, i32)> = grouped.iter().map(|((t, p), _)| (t.as_str(), *p)).collect();
        assert_eq!(
            keys,
            [
                ("auth.events", 1),
                ("task.events.v1", 0),
                ("auth.events", 0)
            ],
            "first-seen order"
        );
        let offsets: Vec<i64> = grouped[0].1.iter().map(|m| m.offset).collect();
        assert_eq!(
            offsets,
            [5, 7],
            "offset order within a partition, so the last one is the commit point"
        );
    }

    #[test]
    fn only_a_json_object_is_an_event() {
        assert!(decode_event(&message("t", 0, 0, Some(r#"{"type":"x"}"#))).is_some());
        for bad in [
            Some("[1,2]"),
            Some("\"str\""),
            Some("not json"),
            Some(""),
            None,
        ] {
            assert!(decode_event(&message("t", 0, 0, bad)).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn reconnect_backoff_doubles_to_a_cap() {
        let seconds: Vec<u64> = (0..8).map(|n| backoff(n).as_secs()).collect();
        assert_eq!(seconds, [1, 2, 4, 8, 16, 30, 30, 30]);
    }

    #[test]
    fn the_topic_list_and_group_are_the_legacy_contract() {
        assert_eq!(GROUP_ID, "telemetry-svc");
        assert_eq!(
            TOPICS,
            [
                "auth.events",
                "task.events.v1",
                "messaging.events.v1",
                "notification.events.v1",
                "integration.events.v1"
            ]
        );
        assert_eq!(CONTROL_TYPES, ["org.deleted"]);
    }
}
