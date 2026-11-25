//! `PUT /telemetry/settings` and the auth-svc audit forwarder it depends on: the Rust port of
//! `write_settings` (routes/intervals.py), `put_settings` / `setting_changes` (intervals.py) and
//! `forward_setting_events` (audit_forward.py).
//!
//! Changing what is recorded about people is an AUDITED act: the change is written and reported to
//! auth-svc's hash-chained audit log inside ONE transaction, and it commits only if auth-svc confirms.
//! The forward FAILS CLOSED in every way (no secret, unreachable, any answer but 200, an actor auth-svc
//! does not accept as an admin, or events not all confirmed). Redelivery is harmless: auth-svc writes
//! one row per `eventId`.
//!
//! Order of checks (FastAPI): malformed JSON (422) -> authentication (401) -> body validation (422) ->
//! `org_admin` role (403) -> audit refusal (403) / unavailable (503).
//!
//! Not ported here: the file-event forwarder used by the beacon (`forward_file_events`), which belongs
//! with the beacon route.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::net::SocketAddr;

use axum::Json;
use axum::body::{Body, to_bytes};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, Request};
use bliss_auth::authenticate::Principal;
use bliss_db::{Db, OrgId, Tenant};
use bliss_error::{ApiError, FieldError, Loc};
use serde_json::{Map, Value, json};
use sqlx::Row;
use uuid::Uuid;

use crate::api::{ApiState, TrackingSettings, authenticate, parse_claim};

const MAX_BODY_BYTES: usize = 1 << 20;
const DEFAULT_SETTINGS: TrackingSettings = TrackingSettings {
    enabled: true,
    idle_threshold_seconds: 300,
};

/// What auth-svc's audit event records about the request that made the change. Empty values are left
/// out of the event.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RequestMeta {
    pub request_id: Option<String>,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum AuditError {
    /// auth-svc answered and refused: the actor is not (or no longer) an admin of this org (403).
    Refused,
    /// auth-svc did not confirm the write (503).
    Unavailable,
    /// An unhandled failure in the legacy code (a non-JSON or malformed answer): HTTP 500.
    Unhandled,
}

pub async fn write_settings(
    State(state): State<ApiState>,
    request: Request<Body>,
) -> Result<Json<TrackingSettings>, ApiError> {
    let (parts, body) = request.into_parts();
    let bytes = to_bytes(body, MAX_BODY_BYTES)
        .await
        .map_err(|_| ApiError::new(413, "request entity too large"))?;
    let raw = read_json(&bytes)?;
    let principal = authenticate(&state, &parts.headers, "PUT").await?;
    let new = validate_settings(&raw)?;
    require_admin(&principal)?;
    let peer = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(address)| address.ip().to_string());
    let meta = RequestMeta {
        request_id: header(&parts.headers, "x-request-id"),
        ip: client_ip(&parts.headers, peer.as_deref()),
        user_agent: header(&parts.headers, "user-agent")
            .map(|value| value.chars().take(256).collect()),
    };
    save_settings(
        &state.db,
        &state.task_client,
        &state.auth_internal_base,
        &state.auth_internal_token,
        &principal,
        new,
        &meta,
    )
    .await
    .map(Json)
}

pub(crate) fn header(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

/// `routes/ingest._client_ip`: the LAST `X-Forwarded-For` entry (everything before it was supplied by
/// the client), else the socket peer.
pub(crate) fn client_ip(headers: &HeaderMap, peer: Option<&str>) -> Option<String> {
    if let Some(forwarded) = header(headers, "x-forwarded-for")
        && let Some(last) = forwarded
            .split(',')
            .map(str::trim)
            .rfind(|part| !part.is_empty())
    {
        return Some(last.to_owned());
    }
    peer.map(str::to_owned)
}

pub(crate) fn require_admin(principal: &Principal) -> Result<(), ApiError> {
    if principal.roles.iter().any(|role| role == "org_admin") {
        Ok(())
    } else {
        Err(ApiError::new(403, "org_admin role required"))
    }
}

/// The audited write. `meta` carries the request facts for the audit event.
pub async fn save_settings(
    db: &Db,
    client: &reqwest::Client,
    auth_base: &str,
    auth_token: &str,
    principal: &Principal,
    new: TrackingSettings,
    meta: &RequestMeta,
) -> Result<TrackingSettings, ApiError> {
    let org_id = parse_claim(&principal.org_id)?;
    let user_id = parse_claim(&principal.user_id)?;
    let mut tx = db
        .begin(Tenant::new(OrgId::new(org_id)))
        .await
        .map_err(|error| {
            tracing::error!(error = %error, "begin telemetry settings write failed");
            ApiError::internal()
        })?;
    let previous = load_settings(&mut tx, org_id).await?;
    sqlx::query(
        "INSERT INTO org_tracking_settings \
           (org_id, interval_tracking_enabled, idle_threshold_seconds, updated_by, updated_at) \
         VALUES ($1, $2, $3, $4, now()) \
         ON CONFLICT (org_id) DO UPDATE SET \
           interval_tracking_enabled = EXCLUDED.interval_tracking_enabled, \
           idle_threshold_seconds = EXCLUDED.idle_threshold_seconds, \
           updated_by = EXCLUDED.updated_by, updated_at = now()",
    )
    .bind(org_id)
    .bind(new.enabled)
    .bind(new.idle_threshold_seconds)
    .bind(user_id)
    .execute(tx.conn())
    .await
    .map_err(|error| {
        tracing::error!(error = %error, "write telemetry settings failed");
        ApiError::internal()
    })?;
    // What is recorded about people belongs in the operational log with who changed it.
    tracing::warn!(
        org_id = %org_id, by = %user_id, enabled = new.enabled,
        idle_threshold_s = new.idle_threshold_seconds, "tracking_settings_changed"
    );
    let events = setting_changes(&previous, &new, &principal.user_id, meta);
    match forward_setting_events(client, auth_base, auth_token, &principal.org_id, &events).await {
        Ok(()) => {}
        Err(AuditError::Refused) => {
            return Err(ApiError::new(403, "not authorised to change this setting"));
        }
        Err(AuditError::Unavailable) => {
            return Err(ApiError::new(503, "audit record unavailable, retry"));
        }
        Err(AuditError::Unhandled) => return Err(ApiError::internal()),
    }
    tx.commit().await.map_err(|error| {
        tracing::error!(error = %error, "commit telemetry settings write failed");
        ApiError::internal()
    })?;
    Ok(new)
}

pub(crate) async fn load_settings(
    tx: &mut bliss_db::Tx,
    org_id: Uuid,
) -> Result<TrackingSettings, ApiError> {
    let read = |error: sqlx::Error| {
        tracing::error!(error = %error, "read telemetry settings failed");
        ApiError::internal()
    };
    let row = sqlx::query(
        "SELECT interval_tracking_enabled, idle_threshold_seconds \
         FROM org_tracking_settings WHERE org_id = $1",
    )
    .bind(org_id)
    .fetch_optional(tx.conn())
    .await
    .map_err(read)?;
    match row {
        None => Ok(DEFAULT_SETTINGS),
        Some(row) => Ok(TrackingSettings {
            enabled: row.try_get("interval_tracking_enabled").map_err(read)?,
            idle_threshold_seconds: row.try_get("idle_threshold_seconds").map_err(read)?,
        }),
    }
}

/// One audit event per field that actually changed, in the shape auth-svc's
/// `/internal/audit/org-setting-events` takes. `eventId` makes redelivery idempotent there.
pub(crate) fn setting_changes(
    previous: &TrackingSettings,
    new: &TrackingSettings,
    actor_id: &str,
    meta: &RequestMeta,
) -> Vec<Value> {
    let mut out = Vec::new();
    let changes: [(&str, Value, Value); 2] = [
        (
            "activity.tracking_enabled",
            json!(previous.enabled),
            json!(new.enabled),
        ),
        (
            "activity.idle_threshold_seconds",
            json!(previous.idle_threshold_seconds),
            json!(new.idle_threshold_seconds),
        ),
    ];
    for (setting, before, after) in changes {
        if before == after {
            continue;
        }
        let mut event = Map::new();
        event.insert("eventId".into(), json!(Uuid::new_v4().to_string()));
        event.insert("actorId".into(), json!(actor_id));
        event.insert("setting".into(), json!(setting));
        event.insert("previous".into(), before);
        event.insert("new".into(), after);
        for (key, value) in [
            ("requestId", &meta.request_id),
            ("ip", &meta.ip),
            ("userAgent", &meta.user_agent),
        ] {
            if let Some(value) = value.as_ref().filter(|value| !value.is_empty()) {
                event.insert(key.to_owned(), json!(value));
            }
        }
        out.push(Value::Object(event));
    }
    out
}

/// `forward_setting_events`: records the change in auth-svc's audit log, failing closed.
pub async fn forward_setting_events(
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
        tracing::error!(events = events.len(), "setting_audit_no_token");
        return Err(AuditError::Unavailable);
    }
    let url = format!(
        "{}/internal/audit/org-setting-events",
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
        tracing::warn!(error = %error, "setting_audit_forward_failed");
        AuditError::Unavailable
    })?;
    if response.status().as_u16() != 200 {
        tracing::warn!(
            status = response.status().as_u16(),
            "setting_audit_forward_rejected"
        );
        return Err(AuditError::Unavailable);
    }
    // The legacy `resp.json()` raising is an unhandled error (HTTP 500).
    let result: Value = response.json().await.map_err(|_| AuditError::Unhandled)?;
    if result.get("rejected").is_some_and(is_truthy) {
        tracing::warn!("setting_audit_actor_refused");
        return Err(AuditError::Refused);
    }
    let count = |key: &str| -> Result<i64, AuditError> {
        match result.get(key) {
            None => Ok(0),
            Some(value) => value.as_i64().ok_or(AuditError::Unhandled),
        }
    };
    let confirmed = count("written")? + count("duplicates")?;
    if usize::try_from(confirmed).ok() != Some(events.len()) {
        return Err(AuditError::Unavailable);
    }
    Ok(())
}

/// Python truthiness of a JSON value (`if result.get("rejected")`).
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

// ---------------------------------------------------------------------------------------------
// Request validation (`TrackingSettings`: extra="forbid", enabled: bool, 60 <= idle <= 3600)
// ---------------------------------------------------------------------------------------------

pub(crate) fn read_json(bytes: &[u8]) -> Result<Option<Value>, ApiError> {
    if bytes.is_empty() {
        return Ok(None);
    }
    serde_json::from_slice::<Value>(bytes)
        .map(Some)
        .map_err(|error| {
            let mut ctx = Map::new();
            ctx.insert("error".to_owned(), json!("Expecting value"));
            let position = u64::try_from(error.column().saturating_sub(1)).unwrap_or(0);
            ApiError::validation(&[FieldError::new(
                "json_invalid",
                vec![Loc::from("body"), Loc::from(position)],
                "JSON decode error",
                json!({}),
            )
            .with_ctx(ctx)])
        })
}

fn loc(field: &str) -> Vec<Loc> {
    vec![Loc::from("body"), Loc::from(field)]
}

pub(crate) fn validate_settings(raw: &Option<Value>) -> Result<TrackingSettings, ApiError> {
    let invalid = |errors: Vec<FieldError>| ApiError::validation(&errors);
    let Some(body) = raw else {
        return Err(invalid(vec![FieldError::new(
            "missing",
            vec![Loc::from("body")],
            "Field required",
            Value::Null,
        )]));
    };
    let Value::Object(map) = body else {
        return Err(invalid(vec![FieldError::new(
            "model_attributes_type",
            vec![Loc::from("body")],
            "Input should be a valid dictionary or object to extract fields from",
            body.clone(),
        )]));
    };
    let mut errors = Vec::new();
    let enabled = match map.get("enabled") {
        None => {
            errors.push(FieldError::new(
                "missing",
                loc("enabled"),
                "Field required",
                body.clone(),
            ));
            None
        }
        Some(value) => match lax_bool(value) {
            Ok(flag) => Some(flag),
            Err(error) => {
                errors.push(error);
                None
            }
        },
    };
    let idle = match map.get("idleThresholdSeconds") {
        None => {
            errors.push(FieldError::new(
                "missing",
                loc("idleThresholdSeconds"),
                "Field required",
                body.clone(),
            ));
            None
        }
        Some(value) => match lax_int_in_range(value, "idleThresholdSeconds", 60, 3600) {
            Ok(seconds) => Some(seconds),
            Err(error) => {
                errors.push(error);
                None
            }
        },
    };
    for (key, value) in map {
        if key != "enabled" && key != "idleThresholdSeconds" {
            errors.push(FieldError::new(
                "extra_forbidden",
                loc(key),
                "Extra inputs are not permitted",
                value.clone(),
            ));
        }
    }
    match (enabled, idle) {
        (Some(enabled), Some(seconds)) if errors.is_empty() => Ok(TrackingSettings {
            enabled,
            idle_threshold_seconds: seconds,
        }),
        _ => Err(invalid(errors)),
    }
}

/// pydantic v2 lax `bool`: JSON booleans, 0/1 (also 0.0/1.0), and the strings
/// t/true/y/yes/on/1 and f/false/n/no/off/0 in any case.
fn lax_bool(value: &Value) -> Result<bool, FieldError> {
    let parse_error = || {
        FieldError::new(
            "bool_parsing",
            loc("enabled"),
            "Input should be a valid boolean, unable to interpret input",
            value.clone(),
        )
    };
    match value {
        Value::Bool(flag) => Ok(*flag),
        Value::Number(number) => match number.as_f64() {
            Some(1.0) => Ok(true),
            Some(0.0) => Ok(false),
            _ => Err(parse_error()),
        },
        Value::String(text) => match text.trim().to_ascii_lowercase().as_str() {
            "1" | "t" | "true" | "y" | "yes" | "on" => Ok(true),
            "0" | "f" | "false" | "n" | "no" | "off" => Ok(false),
            _ => Err(parse_error()),
        },
        _ => Err(FieldError::new(
            "bool_type",
            loc("enabled"),
            "Input should be a valid boolean",
            value.clone(),
        )),
    }
}

/// pydantic v2 lax `int` with `ge`/`le`: JSON integers, integer-valued floats and numeric strings.
fn lax_int_in_range(value: &Value, field: &str, ge: i32, le: i32) -> Result<i32, FieldError> {
    let parsed: i64 = match value {
        Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                int
            } else if let Some(float) = number.as_f64().filter(|f| f.fract() == 0.0) {
                if float.abs() > 1e15 {
                    i64::MAX
                } else {
                    float as i64
                }
            } else {
                return Err(FieldError::new(
                    "int_from_float",
                    loc(field),
                    "Input should be a valid integer, got a number with a fractional part",
                    value.clone(),
                ));
            }
        }
        Value::String(text) => text.trim().parse::<i64>().map_err(|_| {
            FieldError::new(
                "int_parsing",
                loc(field),
                "Input should be a valid integer, unable to parse string as an integer",
                value.clone(),
            )
        })?,
        _ => {
            return Err(FieldError::new(
                "int_type",
                loc(field),
                "Input should be a valid integer",
                value.clone(),
            ));
        }
    };
    let mut ctx = Map::new();
    if parsed < i64::from(ge) {
        ctx.insert("ge".to_owned(), json!(ge));
        return Err(FieldError::new(
            "greater_than_equal",
            loc(field),
            format!("Input should be greater than or equal to {ge}"),
            value.clone(),
        )
        .with_ctx(ctx));
    }
    if parsed > i64::from(le) {
        ctx.insert("le".to_owned(), json!(le));
        return Err(FieldError::new(
            "less_than_equal",
            loc(field),
            format!("Input should be less than or equal to {le}"),
            value.clone(),
        )
        .with_ctx(ctx));
    }
    Ok(i32::try_from(parsed).unwrap_or(le))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn settings(enabled: bool, idle: i32) -> TrackingSettings {
        TrackingSettings {
            enabled,
            idle_threshold_seconds: idle,
        }
    }

    fn kinds(error: &ApiError) -> Vec<String> {
        error.body("")["error"]["details"]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|field| field["type"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn only_changed_fields_produce_events_with_the_legacy_shape() {
        let meta = RequestMeta {
            request_id: Some("rid".into()),
            ip: None,
            user_agent: Some("agent".into()),
        };
        let none = setting_changes(&settings(true, 300), &settings(true, 300), "u1", &meta);
        assert!(none.is_empty(), "nothing changed, nothing audited");

        let events = setting_changes(&settings(true, 300), &settings(false, 600), "u1", &meta);
        assert_eq!(events.len(), 2);
        let keys: Vec<&str> = events[0]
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
                "setting",
                "previous",
                "new",
                "requestId",
                "userAgent"
            ],
            "empty meta values (ip) are left out"
        );
        assert_eq!(events[0]["setting"], "activity.tracking_enabled");
        assert_eq!(
            (&events[0]["previous"], &events[0]["new"]),
            (&json!(true), &json!(false))
        );
        assert_eq!(events[1]["setting"], "activity.idle_threshold_seconds");
        assert_eq!(
            (&events[1]["previous"], &events[1]["new"]),
            (&json!(300), &json!(600))
        );
        assert_ne!(events[0]["eventId"], events[1]["eventId"]);
    }

    #[test]
    fn client_ip_trusts_only_the_last_forwarded_entry() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("6.6.6.6, 10.0.0.9 , 192.0.2.7"),
        );
        assert_eq!(
            client_ip(&headers, Some("172.20.0.2")).as_deref(),
            Some("192.0.2.7")
        );
        assert_eq!(
            client_ip(&HeaderMap::new(), Some("172.20.0.2")).as_deref(),
            Some("172.20.0.2")
        );
        assert_eq!(client_ip(&HeaderMap::new(), None), None);
    }

    #[test]
    fn settings_validation_matches_the_pydantic_model() {
        let ok = validate_settings(&Some(
            json!({"enabled": "yes", "idleThresholdSeconds": "120"}),
        ))
        .unwrap();
        assert_eq!((ok.enabled, ok.idle_threshold_seconds), (true, 120));
        let cases = [
            (json!({"enabled": true}), vec!["missing"]),
            (json!({"idleThresholdSeconds": 60}), vec!["missing"]),
            (
                json!({"enabled": true, "idleThresholdSeconds": 59}),
                vec!["greater_than_equal"],
            ),
            (
                json!({"enabled": true, "idleThresholdSeconds": 3601}),
                vec!["less_than_equal"],
            ),
            (
                json!({"enabled": "maybe", "idleThresholdSeconds": 60}),
                vec!["bool_parsing"],
            ),
            (
                json!({"enabled": [], "idleThresholdSeconds": 60}),
                vec!["bool_type"],
            ),
            (
                json!({"enabled": true, "idleThresholdSeconds": 60, "surprise": 1}),
                vec!["extra_forbidden"],
            ),
            (
                json!({"enabled": 5, "idleThresholdSeconds": "x"}),
                vec!["bool_parsing", "int_parsing"],
            ),
        ];
        for (body, expected) in cases {
            let error = validate_settings(&Some(body.clone())).unwrap_err();
            assert_eq!(error.status(), 422, "{body}");
            assert_eq!(kinds(&error), expected, "{body}");
        }
        assert_eq!(kinds(&validate_settings(&None).unwrap_err()), ["missing"]);
        assert_eq!(
            kinds(&validate_settings(&Some(json!([1]))).unwrap_err()),
            ["model_attributes_type"]
        );
    }

    #[test]
    fn org_admin_is_required() {
        let principal = |roles: &[&str]| Principal {
            user_id: Uuid::nil().to_string(),
            org_id: Uuid::nil().to_string(),
            roles: roles.iter().map(|role| (*role).to_owned()).collect(),
            username: "u".into(),
            session_id: None,
        };
        assert!(require_admin(&principal(&["org_admin"])).is_ok());
        let error = require_admin(&principal(&["member"])).unwrap_err();
        assert_eq!(error.status(), 403);
        assert_eq!(
            error.body("")["error"]["message"],
            "org_admin role required"
        );
    }

    #[test]
    fn python_truthiness_decides_rejection() {
        for falsy in [
            json!(null),
            json!(false),
            json!(0),
            json!(""),
            json!([]),
            json!({}),
        ] {
            assert!(!is_truthy(&falsy), "{falsy}");
        }
        for truthy in [
            json!(true),
            json!(1),
            json!("x"),
            json!([1]),
            json!({"a": 1}),
        ] {
            assert!(is_truthy(&truthy), "{truthy}");
        }
    }
}
