//! File-event audit forwarding to auth-svc's hash-chained audit log, ported from the file-event half of
//! `services/telemetry-svc/app/audit_forward.py` (the organisation-setting half is in `settings.rs`).
//!
//! telemetry keeps its own `security` row for every file act (the timeline's Security FILTER); the
//! member-detail Security TAB reads auth-svc's `audit_log`, whose only writer is auth-svc, so each act is
//! also reported through its internal API: `POST {AUTH_INTERNAL_BASE}/internal/audit/file-events` with
//! `{"orgId", "events": [...]}` and `X-Internal-Token`.
//!
//! Delivery contract (the caller is the beacon route): called AFTER the beacon's rows are committed,
//! only for file acts. ANY failure to confirm the write is an error: the route answers 503, the client
//! keeps and resends the batch unchanged, and the resend lands here again; auth-svc writes one row per
//! `eventId`, so redelivery is harmless. There is no queue here to lose.
//!
//! Exceptions that are logged but NOT retried: no secret configured (dev stack), and a 400/422 answer
//! (the payload itself is invalid; resending the same bytes cannot succeed, and failing the beacon would
//! wedge the client behind its own retry). Events auth-svc `rejected` (the actor is not a member of the
//! org) are a permanent answer: logged, not raised.
//!
//! STATUS: written without a compiler; never compiled or executed.

use serde_json::{Map, Value, json};

use crate::activity::{ActivityRow, python_isoformat};
use crate::settings::AuditError;

const CONTEXT_KINDS: [&str; 2] = ["direct", "channel"];

/// `_text`: `None` for an absent or blank value, otherwise the value cut to `limit` CHARACTERS.
fn text(value: Option<&str>, limit: usize) -> Option<String> {
    let value = value?;
    if value.trim().is_empty() {
        return None;
    }
    Some(value.chars().take(limit).collect())
}

/// One security row, shaped for auth-svc's `FileAuditEvent`. The chat/channel context is taken exactly
/// as the client captured it; an unknown kind (or a context without a name) is left out rather than
/// guessed, so the audit row never says "in undefined".
pub fn file_audit_event(
    row: &ActivityRow,
    event_id: &str,
    auth_session_id: Option<&str>,
    ip: Option<&str>,
    user_agent: Option<&str>,
    request_id: Option<&str>,
) -> Value {
    let kind = row.detail.get("contextKind").map(String::as_str);
    let in_context = kind.is_some_and(|kind| CONTEXT_KINDS.contains(&kind));
    let detail = |key: &str, limit: usize| text(row.detail.get(key).map(String::as_str), limit);
    let mut event = Map::new();
    event.insert("eventId".into(), json!(event_id));
    event.insert("actorId".into(), json!(row.user_id.to_string()));
    event.insert("action".into(), json!(row.action));
    event.insert(
        "occurredAt".into(),
        json!(python_isoformat(&row.occurred_at)),
    );
    event.insert("platform".into(), json!(text(Some(&row.source), 16)));
    event.insert("fileId".into(), json!(text(row.target_id.as_deref(), 128)));
    event.insert("fileName".into(), json!(detail("filename", 255)));
    event.insert(
        "contextKind".into(),
        json!(if in_context { kind } else { None }),
    );
    event.insert(
        "contextId".into(),
        json!(if in_context {
            detail("contextId", 128)
        } else {
            None
        }),
    );
    event.insert(
        "contextName".into(),
        json!(if in_context {
            detail("contextName", 255)
        } else {
            None
        }),
    );
    event.insert(
        "activitySessionId".into(),
        json!(text(row.session_id.map(|id| id.to_string()).as_deref(), 36)),
    );
    event.insert("sessionId".into(), json!(text(auth_session_id, 64)));
    event.insert("ip".into(), json!(text(ip, 64)));
    event.insert("userAgent".into(), json!(text(user_agent, 512)));
    event.insert("requestId".into(), json!(text(request_id, 128)));
    Value::Object(event)
}

/// `forward_file_events`. `Ok(())` also covers the logged-not-raised cases above.
pub async fn forward_file_events(
    client: &reqwest::Client,
    auth_base: &str,
    auth_token: &str,
    org_id: &str,
    events: &[Value],
) -> Result<(), AuditError> {
    if events.is_empty() {
        return Ok(());
    }
    if auth_token.is_empty() {
        // Unreachable in production (config refuses to boot without it): nothing to authenticate with.
        tracing::warn!(events = events.len(), "file_audit_forward_skipped_no_token");
        return Ok(());
    }
    let url = format!(
        "{}/internal/audit/file-events",
        auth_base.trim_end_matches('/')
    );
    let response = crate::trace::apply(
        client
            .post(&url)
            .header("X-Internal-Token", auth_token)
            .json(&json!({"orgId": org_id, "events": events})),
    )
    .send()
    .await
    .map_err(|error| {
        tracing::warn!(error = %error, events = events.len(), "file_audit_forward_failed");
        AuditError::Unavailable
    })?;
    let status = response.status().as_u16();
    if matches!(status, 400 | 422) {
        tracing::error!(status, events = events.len(), "file_audit_forward_invalid");
        return Ok(());
    }
    if status != 200 {
        tracing::warn!(status, events = events.len(), "file_audit_forward_rejected");
        return Err(AuditError::Unavailable);
    }
    // A non-JSON 200 raises in the legacy `resp.json()` (unhandled, HTTP 500).
    let result: Value = response.json().await.map_err(|_| AuditError::Unhandled)?;
    if let Some(rejected) = result.get("rejected").filter(|value| is_truthy(value)) {
        tracing::warn!(rejected = %rejected, events = events.len(), "file_audit_events_rejected");
    }
    Ok(())
}

fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::DateTime;
    use std::collections::BTreeMap;
    use uuid::Uuid;

    fn row(detail: &[(&str, &str)]) -> ActivityRow {
        ActivityRow {
            org_id: Uuid::from_u128(1),
            user_id: Uuid::from_u128(2),
            occurred_at: DateTime::parse_from_rfc3339("2026-11-20T12:00:00+02:00").unwrap(),
            source: "web".into(),
            category: "security".into(),
            action: "file.opened".into(),
            session_id: Some(Uuid::from_u128(3)),
            surface: None,
            target_kind: Some("file".into()),
            target_id: Some("file-1".into()),
            duration_ms: None,
            detail: detail
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect::<BTreeMap<_, _>>(),
            client_event_id: None,
        }
    }

    #[test]
    fn the_event_has_the_legacy_keys_in_order_and_bounded_text() {
        let event = file_audit_event(
            &row(&[
                ("filename", "a.pdf"),
                ("contextKind", "channel"),
                ("contextId", "c1"),
                ("contextName", "eng"),
            ]),
            "evt-1",
            Some("sid"),
            Some("203.0.113.9"),
            Some("agent"),
            Some("req"),
        );
        let keys: Vec<&str> = event
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            [
                "eventId",
                "actorId",
                "action",
                "occurredAt",
                "platform",
                "fileId",
                "fileName",
                "contextKind",
                "contextId",
                "contextName",
                "activitySessionId",
                "sessionId",
                "ip",
                "userAgent",
                "requestId"
            ]
        );
        assert_eq!(
            event["occurredAt"], "2026-11-20T12:00:00+02:00",
            "the client's own offset is kept, as isoformat() does"
        );
        assert_eq!(event["contextKind"], "channel");
        assert_eq!(event["contextName"], "eng");
        assert_eq!(event["activitySessionId"], Uuid::from_u128(3).to_string());
    }

    #[test]
    fn an_unknown_context_kind_leaves_the_context_out() {
        let event = file_audit_event(
            &row(&[
                ("contextKind", "weird"),
                ("contextId", "c1"),
                ("contextName", "x"),
            ]),
            "e",
            None,
            None,
            None,
            None,
        );
        assert_eq!(event["contextKind"], Value::Null);
        assert_eq!(event["contextId"], Value::Null);
        assert_eq!(event["contextName"], Value::Null);
        assert_eq!(event["sessionId"], Value::Null);
        assert_eq!(event["ip"], Value::Null);
    }

    #[test]
    fn text_is_bounded_in_characters_and_blank_is_absent() {
        assert_eq!(text(Some("   "), 5), None);
        assert_eq!(text(None, 5), None);
        assert_eq!(text(Some("ééééééé"), 3).as_deref(), Some("ééé"));
    }
}
