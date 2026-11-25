//! Kafka consumer: the Rust port of `services/task-svc/app/consumer.py`.
//!
//! Group `task-svc` on two topics, dispatching on `event.type` so one consumer-group lag is monitored:
//! * `auth.events`: `user.created` creates the `user_projection` row; `user.deactivated`,
//!   `user.reactivated` and `user.removed` flip `active` (the row is KEPT: tasks reference assignee and
//!   allocator ids and resolve their names here, so a removed member's completed work still renders with
//!   their name; inactive only stops the roster and picker offering them); `org.deleted` purges the org.
//! * `messaging.events.v1`: `channel.member.joined` retroactively assigns every ACTIVE channel-allocated
//!   task (at least one SENT/ACKNOWLEDGED assignee, deadline not passed) the new member is not already on,
//!   with a `task.assigned` event each, so the sticky-note flow fires as if they had joined first.
//!
//! Everything else on these topics is intentionally ignored. `auto.offset.reset` is `earliest` (unlike
//! telemetry-svc's `latest`).
//!
//! Delivery semantics, preserved:
//! * Each handler owns its own system-scope transaction, its own `consumed_events` claim and its own commit:
//!   handlers are heterogeneous and rare, and merging them would let one failure roll back another.
//! * Offsets are committed ONCE per fetch, only after every handler in it has finished, so a crash redelivers.
//! * A handler failure stops the batch (it is NOT logged and skipped, which in the earlier version turned a
//!   transient database hiccup into a silently dropped user or purge). The loop SEEKS every partition back to
//!   the batch's first message and retries with exponential backoff (1 s doubling to 30 s by the highest
//!   attempt count). Seeking is what makes "offsets follow success" true: not committing alone would let the
//!   next fetch's commit carry the offset past the failed batch.
//! * A message that fails `MAX_HANDLER_ATTEMPTS` (8) times in a row can never be fixed by retrying harder: it
//!   is logged as `event_handle_dead_lettered` and SKIPPED so it cannot block its partition. The legacy
//!   contract has no dead-letter TOPIC for this consumer, so none is invented.
//! * Dedup claims go in `consumed_events` inside the handler's transaction, so redelivery is a no-op.
//!   `org.deleted` is deliberately NOT claimed (the purge is idempotent instead).
//! * A malformed (non-JSON) record is skippable, never a fetch failure.
//!
//! Connect failures back off exponentially (1 s to 30 s) and keep reconnecting. Not ported: OpenTelemetry
//! consumer spans (observability only). The stuck-consumer gauges (`bliss_kafka::stuck`) are published.
//!
//! Timestamps are cast by PostgreSQL (`CAST(... AS timestamptz)`) rather than parsed here, so the crate needs
//! no date-time library (owner decision D-C1); an unparsable timestamp is a handler failure, as the legacy
//! `fromisoformat` ValueError was.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use bliss_db::system::SystemPurpose;
use bliss_db::{Db, Tx};
use bliss_kafka::consumer::{Consumer, ReceivedMessage};
use bliss_kafka::security::SecurityConfig;
use bliss_kafka::stuck::StuckTracker;
use serde_json::Value;
use sqlx::Row;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::app::{TaskCryptor, database_timestamp, enqueue_task_event};
use crate::events::{TaskAssigned, task_assigned};
use crate::purge::purge_org;

pub const GROUP_ID: &str = "task-svc";
pub const AUTH_TOPIC: &str = "auth.events";
pub const MESSAGING_TOPIC: &str = "messaging.events.v1";
/// Defensive bound on consumed string fields before they hit `user_projection`.
const MAX_STR: usize = 255;
/// Caps the fan-out in a channel join so an unusually large channel cannot force one transaction to decrypt
/// and process an unbounded number of tasks.
pub const CHANNEL_JOIN_TASK_LIMIT: i64 = 100;
const MAX_BATCH_SIZE: usize = 200;
const BATCH_LINGER: Duration = Duration::from_millis(250);
const RETRY_BACKOFF: Duration = Duration::from_secs(1);
const RETRY_BACKOFF_MAX: Duration = Duration::from_secs(30);
const RECONNECT_BASE: Duration = Duration::from_secs(1);
const RECONNECT_MAX: Duration = Duration::from_secs(30);
/// Matches messaging-svc's `handleWithRetry`.
pub const MAX_HANDLER_ATTEMPTS: u32 = 8;

#[derive(Debug, thiserror::Error)]
pub enum HandlerError {
    #[error("database: {0}")]
    Database(String),
    /// A value PostgreSQL (or the legacy parser) would have rejected; retried like any failure.
    #[error("invalid event: {0}")]
    Invalid(String),
    #[error("crypto: {0}")]
    Crypto(String),
}

fn db_error(error: impl std::fmt::Display) -> HandlerError {
    HandlerError::Database(error.to_string())
}

#[derive(Clone)]
pub struct ConsumerDeps {
    pub db: Db,
    pub cryptor: Arc<TaskCryptor>,
}

/// Python truthiness of a JSON value (`if not (event_id and org_id ...)`).
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|n| n != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
    }
}

/// `str(value)`: a string as is, anything else as its JSON form.
fn text_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn uuid_of(event: &Value, key: &str) -> Result<Uuid, HandlerError> {
    let raw = event.get(key).map(text_of).unwrap_or_default();
    Uuid::parse_str(&raw).map_err(|_| HandlerError::Invalid(format!("{key} is not a UUID")))
}

/// Coerce an event string field to a bounded, control-character-free value: reject anything non-string,
/// strip C0/C1 controls (keeping ordinary whitespace and DEL's exclusion), and truncate to 255 characters.
pub fn clean_str(value: Option<&Value>) -> String {
    let Some(Value::String(text)) = value else {
        return String::new();
    };
    text.chars()
        .filter(|ch| {
            let code = *ch as u32;
            matches!(ch, '\t' | '\n' | '\r') || (0x20..=0x7E).contains(&code) || code >= 0xA0
        })
        .take(MAX_STR)
        .collect()
}

/// The timestamp text PostgreSQL will cast: `str(value).replace("Z", "+00:00")`.
fn timestamp_text(value: &Value) -> String {
    text_of(value).replace('Z', "+00:00")
}

// ---------------------------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------------------------

/// Claim an event id in `consumed_events` inside the handler's transaction. `false` means another delivery
/// already claimed it (a duplicate), so the handler must do nothing.
async fn claim(tx: &mut Tx, event_id: Uuid) -> Result<bool, HandlerError> {
    let claimed =
        sqlx::query("INSERT INTO consumed_events (event_id) VALUES ($1) ON CONFLICT DO NOTHING")
            .bind(event_id)
            .execute(tx.conn())
            .await
            .map_err(db_error)?;
    if claimed.rows_affected() == 0 {
        tracing::info!(event_id = %event_id, "event_duplicate_skipped");
        return Ok(false);
    }
    Ok(true)
}

pub async fn handle(deps: &ConsumerDeps, event: &Value) -> Result<(), HandlerError> {
    // Malformed or non-whitelisted events fall through to a safe skip; the caller still commits them so
    // they cannot loop forever.
    if !event.is_object() {
        return Ok(());
    }
    match event.get("type").and_then(Value::as_str) {
        Some("user.created") => handle_user_created(deps, event).await,
        Some(kind @ ("user.deactivated" | "user.reactivated" | "user.removed")) => {
            handle_membership_changed(deps, event, kind == "user.reactivated").await
        }
        Some("channel.member.joined") => handle_channel_member_joined(deps, event).await,
        // The whole workspace is gone. Crypto-shred already made the encrypted columns unreadable; this removes
        // the rows. Not dedup-claimed on purpose: the purge is idempotent, a redelivery just re-runs it.
        Some("org.deleted") => {
            if truthy(event.get("orgId")) {
                let org = uuid_of(event, "orgId")?;
                purge_org(&deps.db, &deps.cryptor, org)
                    .await
                    .map_err(|error| HandlerError::Database(error.to_string()))?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

async fn handle_user_created(deps: &ConsumerDeps, event: &Value) -> Result<(), HandlerError> {
    let username = clean_str(event.get("username"));
    let display_name = clean_str(event.get("displayName"));
    if !["eventId", "orgId", "userId", "occurredAt"]
        .iter()
        .all(|key| truthy(event.get(key)))
    {
        return Ok(());
    }
    let (event_id, org, user) = (
        uuid_of(event, "eventId")?,
        uuid_of(event, "orgId")?,
        uuid_of(event, "userId")?,
    );
    let occurred_at = event
        .get("occurredAt")
        .map(timestamp_text)
        .unwrap_or_default();

    // Cross-org background worker: the projection upsert writes an arbitrary org's row (the org comes from
    // the event, not a request principal), so RLS is bypassed for this trusted transaction.
    let mut tx = deps
        .db
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .map_err(db_error)?;
    if !claim(&mut tx, event_id).await? {
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO user_projection (user_id, org_id, username, display_name, active, source_occurred_at) \
         VALUES ($1, $2, $3, $4, true, CAST($5 AS timestamptz)) \
         ON CONFLICT (user_id) DO UPDATE SET \
           org_id = CASE WHEN user_projection.source_occurred_at < EXCLUDED.source_occurred_at \
                         THEN EXCLUDED.org_id ELSE user_projection.org_id END, \
           username = CASE WHEN user_projection.source_occurred_at < EXCLUDED.source_occurred_at \
                             OR user_projection.username = '' THEN EXCLUDED.username \
                           ELSE user_projection.username END, \
           display_name = CASE WHEN user_projection.source_occurred_at < EXCLUDED.source_occurred_at \
                                 OR user_projection.display_name = '' THEN EXCLUDED.display_name \
                               ELSE user_projection.display_name END, \
           active = CASE WHEN user_projection.source_occurred_at < EXCLUDED.source_occurred_at \
                         THEN true ELSE user_projection.active END, \
           source_occurred_at = GREATEST(user_projection.source_occurred_at, EXCLUDED.source_occurred_at)",
    )
    .bind(user)
    .bind(org)
    .bind(&username)
    .bind(&display_name)
    .bind(&occurred_at)
    .execute(tx.conn())
    .await
    .map_err(db_error)?;
    tx.commit().await.map_err(db_error)?;
    tracing::info!(user_id = %user, "user_projection_upserted");
    Ok(())
}

/// Suspended / removed / reactivated in auth-svc: flip the mirror, only when the event is newer than what
/// the projection already reflects.
async fn handle_membership_changed(
    deps: &ConsumerDeps,
    event: &Value,
    active: bool,
) -> Result<(), HandlerError> {
    if !["eventId", "orgId", "userId", "occurredAt"]
        .iter()
        .all(|key| truthy(event.get(key)))
    {
        return Ok(());
    }
    let (event_id, org, user) = (
        uuid_of(event, "eventId")?,
        uuid_of(event, "orgId")?,
        uuid_of(event, "userId")?,
    );
    let occurred_at = event
        .get("occurredAt")
        .map(timestamp_text)
        .unwrap_or_default();
    let mut tx = deps
        .db
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .map_err(db_error)?;
    if !claim(&mut tx, event_id).await? {
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO user_projection (user_id, org_id, username, display_name, active, source_occurred_at) \
         VALUES ($1, $2, '', '', $3, CAST($4 AS timestamptz)) \
         ON CONFLICT (user_id) DO UPDATE SET \
           active = EXCLUDED.active, source_occurred_at = EXCLUDED.source_occurred_at \
         WHERE user_projection.source_occurred_at < EXCLUDED.source_occurred_at",
    )
    .bind(user)
    .bind(org)
    .bind(active)
    .bind(&occurred_at)
    .execute(tx.conn())
    .await
    .map_err(db_error)?;
    tx.commit().await.map_err(db_error)?;
    tracing::info!(user_id = %user, active, "user_projection_membership_changed");
    Ok(())
}

/// Retroactive task assignment for a channel's new member.
async fn handle_channel_member_joined(
    deps: &ConsumerDeps,
    event: &Value,
) -> Result<(), HandlerError> {
    if !["eventId", "orgId", "channelId", "userId"]
        .iter()
        .all(|key| truthy(event.get(key)))
    {
        return Ok(());
    }
    let (event_id, org, channel, user) = (
        uuid_of(event, "eventId")?,
        uuid_of(event, "orgId")?,
        uuid_of(event, "channelId")?,
        uuid_of(event, "userId")?,
    );
    let channel_text = text_of(&event["channelId"]);
    let channel_name = event.get("channelName").and_then(Value::as_str);
    let org_text = org.to_string();

    let mut tx = deps
        .db
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .map_err(db_error)?;
    if !claim(&mut tx, event_id).await? {
        return Ok(());
    }
    // Every ACTIVE task this channel owns (one of possibly several: task_channels, plus the legacy single
    // `tasks.channel_id` written before migration 012). "Active" = at least one SENT or ACKNOWLEDGED assignee
    // and a deadline that has not passed: a late joiner must not be handed a task already missed. The sender's
    // username comes from the same LEFT JOIN the reads use (user_id is the primary key: at most one row).
    let rows = sqlx::query(
        "SELECT t.id, t.sender_id, t.title_enc, t.description_enc, COALESCE(up.username, '') AS sender_username \
           FROM tasks t \
           LEFT JOIN user_projection up ON up.user_id = t.sender_id AND up.org_id = t.org_id \
          WHERE t.org_id = $1 \
            AND t.id IN (SELECT task_id FROM task_channels WHERE org_id = $1 AND channel_id = $2 \
                         UNION \
                         SELECT id FROM tasks WHERE org_id = $1 AND channel_id = $2) \
            AND EXISTS (SELECT 1 FROM task_assignees a \
                         WHERE a.task_id = t.id AND a.status IN ('SENT', 'ACKNOWLEDGED')) \
            AND (t.deadline_at IS NULL OR t.deadline_at > now()) \
          LIMIT $3",
    )
    .bind(org)
    .bind(channel)
    .bind(CHANNEL_JOIN_TASK_LIMIT)
    .fetch_all(tx.conn())
    .await
    .map_err(db_error)?;
    if rows.is_empty() {
        tx.commit().await.map_err(db_error)?;
        return Ok(());
    }
    if i64::try_from(rows.len()).unwrap_or(i64::MAX) == CHANNEL_JOIN_TASK_LIMIT {
        tracing::warn!(org_id = %org, channel_id = %channel, limit = CHANNEL_JOIN_TASK_LIMIT, "channel_member_joined_task_fanout_capped");
    }

    // Already an assignee in ANY status (a racing earlier delivery, or pre-added by the channel admin): one
    // batched query instead of one SELECT per task.
    let task_ids: Vec<Uuid> = rows
        .iter()
        .map(|row| row.try_get::<Uuid, _>("id").map_err(db_error))
        .collect::<Result<_, _>>()?;
    let already: HashSet<Uuid> = sqlx::query_scalar::<_, Uuid>(
        "SELECT task_id FROM task_assignees WHERE task_id = ANY($1) AND assignee_id = $2",
    )
    .bind(&task_ids[..])
    .bind(user)
    .fetch_all(tx.conn())
    .await
    .map_err(db_error)?
    .into_iter()
    .collect();

    let mut joined = 0;
    for row in &rows {
        let task: Uuid = row.try_get("id").map_err(db_error)?;
        if already.contains(&task) {
            continue;
        }
        let sender: Uuid = row.try_get("sender_id").map_err(db_error)?;
        let sender_username: String = row.try_get("sender_username").map_err(db_error)?;
        // Titles are stored encrypted but the Kafka event still carries plaintext (the relay and the
        // messaging projection need it).
        let title_enc: Option<Vec<u8>> = row.try_get("title_enc").map_err(db_error)?;
        let description_enc: Option<Vec<u8>> = row.try_get("description_enc").map_err(db_error)?;
        let title = deps
            .cryptor
            .decrypt(&mut tx, &org_text, title_enc.as_deref())
            .await
            .map_err(|error| HandlerError::Crypto(error.to_string()))?
            .unwrap_or_default();
        let description = deps
            .cryptor
            .decrypt(&mut tx, &org_text, description_enc.as_deref())
            .await
            .map_err(|error| HandlerError::Crypto(error.to_string()))?
            .unwrap_or_default();
        sqlx::query(
            "INSERT INTO task_assignees (task_id, org_id, assignee_id, status, status_version) \
             VALUES ($1, $2, $3, 'SENT', 0)",
        )
        .bind(task)
        .bind(org)
        .bind(user)
        .execute(tx.conn())
        .await
        .map_err(db_error)?;
        let occurred_at = database_timestamp(&mut tx).await.map_err(|error| {
            HandlerError::Database(format!("timestamp: status {}", error.status()))
        })?;
        let payload = task_assigned(TaskAssigned {
            event_id: Uuid::now_v7(),
            org_id: org,
            occurred_at,
            task_id: task,
            assignee_id: user,
            sender_id: sender,
            status_version: 0,
            sender_username: &sender_username,
            title: &title,
            description: &description,
            members: &[],
            channel: Some((channel_text.as_str(), channel_name)),
        });
        enqueue_task_event(&mut tx, task, payload)
            .await
            .map_err(|error| {
                HandlerError::Database(format!("enqueue: status {}", error.status()))
            })?;
        joined += 1;
    }
    tx.commit().await.map_err(db_error)?;
    if joined > 0 {
        tracing::info!(user_id = %user, channel_id = %channel, tasks = joined, "channel_member_retroactively_assigned");
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Loop
// ---------------------------------------------------------------------------------------------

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
        let mut stuck = StuckTracker::new("task-svc", GROUP_ID);
        let mut attempt = 0u32;
        // Consecutive failed consume loops, so a broker that connects lazily and then errors cannot hot-loop.
        let mut loop_failures = 0u32;
        // (topic, partition, offset) -> consecutive failure count; only ever holds messages that are
        // CURRENTLY failing, cleared on success and on giving up.
        let mut attempts: HashMap<(String, i32, i64), u32> = HashMap::new();
        while !*shutdown.borrow() {
            let consumer = match Consumer::new(
                &brokers,
                GROUP_ID,
                &[AUTH_TOPIC, MESSAGING_TOPIC],
                security.clone(),
            ) {
                Ok(consumer) => consumer,
                Err(error) => {
                    attempt = attempt.saturating_add(1);
                    let delay = reconnect_delay(attempt - 1);
                    tracing::warn!(attempt, next_delay_s = delay.as_secs(), error = %error, "kafka_connect_retry");
                    if wait_for(&mut shutdown, delay).await {
                        break;
                    }
                    continue;
                }
            };
            attempt = 0;
            tracing::info!(topics = ?[AUTH_TOPIC, MESSAGING_TOPIC], "consumer_connected");
            let started = std::time::Instant::now();
            if let Err(error) =
                consume_loop(&deps, &consumer, &mut attempts, &mut stuck, &mut shutdown).await
            {
                // A loop that ran for a minute counts as healthy; otherwise back off like a failed connect
                // (legacy: a broker outage failed `consumer.start()` into the doubling backoff).
                loop_failures = if started.elapsed() >= Duration::from_secs(60) {
                    1
                } else {
                    loop_failures.saturating_add(1)
                };
                let delay = reconnect_delay(loop_failures - 1);
                tracing::warn!(error = %error, next_delay_s = delay.as_secs(), "consume_loop_error_reconnecting");
                if wait_for(&mut shutdown, delay).await {
                    break;
                }
            }
        }
        stuck.on_shutdown();
        tracing::info!("consumer_stopped");
    })
}

async fn consume_loop(
    deps: &ConsumerDeps,
    consumer: &Consumer,
    attempts: &mut HashMap<(String, i32, i64), u32>,
    stuck: &mut StuckTracker,
    shutdown: &mut watch::Receiver<bool>,
) -> Result<(), String> {
    while !*shutdown.borrow() {
        let batch = tokio::select! {
            _ = shutdown.changed() => return Ok(()),
            result = consumer.recv_batch(MAX_BATCH_SIZE, BATCH_LINGER) => result.map_err(|e| e.to_string())?,
        };
        if batch.is_empty() {
            continue;
        }
        stuck.on_batch_fetched(&batch);
        let partitions = by_partition(&batch);
        match process_batch(deps, &partitions, attempts, shutdown).await {
            Outcome::Commit => {
                // One offset commit for the whole fetch, after every handler in it has finished.
                for ((topic, partition), messages) in &partitions {
                    if let Some(last) = messages.last() {
                        consumer
                            .commit_offset(topic, *partition, last.offset)
                            .map_err(|e| e.to_string())?;
                    }
                }
                stuck.on_commit(partitions.iter().map(|((topic, _), _)| topic.as_str()));
            }
            Outcome::Stop => return Ok(()),
            Outcome::Retry => {
                // Seek every partition back to the batch's first message so it is genuinely retried.
                for ((topic, partition), messages) in &partitions {
                    if let Some(first) = messages.first() {
                        let _ = consumer.seek(topic, *partition, first.offset);
                    }
                }
                let delay = retry_delay(attempts.values().copied().max().unwrap_or(1));
                if wait_for(shutdown, delay).await {
                    return Ok(());
                }
            }
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Every message was handled (or given up on): the offsets may advance.
    Commit,
    /// A handler failed and has attempts left: rewind and retry the batch.
    Retry,
    /// Shutdown arrived mid-batch: do not commit.
    Stop,
}

type Partitions<'a> = Vec<((String, i32), Vec<&'a ReceivedMessage>)>;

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

fn decode(message: &ReceivedMessage) -> Option<Value> {
    let payload = message.payload.as_deref()?;
    match serde_json::from_slice::<Value>(payload) {
        Ok(value) => Some(value),
        Err(_) => {
            tracing::warn!("malformed_kafka_event_skipped");
            None
        }
    }
}

/// Run every message in one fetch through its handler, in order. Stops at the FIRST handler failure rather
/// than logging and moving on. A message is retried in place up to `MAX_HANDLER_ATTEMPTS` times across
/// however many times its batch is redelivered; past that it is logged and given up on.
async fn process_batch(
    deps: &ConsumerDeps,
    partitions: &Partitions<'_>,
    attempts: &mut HashMap<(String, i32, i64), u32>,
    shutdown: &watch::Receiver<bool>,
) -> Outcome {
    for (_, messages) in partitions {
        for message in messages {
            if *shutdown.borrow() {
                return Outcome::Stop;
            }
            let key = (message.topic.clone(), message.partition, message.offset);
            let Some(event) = decode(message) else {
                attempts.remove(&key);
                continue;
            };
            match handle(deps, &event).await {
                Ok(()) => {
                    attempts.remove(&key);
                }
                Err(error) => {
                    let count = attempts.get(&key).copied().unwrap_or(0) + 1;
                    let event_type = event
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if count < MAX_HANDLER_ATTEMPTS {
                        attempts.insert(key, count);
                        tracing::warn!(
                            attempt = count, event_type, org_id = ?event.get("orgId"),
                            event_id = ?event.get("eventId"), error = %error, "event_handle_retry"
                        );
                        return Outcome::Retry;
                    }
                    // Given up: the handler's own transaction rolled back, so nothing half-written
                    // survives. Skipped rather than retried again; the event is dedup-claimed, so it cannot
                    // be double-applied if it is later fixed upstream and redelivered.
                    attempts.remove(&key);
                    tracing::error!(
                        attempts = count, event_type, org_id = ?event.get("orgId"),
                        event_id = ?event.get("eventId"), error = %error, "event_handle_dead_lettered"
                    );
                }
            }
        }
    }
    Outcome::Commit
}

/// `min(1 s * 2^(attempts - 1), 30 s)`.
pub fn retry_delay(attempts: u32) -> Duration {
    RETRY_BACKOFF
        .saturating_mul(
            1u32.checked_shl(attempts.saturating_sub(1).min(30))
                .unwrap_or(u32::MAX),
        )
        .min(RETRY_BACKOFF_MAX)
}

fn reconnect_delay(exponent: u32) -> Duration {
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

/// Handle one fetch of already-received messages. Exposed so the semantics can be exercised without a
/// broker. `attempts` is the retry ledger the loop keeps between redeliveries.
pub async fn process_messages(
    deps: &ConsumerDeps,
    batch: &[ReceivedMessage],
    attempts: &mut HashMap<(String, i32, i64), u32>,
) -> Outcome {
    let (_tx, rx) = watch::channel(false);
    let partitions = by_partition(batch);
    process_batch(deps, &partitions, attempts, &rx).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn strings_are_bounded_and_stripped_of_control_characters() {
        assert_eq!(
            clean_str(Some(&json!("Ada\u{0}Lovelace\u{7f}\u{85}"))),
            "AdaLovelace"
        );
        assert_eq!(
            clean_str(Some(&json!("tab\there\nnewline\r"))),
            "tab\there\nnewline\r"
        );
        assert_eq!(
            clean_str(Some(&json!("café ☕"))),
            "café ☕",
            "printable Unicode is kept"
        );
        assert_eq!(
            clean_str(Some(&json!("x".repeat(400)))).chars().count(),
            255
        );
        assert_eq!(clean_str(Some(&json!(5))), "");
        assert_eq!(clean_str(None), "");
    }

    #[test]
    fn python_truthiness_decides_whether_an_event_is_usable() {
        for falsy in [
            None,
            Some(json!(null)),
            Some(json!("")),
            Some(json!(0)),
            Some(json!(false)),
        ] {
            assert!(!truthy(falsy.as_ref()), "{falsy:?}");
        }
        for ok in [json!("x"), json!(1), json!(true), json!([1])] {
            assert!(truthy(Some(&ok)), "{ok}");
        }
    }

    #[test]
    fn timestamps_are_handed_to_postgres_with_z_as_an_offset() {
        assert_eq!(
            timestamp_text(&json!("2026-11-20T12:00:00Z")),
            "2026-11-20T12:00:00+00:00"
        );
        assert_eq!(
            timestamp_text(&json!("2026-11-20T12:00:00+05:30")),
            "2026-11-20T12:00:00+05:30"
        );
    }

    #[test]
    fn a_non_uuid_id_is_a_handler_failure_not_a_skip() {
        let event = json!({"eventId": "nope"});
        assert!(
            matches!(uuid_of(&event, "eventId"), Err(HandlerError::Invalid(_))),
            "retried then given up, as the legacy DataError"
        );
        assert!(matches!(
            uuid_of(&event, "missing"),
            Err(HandlerError::Invalid(_))
        ));
        let ok = json!({"eventId": "11111111-1111-4111-8111-111111111111"});
        assert!(uuid_of(&ok, "eventId").is_ok());
    }

    #[test]
    fn retry_backoff_doubles_with_the_highest_attempt_count_up_to_a_cap() {
        let seconds: Vec<u64> = (1..=8).map(|n| retry_delay(n).as_secs()).collect();
        assert_eq!(seconds, [1, 2, 4, 8, 16, 30, 30, 30]);
        assert_eq!(retry_delay(0).as_secs(), 1);
    }

    #[test]
    fn the_topics_group_and_attempt_cap_are_the_legacy_contract() {
        assert_eq!(
            (GROUP_ID, AUTH_TOPIC, MESSAGING_TOPIC),
            ("task-svc", "auth.events", "messaging.events.v1")
        );
        assert_eq!((MAX_HANDLER_ATTEMPTS, CHANNEL_JOIN_TASK_LIMIT), (8, 100));
    }
}
