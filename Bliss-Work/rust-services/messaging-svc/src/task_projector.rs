//! The task projector, a port of `internal/kafka/task_projection.go`: consumer group `messaging-svc-inbox-tasks` on
//! `task.events.v1`, projecting task events into `inbox_items` (TASK rows) and, for `task.assigned`, into an in-app
//! assignment mail. Separate group and separate dedup table (`consumed_events_inbox_tasks`) from the `auth.events`
//! consumer so overlapping event ids cannot collide.
//!
//! | event | effect |
//! |---|---|
//! | `task.assigned` | assignee's TASK row (`SENT`, unread 1; a newer assignment on a `COMPLETED` row reopens it) + assignment mail |
//! | `task.withdrawn`, `task.deleted` | row `deleted_for_owner`, badge `DELETED` |
//! | `task.acknowledged` / `completed` / `left` / `missed` | badge `ACKNOWLEDGED` / `COMPLETED` / `LEFT` / `MISSED` |
//! | `task.ignored` | row hidden, badge `IGNORED` |
//!
//! Failure handling reproduced from Go (`process`): an INFRASTRUCTURE failure (database/network/key service down) is
//! retried without limit and never parked (parking needs the database that is down); an EVENT failure is retried up to
//! 8 times and then PARKED in `consumer_dead_letters` (`retries_exhausted`) and committed past; unparseable JSON
//! (`malformed`) and Postgres data/constraint errors (`permanent_db`) are parked at once. A park that itself fails is
//! retried rather than losing the event. Every retry waits 1 s doubling to 30 s.
//!
//! NOT ported: the `messaging_consumer_lag{consumer="task_projector"}` gauge (kafka-go reader stats; needs a watermark
//! query in `bliss-kafka`) and `cmd/redrive-dead-letters`.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::time::{Duration, Instant};

use bliss_db::DbError;
use bliss_kafka::consumer::{Consumer, ReceivedMessage};
use bliss_kafka::security::SecurityConfig;
use bliss_kafka::stuck::StuckTracker;
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::apierror::StoreError;
use crate::consumer::is_permanent_db_error;
use crate::events::TOPIC_TASK;
use crate::metrics::{
    CONSUMER_EVENT_AGE_SECONDS, CONSUMER_HEAD_EVENT_AGE, CONSUMER_PROCESS_SECONDS,
    CONSUMER_QUARANTINED_TOTAL, CONSUMER_RETRIES_TOTAL, consumer_skipped,
};
use crate::outbox::now_iso;
use crate::slog;
use crate::store::Store;
use crate::store::inbox::{DeadLetter, rfc3339_or_none};
use crate::store::mail::TaskAssignmentMail;

pub const GROUP_ID: &str = "messaging-svc-inbox-tasks";
pub const CONSUMER_NAME: &str = "task_projector";
pub const MAX_EVENT_ATTEMPTS: u32 = 8;
const RETRY_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(30);

pub const TASK_ASSIGNED: &str = "task.assigned";
pub const TASK_WITHDRAWN: &str = "task.withdrawn";
pub const TASK_ACKNOWLEDGED: &str = "task.acknowledged";
pub const TASK_COMPLETED: &str = "task.completed";
pub const TASK_IGNORED: &str = "task.ignored";
pub const TASK_LEFT: &str = "task.left";
pub const TASK_MISSED: &str = "task.missed";
pub const TASK_DELETED: &str = "task.deleted";

/// The fields of `taskEvent` the projector reads (all JSON strings; a missing one is `""`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskEvent {
    pub kind: String,
    pub event_id: String,
    pub org_id: String,
    pub occurred_at: String,
    pub task_id: String,
    pub assignee_id: String,
    pub sender_id: String,
    pub sender_username: String,
    pub title: String,
    pub description: String,
    pub channel_name: String,
}

fn field(object: &serde_json::Map<String, Value>, key: &str) -> Result<String, ()> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => Err(()),
    }
}

/// Decode a payload (`json.Unmarshal` into `taskEvent`). `Err(())` is the `malformed` park.
#[allow(
    clippy::result_unit_err,
    reason = "the unit error is a deliberate reject signal; callers only branch on it"
)]
pub fn decode_task_event(value: &[u8]) -> Result<TaskEvent, ()> {
    let parsed: Value = serde_json::from_slice(value).map_err(|_| ())?;
    let object = parsed.as_object().ok_or(())?;
    // `statusVersion` is an int in Go; a non-number there is a decode error too.
    match object.get("statusVersion") {
        None | Some(Value::Null) | Some(Value::Number(_)) => {}
        Some(_) => return Err(()),
    }
    Ok(TaskEvent {
        kind: field(object, "type")?,
        event_id: field(object, "eventId")?,
        org_id: field(object, "orgId")?,
        occurred_at: field(object, "occurredAt")?,
        task_id: field(object, "taskId")?,
        assignee_id: field(object, "assigneeId")?,
        sender_id: field(object, "senderId")?,
        sender_username: field(object, "senderUsername")?,
        title: field(object, "title")?,
        description: field(object, "description")?,
        channel_name: field(object, "channelName")?,
    })
}

/// `isInfrastructureError`: says nothing about the event (database/network/key service unavailable, timeouts,
/// transaction conflicts, resource errors, a missing table that a deploy fixes).
pub fn is_infrastructure_error(error: &StoreError) -> bool {
    match error {
        StoreError::Db(DbError::Unavailable | DbError::PoolExhausted | DbError::Retryable) => true,
        StoreError::Db(DbError::Other(Some(code))) => {
            matches!(code.as_str(), "55P03" | "42P01")
                || ["08", "40", "53", "57", "58"]
                    .iter()
                    .any(|class| code.starts_with(class))
        }
        StoreError::Crypto(error) => error.is_unavailable(),
        _ => false,
    }
}

/// The outcome of one attempt to apply an event.
#[derive(Debug)]
pub enum Apply {
    Done,
    /// Cannot ever be applied: park at once with this reason.
    Skipped {
        reason: &'static str,
        error: String,
    },
    Failed(StoreError),
}

/// `apply`: one attempt, including the dedup claim.
pub async fn apply(store: &Store, event: &TaskEvent) -> Apply {
    match event.kind.as_str() {
        TASK_ASSIGNED | TASK_WITHDRAWN | TASK_ACKNOWLEDGED | TASK_COMPLETED | TASK_IGNORED
        | TASK_LEFT | TASK_MISSED | TASK_DELETED => {}
        _ => return Apply::Done,
    }
    // A bad id is what Postgres would reject with 22P02 (permanent): park it as such.
    let ids = (
        Uuid::parse_str(&event.event_id),
        Uuid::parse_str(&event.org_id),
        Uuid::parse_str(&event.assignee_id),
        Uuid::parse_str(&event.task_id),
    );
    let (Ok(event_id), Ok(org), Ok(assignee), Ok(task)) = ids else {
        consumer_skipped(CONSUMER_NAME, "permanent_db");
        return Apply::Skipped {
            reason: "permanent_db",
            error: "invalid uuid in task event".to_owned(),
        };
    };
    let fail = |message: &str, error: StoreError| -> Apply {
        slog::error(
            message,
            &[
                ("eventId", json!(event.event_id)),
                ("taskId", json!(event.task_id)),
                ("type", json!(event.kind)),
                ("err", json!(error.to_string())),
            ],
        );
        if is_permanent_db_error(&error) {
            consumer_skipped(CONSUMER_NAME, "permanent_db");
            Apply::Skipped {
                reason: "permanent_db",
                error: error.to_string(),
            }
        } else {
            Apply::Failed(error)
        }
    };
    match store.is_consumed_inbox_tasks(event_id).await {
        Err(error) => return fail("task projector dedup check failed", error),
        Ok(true) => return Apply::Done,
        Ok(false) => {}
    }
    // Go: an unparseable `occurredAt` falls back to now (None -> `COALESCE(..., now())`).
    let occurred = rfc3339_or_none(&event.occurred_at);
    let occurred = occurred.as_deref();
    let written = match event.kind.as_str() {
        TASK_ASSIGNED => {
            let sender = Uuid::parse_str(&event.sender_id);
            match sender {
                Err(_) => {
                    consumer_skipped(CONSUMER_NAME, "permanent_db");
                    return Apply::Skipped {
                        reason: "permanent_db",
                        error: "invalid senderId".to_owned(),
                    };
                }
                Ok(sender) => {
                    let inbox = store
                        .insert_task_inbox_item(
                            org,
                            assignee,
                            task,
                            sender,
                            &event.title,
                            &event.description,
                            occurred,
                        )
                        .await;
                    match inbox {
                        Err(error) => Err(error),
                        Ok(()) => {
                            store
                                .deliver_task_assignment_mail(&TaskAssignmentMail {
                                    org,
                                    event_id: &event.event_id,
                                    assignee,
                                    sender,
                                    sender_username: &event.sender_username,
                                    title: &event.title,
                                    description: &event.description,
                                    channel_name: &event.channel_name,
                                    occurred_at: occurred,
                                })
                                .await
                        }
                    }
                }
            }
        }
        TASK_WITHDRAWN | TASK_DELETED => {
            store.delete_task_inbox_item(assignee, task, occurred).await
        }
        TASK_ACKNOWLEDGED => {
            store
                .update_task_status_badge(assignee, task, "ACKNOWLEDGED", occurred)
                .await
        }
        TASK_COMPLETED => {
            store
                .update_task_status_badge(assignee, task, "COMPLETED", occurred)
                .await
        }
        TASK_LEFT => {
            store
                .update_task_status_badge(assignee, task, "LEFT", occurred)
                .await
        }
        TASK_MISSED => {
            store
                .update_task_status_badge(assignee, task, "MISSED", occurred)
                .await
        }
        _ => store.hide_task_inbox_item(assignee, task, occurred).await,
    };
    if let Err(error) = written {
        return fail("task projector write failed", error);
    }
    if let Err(error) = store.mark_consumed_inbox_tasks(event_id).await {
        return fail("task projector dedup failed", error);
    }
    Apply::Done
}

/// `TaskProjectionConsumer.Reapply`: run the projection for one stored payload without the retry/commit machinery
/// (the `redrive-dead-letters` CLI). Idempotent (the dedup claim makes a second apply a no-op).
pub async fn reapply(store: &Store, payload: &[u8]) -> Result<(), String> {
    let event = decode_task_event(payload).map_err(|()| "malformed task event".to_owned())?;
    match apply(store, &event).await {
        Apply::Done => Ok(()),
        Apply::Skipped { error, .. } => Err(error),
        Apply::Failed(error) => Err(error.to_string()),
    }
}

pub struct TaskProjectorConfig {
    pub brokers: Vec<String>,
    pub security: SecurityConfig,
}

pub fn spawn(
    store: Store,
    config: TaskProjectorConfig,
    shutdown: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(run(store, config, shutdown))
}

async fn wait_for(shutdown: &mut watch::Receiver<bool>, duration: Duration) -> bool {
    tokio::select! {
        () = tokio::time::sleep(duration) => *shutdown.borrow(),
        _ = shutdown.changed() => *shutdown.borrow(),
    }
}

/// One `StuckTracker` for the consumer's life (outside the reconnect loop); `on_shutdown` only on a deliberate stop.
async fn run(store: Store, config: TaskProjectorConfig, mut shutdown: watch::Receiver<bool>) {
    let mut tracker = StuckTracker::new("messaging-svc", GROUP_ID);
    'reconnect: while !*shutdown.borrow() {
        let consumer = match Consumer::new(
            &config.brokers,
            GROUP_ID,
            &[TOPIC_TASK],
            config.security.clone(),
        ) {
            Ok(consumer) => consumer,
            Err(error) => {
                slog::error(
                    "task projector cannot start",
                    &[("err", json!(error.to_string()))],
                );
                if wait_for(&mut shutdown, Duration::from_secs(1)).await {
                    break;
                }
                continue;
            }
        };
        loop {
            let received = tokio::select! {
                _ = shutdown.changed() => { if *shutdown.borrow() { break 'reconnect; } continue; }
                received = consumer.recv() => received,
            };
            let message = match received {
                Ok(message) => message,
                Err(error) => {
                    slog::error(
                        "task projector read failed",
                        &[("err", json!(error.to_string()))],
                    );
                    if wait_for(&mut shutdown, Duration::from_secs(1)).await {
                        break 'reconnect;
                    }
                    continue 'reconnect;
                }
            };
            tracker.on_batch_fetched(std::slice::from_ref(&message));
            if !process(&store, &message, &mut shutdown).await {
                break 'reconnect; // shutting down mid-retry: uncommitted, so a restart redelivers it
            }
            match consumer.commit_offset(&message.topic, message.partition, message.offset) {
                Ok(()) => tracker.on_commit([message.topic.as_str()]),
                Err(error) => slog::error(
                    "task projector commit failed",
                    &[("err", json!(error.to_string()))],
                ),
            }
        }
    }
    tracker.on_shutdown();
    slog::info("task projector stopped", &[]);
}

fn event_age_seconds(message: &ReceivedMessage) -> Option<f64> {
    message.timestamp.map(|ms| {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |elapsed| elapsed.as_secs_f64());
        (now - ms as f64 / 1000.0).max(0.0)
    })
}

/// `process` + `handleWithRetry`: false only when shut down mid-retry.
async fn process(
    store: &Store,
    message: &ReceivedMessage,
    shutdown: &mut watch::Receiver<bool>,
) -> bool {
    let started = Instant::now();
    let head = metrics::gauge!(CONSUMER_HEAD_EVENT_AGE, "consumer" => CONSUMER_NAME);
    let payload = message.payload.as_deref().unwrap_or(&[]);
    let mut backoff = RETRY_BACKOFF;
    let (mut attempts, mut event_failures) = (0u32, 0u32);
    let mut first_failed: Option<String> = None;
    loop {
        attempts += 1;
        if let Some(seconds) = event_age_seconds(message) {
            head.set(seconds);
        }
        let (event, outcome) = match decode_task_event(payload) {
            Err(()) => {
                consumer_skipped(CONSUMER_NAME, "malformed");
                slog::error("task projector bad json", &[]);
                (
                    TaskEvent::default(),
                    Apply::Skipped {
                        reason: "malformed",
                        error: "malformed payload".to_owned(),
                    },
                )
            }
            Ok(event) => {
                let outcome = apply(store, &event).await;
                (event, outcome)
            }
        };
        let (park_reason, error_text) = match outcome {
            Apply::Done => {
                head.set(0.0);
                metrics::histogram!(CONSUMER_PROCESS_SECONDS, "consumer" => CONSUMER_NAME)
                    .record(started.elapsed().as_secs_f64());
                if let Some(seconds) = event_age_seconds(message) {
                    metrics::histogram!(CONSUMER_EVENT_AGE_SECONDS, "consumer" => CONSUMER_NAME)
                        .record(seconds);
                }
                return true;
            }
            Apply::Skipped { reason, error } => (Some(reason), error),
            Apply::Failed(error) => {
                first_failed.get_or_insert_with(now_iso);
                let class = if is_infrastructure_error(&error) {
                    "infrastructure"
                } else {
                    "event"
                };
                metrics::counter!(CONSUMER_RETRIES_TOTAL, "consumer" => CONSUMER_NAME, "class" => class).increment(1);
                if class == "event" {
                    event_failures += 1;
                }
                let exhausted = class == "event" && event_failures >= MAX_EVENT_ATTEMPTS;
                (exhausted.then_some("retries_exhausted"), error.to_string())
            }
        };
        if let Some(reason) = park_reason {
            first_failed.get_or_insert_with(now_iso);
            let letter = DeadLetter {
                consumer: CONSUMER_NAME.to_owned(),
                topic: message.topic.clone(),
                partition: message.partition,
                offset: message.offset,
                org_id: Uuid::parse_str(&event.org_id).ok(),
                event_id: event.event_id.clone(),
                event_type: event.kind.clone(),
                reason: reason.to_owned(),
                error: error_text.clone(),
                attempts: attempts as i32,
                payload: payload.to_vec(),
                first_failed_at: first_failed.clone(),
            };
            match store.quarantine_consumer_event(&letter).await {
                Ok(()) => {
                    metrics::counter!(CONSUMER_QUARANTINED_TOTAL, "consumer" => CONSUMER_NAME, "reason" => reason).increment(1);
                    slog::error(
                        "task projector parked an event it could not apply; offset will be committed",
                        &[
                            ("topic", json!(message.topic)),
                            ("partition", json!(message.partition)),
                            ("offset", json!(message.offset)),
                            ("eventId", json!(event.event_id)),
                            ("type", json!(event.kind)),
                            ("taskId", json!(event.task_id)),
                            ("reason", json!(reason)),
                            ("attempts", json!(attempts)),
                            ("err", json!(error_text)),
                        ],
                    );
                    head.set(0.0);
                    return true;
                }
                Err(error) => {
                    slog::error(
                        "task projector could not park an unapplied event; will retry rather than lose it",
                        &[("reason", json!(reason)), ("err", json!(error.to_string()))],
                    );
                    metrics::counter!(CONSUMER_RETRIES_TOTAL, "consumer" => CONSUMER_NAME, "class" => "infrastructure").increment(1);
                }
            }
        }
        slog::warn(
            "task projector handler failed, retrying",
            &[
                ("topic", json!(message.topic)),
                ("partition", json!(message.partition)),
                ("offset", json!(message.offset)),
                ("attempt", json!(attempts)),
                ("retry_in", json!(format!("{backoff:?}"))),
            ],
        );
        if wait_for(shutdown, backoff).await {
            head.set(0.0);
            return false;
        }
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_the_fields_the_projector_reads() {
        let payload = br#"{"type":"task.assigned","eventId":"e","orgId":"o","occurredAt":"t","taskId":"k","assigneeId":"a","senderId":"s","statusVersion":3,"senderUsername":"n","title":"T","description":"D","channelName":"c"}"#;
        let event = decode_task_event(payload).unwrap();
        assert_eq!(
            (
                event.kind.as_str(),
                event.assignee_id.as_str(),
                event.channel_name.as_str()
            ),
            ("task.assigned", "a", "c")
        );
        assert!(decode_task_event(b"nope").is_err());
        assert!(decode_task_event(br#"{"title":5}"#).is_err());
        assert!(decode_task_event(br#"{"statusVersion":"x"}"#).is_err());
    }

    #[test]
    fn infrastructure_vs_event_errors() {
        assert!(is_infrastructure_error(&StoreError::Db(
            DbError::Unavailable
        )));
        assert!(is_infrastructure_error(&StoreError::Db(DbError::Retryable)));
        assert!(is_infrastructure_error(&StoreError::Db(DbError::Other(
            Some("57P01".into())
        ))));
        assert!(is_infrastructure_error(&StoreError::Db(DbError::Other(
            Some("42P01".into())
        ))));
        assert!(!is_infrastructure_error(&StoreError::Db(DbError::Other(
            Some("42703".into())
        ))));
        assert!(!is_infrastructure_error(&StoreError::Internal(
            "assignee has no projected email".into()
        )));
        assert!(!is_infrastructure_error(&StoreError::Db(
            DbError::UniqueViolation(None)
        )));
    }

    #[test]
    fn retry_budget_matches_go() {
        assert_eq!(MAX_EVENT_ATTEMPTS, 8);
        assert_eq!(GROUP_ID, "messaging-svc-inbox-tasks");
    }
}
