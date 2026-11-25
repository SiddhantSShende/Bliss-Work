//! The `auth.events` consumer, a port of `internal/kafka/consumer.go` (`AuthConsumer`, `handleWithRetry`) and the skip
//! helpers of `skip.go`. Group `messaging-svc`, topic `auth.events` (key = userId; `org.deleted` is keyed by orgId).
//!
//! * `user.created`: upsert `user_projection` (dedup in `consumed_events`; an empty email never blanks an existing one);
//! * `user.deactivated` / `user.reactivated` / `user.removed`: flip `user_projection.active` (the row is kept);
//! * `org.deleted`: purge every org table in batches, drop the process's cached DEKs, remove the org's blob directory.
//!   NOT deduplicated (the purge is idempotent) and a blob failure retries the whole event.
//! * every other type is committed and ignored.
//!
//! Delivery semantics reproduced: one event at a time; a handler that cannot succeed YET is retried WITHOUT LIMIT with
//! 1 s -> 30 s backoff and the offset is committed only after success (a retry in place, so no seek is needed); an event
//! that can never succeed (unparseable JSON, a Postgres data/constraint error) is skipped LOUDLY
//! (`messaging_consumer_events_skipped_total{consumer,reason}` + an ERROR log) and committed.
//!
//! The task-event projector (`messaging-svc-inbox-tasks` on `task.events.v1`) is NOT ported (it feeds `inbox_items` and
//! task-assignment mail): see the migration doc.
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
use crate::events::{
    TOPIC_AUTH, TYPE_ORG_DELETED, TYPE_USER_CREATED, TYPE_USER_DEACTIVATED, TYPE_USER_REACTIVATED,
    TYPE_USER_REMOVED,
};
use crate::metrics::{
    CONSUMER_EVENT_AGE_SECONDS, CONSUMER_HEAD_EVENT_AGE, CONSUMER_PROCESS_SECONDS,
    CONSUMER_RETRIES_TOTAL, consumer_skipped,
};
use crate::slog;
use crate::store::Store;
use crate::store::purge::remove_org_blobs;

pub const GROUP_ID: &str = "messaging-svc";
pub const CONSUMER_NAME: &str = "auth_consumer";
const HANDLE_RETRY_BACKOFF: Duration = Duration::from_secs(1);
const MAX_HANDLE_BACKOFF: Duration = Duration::from_secs(30);

/// What to do with a message after one handling attempt.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Applied (or deliberately ignored/skipped): commit the offset.
    Commit,
    /// Could not apply yet: retry (with backoff) without committing.
    Retry,
}

/// An `auth.events` message after decoding the fields the handlers read (Go `json.Unmarshal` into structs: a missing
/// field is `""`, a wrong-typed field makes the whole event malformed).
#[derive(Debug, PartialEq, Eq)]
pub enum AuthEvent {
    Ignored,
    UserCreated {
        event_id: String,
        org_id: String,
        user_id: String,
        username: String,
        display_name: String,
        email: String,
    },
    Membership {
        event_id: String,
        user_id: String,
        active: bool,
    },
    OrgDeleted {
        org_id: String,
    },
}

fn text_field(object: &serde_json::Map<String, Value>, key: &str) -> Result<String, ()> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => Err(()),
    }
}

/// Decode one payload. `Err(())` is the "malformed" skip.
#[allow(
    clippy::result_unit_err,
    reason = "the unit error is a deliberate reject signal; callers only branch on it"
)]
pub fn decode_auth_event(value: &[u8]) -> Result<AuthEvent, ()> {
    let parsed: Value = serde_json::from_slice(value).map_err(|_| ())?;
    let object = parsed.as_object().ok_or(())?;
    let kind = text_field(object, "type")?;
    let event_id = text_field(object, "eventId")?;
    match kind.as_str() {
        TYPE_ORG_DELETED => {
            let org_id = text_field(object, "orgId")?;
            if org_id.is_empty() {
                return Err(());
            }
            Ok(AuthEvent::OrgDeleted { org_id })
        }
        TYPE_USER_CREATED => Ok(AuthEvent::UserCreated {
            event_id,
            org_id: text_field(object, "orgId")?,
            user_id: text_field(object, "userId")?,
            username: text_field(object, "username")?,
            display_name: text_field(object, "displayName")?,
            email: text_field(object, "email")?,
        }),
        TYPE_USER_DEACTIVATED | TYPE_USER_REACTIVATED | TYPE_USER_REMOVED => {
            Ok(AuthEvent::Membership {
                event_id,
                user_id: text_field(object, "userId")?,
                active: kind == TYPE_USER_REACTIVATED,
            })
        }
        _ => Ok(AuthEvent::Ignored),
    }
}

/// `isPermanentDBError`: class 22 (data exception) and 23502 / 23503 / 23514. A unique violation (23505), connection
/// loss, timeouts, conflicts, missing tables and resource errors are all transient.
pub fn is_permanent_db_error(error: &StoreError) -> bool {
    match error {
        StoreError::Db(DbError::ForeignKeyViolation(_) | DbError::CheckViolation(_)) => true,
        StoreError::Db(DbError::Other(Some(code))) => code.starts_with("22") || code == "23502",
        _ => false,
    }
}

fn skip_if_permanent(message: &str, error: &StoreError, fields: &[(&str, Value)]) -> Outcome {
    let mut all = fields.to_vec();
    all.push(("err", json!(error.to_string())));
    if is_permanent_db_error(error) {
        slog::error(
            &format!("{message} (permanent database error; event skipped, will never succeed)"),
            &all,
        );
        consumer_skipped("auth", "permanent_db");
        Outcome::Commit
    } else {
        slog::error(message, &all);
        Outcome::Retry
    }
}

fn skip_malformed(message: &str, fields: &[(&str, Value)]) -> Outcome {
    slog::error(message, fields);
    consumer_skipped("auth", "malformed");
    Outcome::Commit
}

/// `AuthConsumer.handle`.
pub async fn handle(store: &Store, media_root: &str, value: &[u8]) -> Outcome {
    let event = match decode_auth_event(value) {
        Ok(event) => event,
        Err(()) => return skip_malformed("auth consumer bad json", &[]),
    };
    match event {
        AuthEvent::Ignored => Outcome::Commit,
        AuthEvent::OrgDeleted { org_id } => purge_org(store, media_root, &org_id).await,
        AuthEvent::Membership {
            event_id,
            user_id,
            active,
        } => {
            let (Ok(event_uuid), Ok(user)) =
                (Uuid::parse_str(&event_id), Uuid::parse_str(&user_id))
            else {
                // Postgres would answer 22P02 (permanent) for either.
                consumer_skipped("auth", "permanent_db");
                slog::error(
                    "auth consumer membership event has an invalid id",
                    &[("eventId", json!(event_id))],
                );
                return Outcome::Commit;
            };
            match store.is_consumed(event_uuid).await {
                Err(error) => {
                    return skip_if_permanent(
                        "dedup check failed",
                        &error,
                        &[("eventId", json!(event_id))],
                    );
                }
                Ok(true) => return Outcome::Commit,
                Ok(false) => {}
            }
            if let Err(error) = store.set_user_active(user, active).await {
                return skip_if_permanent(
                    "user_projection set active failed",
                    &error,
                    &[("userId", json!(user_id))],
                );
            }
            if let Err(error) = store.mark_consumed(event_uuid).await {
                return skip_if_permanent(
                    "dedup insert failed",
                    &error,
                    &[("eventId", json!(event_id))],
                );
            }
            slog::info(
                "user_projection membership changed",
                &[("userId", json!(user_id)), ("active", json!(active))],
            );
            Outcome::Commit
        }
        AuthEvent::UserCreated {
            event_id,
            org_id,
            user_id,
            username,
            display_name,
            email,
        } => {
            let (Ok(event_uuid), Ok(user), Ok(org)) = (
                Uuid::parse_str(&event_id),
                Uuid::parse_str(&user_id),
                Uuid::parse_str(&org_id),
            ) else {
                consumer_skipped("auth", "permanent_db");
                slog::error(
                    "auth consumer user.created has an invalid id",
                    &[("eventId", json!(event_id))],
                );
                return Outcome::Commit;
            };
            match store.is_consumed(event_uuid).await {
                Err(error) => {
                    return skip_if_permanent(
                        "dedup check failed",
                        &error,
                        &[("eventId", json!(event_id))],
                    );
                }
                Ok(true) => return Outcome::Commit,
                Ok(false) => {}
            }
            if let Err(error) = store
                .upsert_user(user, org, &username, &display_name, &email)
                .await
            {
                return skip_if_permanent(
                    "upsert user_projection failed",
                    &error,
                    &[("userId", json!(user_id))],
                );
            }
            if let Err(error) = store.mark_consumed(event_uuid).await {
                return skip_if_permanent(
                    "dedup insert failed",
                    &error,
                    &[("eventId", json!(event_id))],
                );
            }
            slog::info(
                "user_projection upserted",
                &[("userId", json!(user_id)), ("username", json!(username))],
            );
            Outcome::Commit
        }
    }
}

/// `AuthConsumer.purgeOrg`.
async fn purge_org(store: &Store, media_root: &str, org_id: &str) -> Outcome {
    let Ok(org) = Uuid::parse_str(org_id) else {
        return skip_malformed(
            "auth consumer decode org.deleted",
            &[("orgId", json!(org_id))],
        );
    };
    let deleted = match store.purge_org(org).await {
        Ok(deleted) => deleted,
        Err(error) => {
            return skip_if_permanent("org purge failed", &error, &[("orgId", json!(org_id))]);
        }
    };
    store.purge_org_deks(org);
    if let Err(error) = remove_org_blobs(media_root, org).await {
        slog::error(
            "org blob purge failed",
            &[("orgId", json!(org_id)), ("err", json!(error.to_string()))],
        );
        return Outcome::Retry;
    }
    slog::warn(
        "org purged",
        &[
            ("orgId", json!(org_id)),
            ("rows", json!(format!("{deleted:?}"))),
        ],
    );
    Outcome::Commit
}

pub struct AuthConsumerConfig {
    pub brokers: Vec<String>,
    pub security: SecurityConfig,
    pub media_root: String,
}

pub fn spawn(
    store: Store,
    config: AuthConsumerConfig,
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

/// One tracker for the consumer's whole life (created OUTSIDE the reconnect loop); `on_shutdown` only on a deliberate stop.
async fn run(store: Store, config: AuthConsumerConfig, mut shutdown: watch::Receiver<bool>) {
    let mut tracker = StuckTracker::new("messaging-svc", GROUP_ID);
    'reconnect: while !*shutdown.borrow() {
        let consumer = match Consumer::new(
            &config.brokers,
            GROUP_ID,
            &[TOPIC_AUTH],
            config.security.clone(),
        ) {
            Ok(consumer) => consumer,
            Err(error) => {
                slog::error(
                    "auth consumer cannot start",
                    &[("err", json!(error.to_string()))],
                );
                if wait_for(&mut shutdown, Duration::from_secs(1)).await {
                    break;
                }
                continue;
            }
        };
        loop {
            let message = tokio::select! {
                _ = shutdown.changed() => { if *shutdown.borrow() { break 'reconnect; } continue; }
                received = consumer.recv() => received,
            };
            let message = match message {
                Ok(message) => message,
                Err(error) => {
                    slog::error(
                        "auth consumer read failed",
                        &[("err", json!(error.to_string()))],
                    );
                    if wait_for(&mut shutdown, Duration::from_secs(1)).await {
                        break 'reconnect;
                    }
                    continue 'reconnect;
                }
            };
            tracker.on_batch_fetched(std::slice::from_ref(&message));
            if !process(&store, &config, &message, &mut shutdown).await {
                break 'reconnect; // shutting down mid-retry: left uncommitted, so a restart redelivers it
            }
            match consumer.commit_offset(&message.topic, message.partition, message.offset) {
                Ok(()) => tracker.on_commit([message.topic.as_str()]),
                Err(error) => slog::error(
                    "auth consumer commit failed",
                    &[("err", json!(error.to_string()))],
                ),
            }
        }
    }
    tracker.on_shutdown();
    slog::info("auth consumer stopped", &[]);
}

/// `handleWithRetry`: false only when shut down mid-retry.
async fn process(
    store: &Store,
    config: &AuthConsumerConfig,
    message: &ReceivedMessage,
    shutdown: &mut watch::Receiver<bool>,
) -> bool {
    let started = Instant::now();
    let mut backoff = HANDLE_RETRY_BACKOFF;
    let mut attempt = 0u32;
    let head = metrics::gauge!(CONSUMER_HEAD_EVENT_AGE, "consumer" => CONSUMER_NAME);
    let age = |message: &ReceivedMessage| {
        message.timestamp.map(|ms| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0.0, |d| d.as_secs_f64());
            (now - ms as f64 / 1000.0).max(0.0)
        })
    };
    loop {
        attempt += 1;
        if let Some(seconds) = age(message) {
            head.set(seconds);
        }
        let payload = message.payload.as_deref().unwrap_or(&[]);
        match handle(store, &config.media_root, payload).await {
            Outcome::Commit => {
                head.set(0.0);
                metrics::histogram!(CONSUMER_PROCESS_SECONDS, "consumer" => CONSUMER_NAME)
                    .record(started.elapsed().as_secs_f64());
                if let Some(seconds) = age(message) {
                    metrics::histogram!(CONSUMER_EVENT_AGE_SECONDS, "consumer" => CONSUMER_NAME)
                        .record(seconds);
                }
                return true;
            }
            Outcome::Retry => {
                metrics::counter!(CONSUMER_RETRIES_TOTAL, "consumer" => CONSUMER_NAME, "class" => "unclassified")
                    .increment(1);
                slog::warn(
                    "auth consumer handler failed, retrying",
                    &[
                        ("topic", json!(message.topic)),
                        ("partition", json!(message.partition)),
                        ("offset", json!(message.offset)),
                        ("attempt", json!(attempt)),
                        ("retry_in", json!(format!("{backoff:?}"))),
                    ],
                );
                if wait_for(shutdown, backoff).await {
                    head.set(0.0);
                    return false;
                }
                backoff = (backoff * 2).min(MAX_HANDLE_BACKOFF);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_the_four_user_events_and_org_deleted() {
        let created = br#"{"type":"user.created","eventId":"e","orgId":"o","userId":"u","username":"n","displayName":"d","email":"x@y"}"#;
        assert_eq!(
            decode_auth_event(created),
            Ok(AuthEvent::UserCreated {
                event_id: "e".into(),
                org_id: "o".into(),
                user_id: "u".into(),
                username: "n".into(),
                display_name: "d".into(),
                email: "x@y".into()
            })
        );
        assert_eq!(
            decode_auth_event(br#"{"type":"user.reactivated","eventId":"e","userId":"u"}"#),
            Ok(AuthEvent::Membership {
                event_id: "e".into(),
                user_id: "u".into(),
                active: true
            })
        );
        assert_eq!(
            decode_auth_event(br#"{"type":"user.removed","eventId":"e","userId":"u"}"#),
            Ok(AuthEvent::Membership {
                event_id: "e".into(),
                user_id: "u".into(),
                active: false
            })
        );
        assert_eq!(
            decode_auth_event(br#"{"type":"org.deleted","orgId":"o"}"#),
            Ok(AuthEvent::OrgDeleted { org_id: "o".into() })
        );
    }

    #[test]
    fn unknown_types_are_ignored_and_bad_payloads_are_malformed() {
        assert_eq!(
            decode_auth_event(br#"{"type":"user.updated"}"#),
            Ok(AuthEvent::Ignored)
        );
        assert_eq!(decode_auth_event(b"not json"), Err(()));
        assert_eq!(decode_auth_event(br#"{"type":5}"#), Err(()));
        assert_eq!(
            decode_auth_event(br#"{"type":"org.deleted"}"#),
            Err(()),
            "an empty orgId is malformed"
        );
    }

    #[test]
    fn permanent_vs_transient_database_errors() {
        assert!(is_permanent_db_error(&StoreError::Db(
            DbError::ForeignKeyViolation(None)
        )));
        assert!(is_permanent_db_error(&StoreError::Db(
            DbError::CheckViolation(None)
        )));
        assert!(is_permanent_db_error(&StoreError::Db(DbError::Other(
            Some("22P02".into())
        ))));
        assert!(is_permanent_db_error(&StoreError::Db(DbError::Other(
            Some("23502".into())
        ))));
        assert!(!is_permanent_db_error(&StoreError::Db(
            DbError::UniqueViolation(None)
        )));
        assert!(!is_permanent_db_error(&StoreError::Db(
            DbError::Unavailable
        )));
        assert!(!is_permanent_db_error(&StoreError::Db(DbError::Retryable)));
    }
}
