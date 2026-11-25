//! Kafka domain events -> activity rows: the pure mapping table, ported from `event_map.py` and
//! `event_mapping.py`. This is the SERVER-OBSERVED half of the activity record, derived from events the
//! services emitted while doing the work, so a client cannot forge, suppress or inflate it.
//!
//! Three rules decide what is mapped: there must be an unambiguous HUMAN actor (`notification.created` is a
//! consequence, not an act); it must be a deliberate act (`message.read`/`delivered` fire from scrolling and
//! sockets); and the event must already carry what is needed (a consumer making network calls per message
//! becomes a bottleneck). Membership-lifecycle events are deliberately absent: auth-svc's hash-chained
//! audit log is that record.
//!
//! Message bodies use the structured-payload encoding `"<readable prefix>" U+001F <json envelope>`;
//! splitting on the separator yields exactly the readable prefix the product shows, so attachment ids and
//! shared coordinates cannot leak into telemetry even though the raw body rides the Kafka event.
//!
//! Pure: no I/O. A non-UUID id is skipped (it would otherwise fail every redelivery of the whole batch) and
//! counted in `telemetry_events_skipped_total{reason="id_not_a_uuid"}`; an unmapped event type is ordinary
//! traffic (these five topics carry far more than the timeline records) and is not counted.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde_json::Value;
use uuid::Uuid;

use crate::activity::{ActivityRow, clamp_occurred_at, parse_client_timestamp};
use crate::api::WriteLimits;

const MAX_ID_LEN: usize = 128;
/// Message bodies: `"{readable prefix}" + U+001F + JSON.stringify(envelope)`.
pub const ENVELOPE_SENTINEL: char = '\u{1f}';
pub const PREVIEW_MAX_CHARS: usize = 120;
/// Longest a copied detail value may be (a sanitised filename is the longest thing mapped).
pub const DETAIL_VALUE_MAX_CHARS: usize = 255;

/// How one event type becomes one activity row.
#[derive(Debug, Clone, Copy)]
pub struct Mapping {
    /// The event key holding the acting user's id.
    pub actor_field: &'static str,
    /// `auth`, `engagement` or `moderation`.
    pub category: &'static str,
    /// The stable verb stored on the row.
    pub action: &'static str,
    pub surface: Option<&'static str>,
    pub target_kind: Option<&'static str>,
    pub target_field: Option<&'static str>,
    /// The event key whose value becomes the encrypted preview. Only message bodies qualify.
    pub preview_field: Option<&'static str>,
    /// `(detail key, event key)` pairs copied into the same encrypted detail, as bounded strings.
    pub detail_fields: &'static [(&'static str, &'static str)],
}

const fn mapping(
    actor_field: &'static str,
    category: &'static str,
    action: &'static str,
    surface: Option<&'static str>,
    target_kind: Option<&'static str>,
    target_field: Option<&'static str>,
) -> Mapping {
    Mapping {
        actor_field,
        category,
        action,
        surface,
        target_kind,
        target_field,
        preview_field: None,
        detail_fields: &[],
    }
}

/// The mapping table, keyed by the event's `type`.
pub fn mapping_for(event_type: &str) -> Option<Mapping> {
    let some = Some;
    Some(match event_type {
        // messaging
        "message.created" => Mapping {
            preview_field: some("body"),
            ..mapping(
                "senderId",
                "engagement",
                "message.sent",
                some("chats"),
                some("conversation"),
                some("conversationId"),
            )
        },
        "channel.message.created" => Mapping {
            preview_field: some("body"),
            ..mapping(
                "senderId",
                "engagement",
                "channel.message.sent",
                some("channels"),
                some("channel"),
                some("channelId"),
            )
        },
        "message.forwarded" => mapping(
            "forwardedBy",
            "engagement",
            "message.forwarded",
            some("chats"),
            some("message"),
            some("messageId"),
        ),
        "conversation.ignored" => mapping(
            "ignoredBy",
            "moderation",
            "conversation.ignored",
            some("chats"),
            some("conversation"),
            some("conversationId"),
        ),
        "conversation.blocked" => mapping(
            "blockedBy",
            "moderation",
            "user.blocked",
            some("chats"),
            some("conversation"),
            some("conversationId"),
        ),
        "conversation.unblocked" => mapping(
            "unblockedBy",
            "moderation",
            "user.unblocked",
            some("chats"),
            some("conversation"),
            some("conversationId"),
        ),
        // A reader explicitly started a download of a mail's file ("download initiated"). Emitted by
        // messaging-svc in the same transaction that validated the reader, the mail and the file.
        "mail.attachment.downloaded" => Mapping {
            detail_fields: &[
                ("filename", "filename"),
                ("mime", "mime"),
                ("sizeBytes", "sizeBytes"),
                ("mailId", "mailId"),
            ],
            ..mapping(
                "actorId",
                "engagement",
                "mail.attachment.downloaded",
                some("mail"),
                some("attachment"),
                some("attachmentId"),
            )
        },
        // tasks: `task.assigned` is attributed to the ALLOCATOR; every other transition to the assignee.
        "task.assigned" => mapping(
            "senderId",
            "engagement",
            "task.allocated",
            some("tasks"),
            some("task"),
            some("taskId"),
        ),
        "task.acknowledged" => mapping(
            "assigneeId",
            "engagement",
            "task.acknowledged",
            some("tasks"),
            some("task"),
            some("taskId"),
        ),
        "task.completed" => mapping(
            "assigneeId",
            "engagement",
            "task.completed",
            some("tasks"),
            some("task"),
            some("taskId"),
        ),
        "task.ignored" => mapping(
            "assigneeId",
            "engagement",
            "task.ignored",
            some("tasks"),
            some("task"),
            some("taskId"),
        ),
        "task.left" => mapping(
            "assigneeId",
            "engagement",
            "task.left",
            some("tasks"),
            some("task"),
            some("taskId"),
        ),
        "task.reviewed" => mapping(
            "senderId",
            "engagement",
            "task.reviewed",
            some("tasks"),
            some("task"),
            some("taskId"),
        ),
        // auth (emitted by auth-svc in the same transaction as the state change)
        "user.session.started" => mapping("userId", "auth", "login", None, None, None),
        "user.session.ended" => mapping("userId", "auth", "logout", None, None, None),
        "user.org_switched" => mapping("userId", "auth", "org.switched", None, None, None),
        _ => return None,
    })
}

/// A scalar event field as a bounded, non-empty string, or `None` to omit it. Strings and integers only: a
/// bool, a float, a list or a nested object is not a fact this mapping knows how to store safely.
pub fn detail_value_of(value: &Value) -> Option<String> {
    match value {
        Value::Number(number) if number.is_i64() || number.is_u64() => Some(number.to_string()),
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.chars().take(DETAIL_VALUE_MAX_CHARS).collect())
            }
        }
        _ => None,
    }
}

/// The human-readable prefix of a message body, bounded; `None` for an empty body so a system entry (a
/// missed-call marker) does not produce a blank preview row.
pub fn preview_of(body: &Value) -> Option<String> {
    let body = body.as_str().filter(|text| !text.is_empty())?;
    let readable = body
        .split(ENVELOPE_SENTINEL)
        .next()
        .unwrap_or_default()
        .trim();
    if readable.is_empty() {
        return None;
    }
    if readable.chars().count() <= PREVIEW_MAX_CHARS {
        return Some(readable.to_owned());
    }
    let cut: String = readable.chars().take(PREVIEW_MAX_CHARS - 1).collect();
    Some(format!("{}…", cut.trim_end()))
}

/// Ids arrive from other services, so they are trusted-ish but never unbounded.
fn bounded(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str().filter(|text| !text.is_empty())?;
    Some(text.chars().take(MAX_ID_LEN).collect())
}

fn skip_invalid_id(field: &str, value: &str, event: &Value) {
    metrics::counter!("telemetry_events_skipped_total", "reason" => "id_not_a_uuid").increment(1);
    let shown_value: String = value.chars().take(MAX_ID_LEN).collect();
    let shown_event_id: String = event
        .get("eventId")
        .map(|v: &Value| v.to_string())
        .unwrap_or_default()
        .chars()
        .take(MAX_ID_LEN)
        .collect();
    tracing::warn!(field, value = %shown_value, event_id = %shown_event_id, "event_id_not_a_uuid");
}

/// Translate one domain event, or `None` when it is not mapped. Pure apart from the skew clamp.
pub fn to_activity_row(
    event: &Value,
    now: DateTime<Utc>,
    limits: &WriteLimits,
) -> Option<ActivityRow> {
    let object = event.as_object()?;
    let mapping = mapping_for(
        object
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default(),
    )?;
    let raw_org = bounded(object.get("orgId"))?;
    let raw_user = bounded(object.get(mapping.actor_field))?;
    // `activity_events.org_id`/`user_id` are `uuid` columns. Length-bounding is not validation: a non-UUID
    // id used to raise a DataError at insert and fail the whole batch on every redelivery. Skip instead.
    let (org_id, user_id) = match (Uuid::parse_str(&raw_org), Uuid::parse_str(&raw_user)) {
        (Ok(org), Ok(user)) => (org, user),
        (Err(_), _) => {
            skip_invalid_id("orgId", &raw_org, event);
            return None;
        }
        (_, Err(_)) => {
            skip_invalid_id(mapping.actor_field, &raw_user, event);
            return None;
        }
    };

    let mut detail: BTreeMap<String, String> = BTreeMap::new();
    if let Some(field) = mapping.preview_field
        && let Some(preview) = object.get(field).and_then(preview_of)
    {
        detail.insert("preview".to_owned(), preview);
    }
    for (detail_key, event_key) in mapping.detail_fields {
        if let Some(value) = object.get(*event_key).and_then(detail_value_of) {
            detail.insert((*detail_key).to_owned(), value);
        }
    }
    let raw_time = object
        .get("occurredAt")
        .and_then(Value::as_str)
        .and_then(parse_client_timestamp);
    Some(ActivityRow {
        org_id,
        user_id,
        occurred_at: clamp_occurred_at(raw_time, now, true, limits),
        source: "server".to_owned(),
        category: mapping.category.to_owned(),
        action: mapping.action.to_owned(),
        session_id: None,
        surface: mapping.surface.map(str::to_owned),
        target_kind: mapping.target_kind.map(str::to_owned),
        target_id: mapping
            .target_field
            .and_then(|field| bounded(object.get(field))),
        duration_ms: None,
        detail,
        client_event_id: None,
    })
}

/// Map one event to `(row, event_id)`, or `None` to skip it. Skipping covers three normal cases: no
/// `eventId` (it cannot be dedup-claimed, so cannot be written safely); an `eventId` that is not a UUID
/// (`consumed_events.event_id` is a `uuid` column; a malformed id used to be a poison message that blocked
/// its own partition); and an event type this service does not record (the MAJORITY of the traffic).
pub fn to_claimable(
    event: &Value,
    now: DateTime<Utc>,
    limits: &WriteLimits,
) -> Option<(ActivityRow, Uuid)> {
    let raw = event.get("eventId")?;
    let text = match raw {
        Value::Null | Value::Bool(false) => return None,
        Value::String(text) if text.is_empty() => return None,
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    let Ok(event_id) = Uuid::parse_str(&text) else {
        metrics::counter!("telemetry_events_skipped_total", "reason" => "id_not_a_uuid")
            .increment(1);
        tracing::warn!(
            event_id = %text.chars().take(MAX_ID_LEN).collect::<String>(),
            "event_id_not_a_uuid"
        );
        return None;
    };
    let row = to_activity_row(event, now, limits)?;
    Some((row, event_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn limits() -> WriteLimits {
        WriteLimits {
            first_beat_max_credit_ms: 120_000,
            max_new_sessions_per_minute: 10,
            max_clock_skew_future_seconds: 300,
            max_clock_backdate_seconds: 86_400,
            partition_days_ahead: 30,
        }
    }

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-11-20T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    const ORG: &str = "11111111-1111-4111-8111-111111111111";
    const USER: &str = "22222222-2222-4222-8222-222222222222";
    const EVENT: &str = "33333333-3333-4333-8333-333333333333";

    #[test]
    fn the_mapping_table_attributes_each_act_to_its_human_actor() {
        let expect = [
            ("message.created", "senderId", "engagement", "message.sent"),
            (
                "channel.message.created",
                "senderId",
                "engagement",
                "channel.message.sent",
            ),
            (
                "message.forwarded",
                "forwardedBy",
                "engagement",
                "message.forwarded",
            ),
            (
                "conversation.ignored",
                "ignoredBy",
                "moderation",
                "conversation.ignored",
            ),
            (
                "conversation.blocked",
                "blockedBy",
                "moderation",
                "user.blocked",
            ),
            (
                "conversation.unblocked",
                "unblockedBy",
                "moderation",
                "user.unblocked",
            ),
            (
                "mail.attachment.downloaded",
                "actorId",
                "engagement",
                "mail.attachment.downloaded",
            ),
            ("task.assigned", "senderId", "engagement", "task.allocated"),
            (
                "task.acknowledged",
                "assigneeId",
                "engagement",
                "task.acknowledged",
            ),
            (
                "task.completed",
                "assigneeId",
                "engagement",
                "task.completed",
            ),
            ("task.ignored", "assigneeId", "engagement", "task.ignored"),
            ("task.left", "assigneeId", "engagement", "task.left"),
            ("task.reviewed", "senderId", "engagement", "task.reviewed"),
            ("user.session.started", "userId", "auth", "login"),
            ("user.session.ended", "userId", "auth", "logout"),
            ("user.org_switched", "userId", "auth", "org.switched"),
        ];
        for (kind, actor, category, action) in expect {
            let m = mapping_for(kind).unwrap_or_else(|| panic!("{kind} is mapped"));
            assert_eq!(
                (m.actor_field, m.category, m.action),
                (actor, category, action),
                "{kind}"
            );
        }
        // Consequences and non-deliberate acts are NOT mapped.
        for kind in [
            "notification.created",
            "message.read",
            "message.delivered",
            "user.role_changed",
            "task.withdrawn",
            "org.deleted",
        ] {
            assert!(mapping_for(kind).is_none(), "{kind}");
        }
    }

    #[test]
    fn a_message_becomes_a_row_with_only_the_readable_preview() {
        let event = json!({
            "eventId": EVENT, "type": "message.created", "orgId": ORG, "senderId": USER,
            "conversationId": "conv-1", "occurredAt": "2026-11-20T11:59:00Z",
            "body": "Shared a location\u{1f}{\"lat\":1.0,\"lng\":2.0}",
        });
        let (row, event_id) = to_claimable(&event, now(), &limits()).expect("mapped");
        assert_eq!(event_id, Uuid::parse_str(EVENT).unwrap());
        assert_eq!(
            (
                row.category.as_str(),
                row.action.as_str(),
                row.source.as_str()
            ),
            ("engagement", "message.sent", "server")
        );
        assert_eq!(
            (
                row.surface.as_deref(),
                row.target_kind.as_deref(),
                row.target_id.as_deref()
            ),
            (Some("chats"), Some("conversation"), Some("conv-1"))
        );
        assert_eq!(
            row.detail["preview"], "Shared a location",
            "the JSON envelope never leaves the producer"
        );
        assert_eq!(
            row.client_event_id, None,
            "server rows are deduped by consumed_events, not by a client id"
        );
    }

    #[test]
    fn previews_and_details_are_bounded() {
        assert_eq!(preview_of(&json!("")), None);
        assert_eq!(
            preview_of(&json!("\u{1f}{}")),
            None,
            "an envelope-only body has no readable text"
        );
        assert_eq!(preview_of(&json!("  hi  ")).as_deref(), Some("hi"));
        let long = "x".repeat(300);
        let preview = preview_of(&json!(long)).unwrap();
        assert_eq!(
            preview.chars().count(),
            PREVIEW_MAX_CHARS,
            "119 characters plus an ellipsis"
        );
        assert!(preview.ends_with('…'));
        assert_eq!(detail_value_of(&json!(42)).as_deref(), Some("42"));
        assert_eq!(detail_value_of(&json!(true)), None);
        assert_eq!(detail_value_of(&json!(1.5)), None);
        assert_eq!(detail_value_of(&json!(["a"])), None);
        assert_eq!(detail_value_of(&json!("   ")), None);
        assert_eq!(
            detail_value_of(&json!(format!("  {}  ", "y".repeat(400))))
                .unwrap()
                .chars()
                .count(),
            255
        );
    }

    #[test]
    fn file_downloads_copy_their_scalar_facts_into_the_detail() {
        let event = json!({
            "eventId": EVENT, "type": "mail.attachment.downloaded", "orgId": ORG, "actorId": USER,
            "attachmentId": "att-9", "filename": "plan.pdf", "mime": "application/pdf",
            "sizeBytes": 1024, "mailId": "m-1", "extra": "ignored",
        });
        let (row, _) = to_claimable(&event, now(), &limits()).unwrap();
        assert_eq!(
            row.detail.keys().map(String::as_str).collect::<Vec<_>>(),
            ["filename", "mailId", "mime", "sizeBytes"]
        );
        assert_eq!(row.detail["sizeBytes"], "1024");
    }

    #[test]
    fn unusable_events_are_skipped_not_failed() {
        let ok = |patch: Value| {
            let mut event = json!({"eventId": EVENT, "type": "task.completed", "orgId": ORG, "assigneeId": USER, "taskId": "t1"});
            for (key, value) in patch.as_object().unwrap() {
                event[key] = value.clone();
            }
            to_claimable(&event, now(), &limits())
        };
        assert!(ok(json!({})).is_some());
        assert!(
            ok(json!({"eventId": null})).is_none(),
            "no event id: it cannot be dedup-claimed"
        );
        assert!(ok(json!({"eventId": ""})).is_none());
        assert!(
            ok(json!({"eventId": "not-a-uuid"})).is_none(),
            "a poison message is skipped"
        );
        assert!(ok(json!({"orgId": "nope"})).is_none());
        assert!(ok(json!({"assigneeId": "nope"})).is_none());
        assert!(ok(json!({"orgId": null})).is_none());
        assert!(
            ok(json!({"type": "something.else"})).is_none(),
            "an unmapped type is ordinary traffic"
        );
        assert!(to_claimable(&json!([1, 2]), now(), &limits()).is_none());
    }

    #[test]
    fn server_time_is_kept_when_old_and_bounded_when_in_the_future() {
        let make = |at: &str| {
            let event = json!({"eventId": EVENT, "type": "user.session.started", "orgId": ORG, "userId": USER, "occurredAt": at});
            to_activity_row(&event, now(), &limits())
                .unwrap()
                .occurred_at
        };
        assert_eq!(
            make("2026-11-10T00:00:00Z"),
            DateTime::parse_from_rfc3339("2026-11-10T00:00:00Z").unwrap(),
            "a late Kafka delivery keeps its event time"
        );
        assert_eq!(
            make("2030-01-01T00:00:00Z"),
            DateTime::parse_from_rfc3339("2026-11-20T12:05:00Z").unwrap(),
            "future skew is bounded"
        );
        let missing =
            json!({"eventId": EVENT, "type": "user.session.started", "orgId": ORG, "userId": USER});
        assert_eq!(
            to_activity_row(&missing, now(), &limits())
                .unwrap()
                .occurred_at,
            now().fixed_offset()
        );
    }
}
