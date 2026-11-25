//! `/internal/*` service-to-service endpoints (`routes/internal.py`, `internal_file_audit.py`, `internal_setting_audit.py`).
//! No JWT: the shared secret in `X-Internal-Token` (`AUTH_INTERNAL_TOKEN`, auth-svc's OWN secret) is checked in constant time and FAILS CLOSED
//! (an unset secret rejects every caller); the answer is 401 `bad internal token`, and for the audit POSTs it is checked BEFORE the body is
//! validated, so an unauthenticated caller learns nothing about the schema.
//!
//! * `GET /internal/users/{id}` (bypass scope; the DTO email is decrypted: email-worker's offline relay) / `GET /internal/audit/verify/{org}` /
//!   `POST /internal/keys/rotate/{org}` (DEK rotation; `{"orgId","oldVersion","newVersion"}`) /
//!   `POST /internal/users/reproject/{org}` (re-emit `user.created` for up to 5000 ACTIVE members; fresh eventIds) /
//!   `GET /internal/v1/orgs/{org}/admins` (`{"adminUserIds": sorted}`, ids only) /
//!   `GET /internal/outbox-events/{id}` (the ONLY way a secret URL leaves auth-svc: full stored payload, `Cache-Control: no-store`; 404 for
//!   a non-secret type, an unknown id or an already-redacted row).
//! * `POST /internal/audit/file-events` (telemetry-svc -> hash chain; idempotent on `meta.eventId`; actors who are not members are rejected;
//!   `reportedBy: client`) and `POST /internal/audit/org-setting-events` (admin-only actors; `reportedBy: telemetry-svc`).
//!
//! * `GET /internal/v1/orgs/{org}/entitlement` (messaging-svc's external-mail worker): `{"orgId","plan","suspended","subscriptionType","access"}`; 404 `unknown org`.
//!
//! Not ported yet: `/internal/v1/admin/exemptions/check` (`admin/internal.py`, part of the admin panel).
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};
use sqlx::Row;

use crate::audit::{context_meta, verify_audit_chain, write_audit};
use crate::dbx;
use crate::error::{ApiErr, ApiResult, FieldIssue};
use crate::events::{SECRET_EVENT_TYPES, TOPIC_AUTH, build_event, enqueue_event};
use crate::members::active_admin_ids;
use crate::service;
use crate::state::AppState;

const REPROJECT_MAX: i64 = 5000;
const SECRET_FIELDS: [&str; 5] = [
    "resetUrl",
    "verifyUrl",
    "inviteUrl",
    "ownerEmail",
    "recipientEmail",
];

fn require_internal_token(state: &AppState, headers: &HeaderMap) -> ApiResult<()> {
    let provided = headers
        .get(bliss_internal_auth::HEADER)
        .and_then(|v| v.to_str().ok());
    if bliss_internal_auth::matches(provided, &state.settings.internal_token) {
        Ok(())
    } else {
        Err(ApiErr::unauthorized("bad internal token"))
    }
}

pub async fn internal_get_user(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(user_id): Path<String>,
) -> ApiResult<Json<service::UserDto>> {
    require_internal_token(&state, &headers)?;
    dbx::parse_uuid(&user_id)?;
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let dto = service::user_dto(&state, &mut tx, &user_id, false).await?;
    tx.commit().await?;
    dto.map(Json)
        .ok_or_else(|| ApiErr::not_found("user not found"))
}

pub async fn verify_audit(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(org_id): Path<String>,
) -> ApiResult<Json<Value>> {
    require_internal_token(&state, &headers)?;
    let org = dbx::parse_uuid(&org_id)?;
    let mut tx = dbx::begin_org(&state.db, org).await?;
    let report = verify_audit_chain(&mut tx, &org_id).await?;
    tx.commit().await?;
    Ok(Json(report.to_json()))
}

pub async fn rotate_org_dek(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(org_id): Path<String>,
) -> ApiResult<Json<Value>> {
    require_internal_token(&state, &headers)?;
    let org = dbx::parse_uuid(&org_id)?;
    let mut tx = dbx::begin_org(&state.db, org).await?;
    let (old_version, new_version) = state.cryptor.rotate_dek(&mut tx, &org_id).await?;
    tx.commit().await?;
    Ok(Json(
        json!({"orgId": org_id, "oldVersion": old_version, "newVersion": new_version}),
    ))
}

pub async fn reproject_org_users(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(org_id): Path<String>,
) -> ApiResult<Json<Value>> {
    require_internal_token(&state, &headers)?;
    let org = dbx::parse_uuid(&org_id)?;
    let mut tx = dbx::begin_org(&state.db, org).await?;
    let members =
        service::user_dtos_for_org(&state, &mut tx, &org_id, false, REPROJECT_MAX, 0, "").await?;
    let mut emitted: i64 = 0;
    for dto in &members {
        let event = build_event(
            "user.created",
            &org_id,
            vec![
                ("userId", json!(dto.id)),
                ("username", json!(dto.username)),
                ("displayName", json!(dto.display_name)),
                ("email", json!(dto.email)),
            ],
        );
        enqueue_event(&mut tx, TOPIC_AUTH, &dto.id, &event).await?;
        emitted += 1;
    }
    tx.commit().await?;
    Ok(Json(
        json!({"orgId": org_id, "emitted": emitted, "truncated": emitted == REPROJECT_MAX}),
    ))
}

pub async fn internal_org_admins(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(org_id): Path<String>,
) -> ApiResult<Json<Value>> {
    require_internal_token(&state, &headers)?;
    let org = dbx::parse_uuid(&org_id)?;
    let mut tx = dbx::begin_org(&state.db, org).await?;
    let ids = active_admin_ids(&mut tx, &org_id).await?;
    tx.commit().await?;
    Ok(Json(
        json!({"adminUserIds": ids.into_iter().collect::<Vec<_>>()}),
    ))
}

/// The body of `GET /internal/v1/orgs/{org}/entitlement` (legacy key order). `plan` is the retired `orgs.plan` label (`"free"` when empty);
/// `suspended` is read from the same states the Redis suspension flag is derived from (`authz_publish::SUSPENDED_STATES`).
pub fn entitlement_body(
    org_id: &str,
    plan: Option<&str>,
    subscription_status: Option<&str>,
    subscription_type: &str,
    access: bool,
) -> Value {
    json!({
        "orgId": org_id,
        "plan": plan.filter(|p| !p.is_empty()).unwrap_or("free"),
        "suspended": crate::authz_publish::SUSPENDED_STATES.contains(&subscription_status.unwrap_or("")),
        "subscriptionType": subscription_type,
        "access": access,
    })
}

/// The org's CURRENT plan and whether its subscription has lapsed into suspension. Built for messaging-svc's external-mail worker, which has no JWT:
/// a background sync must decide on its own whether the org is still entitled to the mailbox types the member connected. Ids and two enums only, no
/// names, no PII. 404 `unknown org` so the caller can tell "gone" from "free". `subscriptionType` (`TRIAL | PAID | COMPLIMENTARY`) and `access` come
/// from the billing entitlement (the source of truth; `orgs.plan` is retired): messaging-svc caps meeting length from these two. Additive keys.
pub async fn internal_org_entitlement(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(org_id): Path<String>,
) -> ApiResult<Json<Value>> {
    require_internal_token(&state, &headers)?;
    let org = dbx::parse_uuid(&org_id)?;
    let mut tx = dbx::begin_org(&state.db, org).await?;
    let row = sqlx::query(
        "SELECT o.plan, s.subscription_status FROM orgs o LEFT JOIN organization_subscriptions s ON s.org_id = o.id WHERE o.id = $1::uuid",
    )
    .bind(&org_id)
    .fetch_optional(tx.conn())
    .await?;
    let Some(row) = row else {
        return Err(ApiErr::not_found("unknown org"));
    };
    let plan: Option<String> = row.try_get("plan")?;
    let status: Option<String> = row.try_get("subscription_status")?;
    let ent = crate::billing::get_entitlement(
        &mut tx,
        &org_id,
        &crate::billing::Policy::from_settings(&state.settings),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(entitlement_body(
        &org_id,
        plan.as_deref(),
        status.as_deref(),
        ent.subscription_type(),
        ent.access,
    )))
}

pub async fn internal_outbox_event(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(outbox_id): Path<String>,
) -> ApiResult<Response> {
    require_internal_token(&state, &headers)?;
    let id = dbx::parse_uuid(&outbox_id)?;
    let mut tx = dbx::begin_worker(&state.db).await?;
    let types: Vec<String> = SECRET_EVENT_TYPES.iter().map(|s| (*s).to_owned()).collect();
    let payload: Option<String> = sqlx::query_scalar(
        "SELECT payload::text FROM outbox WHERE id = $1 AND payload ->> 'type' = ANY($2)",
    )
    .bind(id)
    .bind(types)
    .fetch_optional(tx.conn())
    .await?;
    tx.commit().await?;
    let not_found = || ApiErr::not_found("not found");
    let payload: Value =
        serde_json::from_str(&payload.ok_or_else(not_found)?).map_err(|_| ApiErr::internal())?;
    let has_secret = payload
        .as_object()
        .is_some_and(|o| SECRET_FIELDS.iter().any(|f| o.contains_key(*f)));
    if !has_secret {
        return Err(not_found());
    }
    let mut response = Json(payload).into_response();
    response
        .headers_mut()
        .insert("cache-control", HeaderValue::from_static("no-store"));
    Ok(response)
}

// ── audit ingestion ──────────────────────────────────────────────────────────

fn bounded(
    object: &Map<String, Value>,
    key: &str,
    max: usize,
    loc: &[Value],
    errors: &mut Vec<FieldIssue>,
) -> Option<String> {
    let at = |k: &str| {
        let mut l = loc.to_vec();
        l.push(Value::from(k));
        l
    };
    match object.get(key) {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.chars().count() <= max => Some(s.clone()),
        Some(Value::String(_)) => {
            errors.push(FieldIssue::at(
                "string_too_long",
                at(key),
                format!("String should have at most {max} characters"),
            ));
            None
        }
        Some(_) => {
            errors.push(FieldIssue::at(
                "string_type",
                at(key),
                "Input should be a valid string",
            ));
            None
        }
    }
}

fn required_uuid(
    object: &Map<String, Value>,
    key: &str,
    loc: &[Value],
    errors: &mut Vec<FieldIssue>,
) -> Option<String> {
    let mut l = loc.to_vec();
    l.push(Value::from(key));
    match object.get(key) {
        None => {
            errors.push(FieldIssue::at("missing", l, "Field required"));
            None
        }
        Some(Value::String(s)) => match uuid::Uuid::parse_str(s) {
            Ok(u) => Some(u.hyphenated().to_string()),
            Err(_) => {
                errors.push(FieldIssue::at(
                    "uuid_parsing",
                    l,
                    "Input should be a valid UUID, unable to parse string as a UUID",
                ));
                None
            }
        },
        Some(_) => {
            errors.push(FieldIssue::at(
                "uuid_type",
                l,
                "UUID input should be a string, bytes or UUID object",
            ));
            None
        }
    }
}

fn batch_events(
    object: &Map<String, Value>,
    max: usize,
    errors: &mut Vec<FieldIssue>,
) -> Vec<Map<String, Value>> {
    let loc = vec![Value::from("body"), Value::from("events")];
    match object.get("events") {
        None => {
            errors.push(FieldIssue::at("missing", loc, "Field required"));
            Vec::new()
        }
        Some(Value::Array(a)) if (1..=max).contains(&a.len()) => a
            .iter()
            .map(|e| e.as_object().cloned().unwrap_or_default())
            .collect(),
        Some(Value::Array(a)) if a.is_empty() => {
            errors.push(FieldIssue::at(
                "too_short",
                loc,
                "List should have at least 1 item after validation, not 0",
            ));
            Vec::new()
        }
        Some(Value::Array(a)) => {
            errors.push(FieldIssue::at(
                "too_long",
                loc,
                format!(
                    "List should have at most {max} items after validation, not {}",
                    a.len()
                ),
            ));
            Vec::new()
        }
        Some(_) => {
            errors.push(FieldIssue::at(
                "list_type",
                loc,
                "Input should be a valid list",
            ));
            Vec::new()
        }
    }
}

async fn audit_lock(tx: &mut bliss_db::Tx, org_id: &str) -> ApiResult<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
        .bind(format!("audit:{org_id}"))
        .execute(tx.conn())
        .await?;
    Ok(())
}

pub async fn record_file_events(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    require_internal_token(&state, &headers)?;
    let Some(root) = crate::validate::parse_optional(&body)? else {
        return Err(ApiErr::validation(vec![FieldIssue::new(
            "missing",
            &["body"],
            "Field required",
        )]));
    };
    let mut errors = Vec::new();
    let org_id = required_uuid(&root, "orgId", &[Value::from("body")], &mut errors);
    let raw_events = batch_events(&root, 100, &mut errors);
    struct Ev {
        id: String,
        actor: String,
        action: String,
        meta: Value,
    }
    let mut events: Vec<Ev> = Vec::new();
    for (i, e) in raw_events.iter().enumerate() {
        let loc = vec![
            Value::from("body"),
            Value::from("events"),
            Value::from(i as u64),
        ];
        let id = required_uuid(e, "eventId", &loc, &mut errors);
        let actor = required_uuid(e, "actorId", &loc, &mut errors);
        let action = match e.get("action").and_then(Value::as_str) {
            Some(a @ ("file.opened" | "file.downloaded")) => Some(a.to_owned()),
            Some(_) | None => {
                let mut l = loc.clone();
                l.push(Value::from("action"));
                errors.push(FieldIssue::at(
                    "literal_error",
                    l,
                    "Input should be 'file.opened' or 'file.downloaded'",
                ));
                None
            }
        };
        let occurred = bounded(e, "occurredAt", 40, &loc, &mut errors);
        let platform = bounded(e, "platform", 16, &loc, &mut errors);
        let file_id = bounded(e, "fileId", 128, &loc, &mut errors);
        let file_name = bounded(e, "fileName", 255, &loc, &mut errors);
        let context_kind = match e.get("contextKind") {
            None | Some(Value::Null) => None,
            Some(Value::String(k)) if k == "direct" || k == "channel" => Some(k.clone()),
            Some(_) => {
                let mut l = loc.clone();
                l.push(Value::from("contextKind"));
                errors.push(FieldIssue::at(
                    "literal_error",
                    l,
                    "Input should be 'direct' or 'channel'",
                ));
                None
            }
        };
        let context_id = bounded(e, "contextId", 128, &loc, &mut errors);
        let context_name = bounded(e, "contextName", 255, &loc, &mut errors);
        let activity = bounded(e, "activitySessionId", 36, &loc, &mut errors);
        let session = bounded(e, "sessionId", 64, &loc, &mut errors);
        let ip = bounded(e, "ip", 64, &loc, &mut errors);
        let ua = bounded(e, "userAgent", 512, &loc, &mut errors);
        let request_id = bounded(e, "requestId", 128, &loc, &mut errors);
        if let (Some(id), Some(actor), Some(action)) = (id, actor, action) {
            let extras: Vec<(&str, Value)> = vec![
                ("eventId", json!(id)),
                ("reportedBy", json!("client")),
                ("occurredAt", json!(occurred)),
                ("platform", json!(platform)),
                ("fileId", json!(file_id)),
                ("filename", json!(file_name)),
                ("contextKind", json!(context_kind)),
                ("contextId", json!(context_id)),
                ("contextName", json!(context_name)),
                ("activitySessionId", json!(activity)),
            ]
            .into_iter()
            .filter(|(_, v)| !v.is_null())
            .collect();
            let meta = context_meta(
                session.as_deref(),
                ip.as_deref(),
                ua.as_deref(),
                request_id.as_deref(),
                extras,
            );
            events.push(Ev {
                id,
                actor,
                action,
                meta,
            });
        }
    }
    if !errors.is_empty() {
        return Err(ApiErr::validation(errors));
    }
    let org_id = org_id.ok_or_else(ApiErr::internal)?;
    let mut tx = dbx::begin_org_str(&state.db, &org_id).await?;
    audit_lock(&mut tx, &org_id).await?;
    let mut actors: Vec<String> = events.iter().map(|e| e.actor.clone()).collect();
    actors.sort();
    actors.dedup();
    let members: Vec<String> = sqlx::query_scalar(
        "SELECT id::text FROM users WHERE org_id = $1::uuid AND id = ANY($2::text[]::uuid[])",
    )
    .bind(&org_id)
    .bind(&actors)
    .fetch_all(tx.conn())
    .await?;
    let (mut written, mut duplicates, mut rejected) = (0, 0, 0);
    for ev in &events {
        if !members.contains(&ev.actor) {
            rejected += 1;
            continue;
        }
        let seen = sqlx::query_scalar::<_, i32>("SELECT 1 FROM audit_log WHERE org_id = $1::uuid AND meta ->> 'eventId' = $2 AND action IN ('file.opened', 'file.downloaded')")
            .bind(&org_id)
            .bind(&ev.id)
            .fetch_optional(tx.conn())
            .await?;
        if seen.is_some() {
            duplicates += 1;
            continue;
        }
        write_audit(
            &mut tx,
            &org_id,
            Some(&ev.actor),
            &ev.action,
            Some(&ev.actor),
            Some(&ev.meta),
        )
        .await?;
        written += 1;
    }
    tx.commit().await?;
    Ok(Json(
        json!({"written": written, "duplicates": duplicates, "rejected": rejected}),
    ))
}

const SETTING_ACTIONS: [(&str, &str); 2] = [
    ("activity.tracking_enabled", "org.activity_tracking_changed"),
    (
        "activity.idle_threshold_seconds",
        "org.activity_idle_threshold_changed",
    ),
];

pub async fn record_org_setting_events(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    require_internal_token(&state, &headers)?;
    let Some(root) = crate::validate::parse_optional(&body)? else {
        return Err(ApiErr::validation(vec![FieldIssue::new(
            "missing",
            &["body"],
            "Field required",
        )]));
    };
    let mut errors = Vec::new();
    for key in root.keys() {
        if key != "orgId" && key != "events" {
            errors.push(FieldIssue::new(
                "extra_forbidden",
                &["body", key.as_str()],
                "Extra inputs are not permitted",
            ));
        }
    }
    let org_id = required_uuid(&root, "orgId", &[Value::from("body")], &mut errors);
    let raw_events = batch_events(&root, 10, &mut errors);
    struct Ev {
        id: String,
        actor: String,
        action: &'static str,
        meta: Value,
    }
    let mut events: Vec<Ev> = Vec::new();
    for (i, e) in raw_events.iter().enumerate() {
        let loc = vec![
            Value::from("body"),
            Value::from("events"),
            Value::from(i as u64),
        ];
        for key in e.keys() {
            if ![
                "eventId",
                "actorId",
                "setting",
                "previous",
                "new",
                "requestId",
                "ip",
                "userAgent",
            ]
            .contains(&key.as_str())
            {
                let mut l = loc.clone();
                l.push(Value::from(key.as_str()));
                errors.push(FieldIssue::at(
                    "extra_forbidden",
                    l,
                    "Extra inputs are not permitted",
                ));
            }
        }
        let id = required_uuid(e, "eventId", &loc, &mut errors);
        let actor = required_uuid(e, "actorId", &loc, &mut errors);
        let setting = e
            .get("setting")
            .and_then(Value::as_str)
            .and_then(|s| SETTING_ACTIONS.iter().find(|(k, _)| *k == s).copied());
        if setting.is_none() {
            let mut l = loc.clone();
            l.push(Value::from("setting"));
            errors.push(FieldIssue::at(
                "literal_error",
                l,
                "Input should be 'activity.tracking_enabled' or 'activity.idle_threshold_seconds'",
            ));
        }
        // StrictBool | StrictInt for `previous` and `new`.
        let mut strict = |key: &str| -> Option<Value> {
            match e.get(key) {
                Some(v @ Value::Bool(_)) => Some(v.clone()),
                Some(Value::Number(n)) if n.is_i64() || n.is_u64() => {
                    Some(Value::Number(n.clone()))
                }
                None => {
                    let mut l = loc.clone();
                    l.push(Value::from(key));
                    errors.push(FieldIssue::at("missing", l, "Field required"));
                    None
                }
                Some(_) => {
                    let mut l = loc.clone();
                    l.push(Value::from(key));
                    errors.push(FieldIssue::at(
                        "int_type",
                        l,
                        "Input should be a valid integer",
                    ));
                    None
                }
            }
        };
        let previous = strict("previous");
        let new = strict("new");
        let request_id = bounded(e, "requestId", 64, &loc, &mut errors);
        let ip = bounded(e, "ip", 64, &loc, &mut errors);
        let ua = bounded(e, "userAgent", 256, &loc, &mut errors);
        if let (Some(id), Some(actor), Some((setting, action)), Some(previous), Some(new)) =
            (id, actor, setting, previous, new)
        {
            let mut meta = Map::new();
            meta.insert("setting".into(), json!(setting));
            meta.insert("previous".into(), previous);
            meta.insert("new".into(), new);
            meta.insert("eventId".into(), json!(id));
            meta.insert("reportedBy".into(), json!("telemetry-svc"));
            for (k, v) in [("requestId", request_id), ("ip", ip), ("userAgent", ua)] {
                if let Some(v) = v {
                    meta.insert(k.to_owned(), json!(v));
                }
            }
            events.push(Ev {
                id,
                actor,
                action,
                meta: Value::Object(meta),
            });
        }
    }
    if !errors.is_empty() {
        return Err(ApiErr::validation(errors));
    }
    let org_id = org_id.ok_or_else(ApiErr::internal)?;
    let mut tx = dbx::begin_org_str(&state.db, &org_id).await?;
    audit_lock(&mut tx, &org_id).await?;
    let mut admins: std::collections::HashMap<String, bool> = std::collections::HashMap::new();
    let (mut written, mut duplicates, mut rejected) = (0, 0, 0);
    let all_actions: Vec<String> = SETTING_ACTIONS
        .iter()
        .map(|(_, a)| (*a).to_owned())
        .collect();
    for ev in &events {
        if !admins.contains_key(&ev.actor) {
            let member = sqlx::query_scalar::<_, i32>(
                "SELECT 1 FROM users WHERE org_id = $1::uuid AND id = $2::uuid",
            )
            .bind(&org_id)
            .bind(&ev.actor)
            .fetch_optional(tx.conn())
            .await?;
            let is_admin = member.is_some()
                && service::roles_for_user(&mut tx, &ev.actor)
                    .await?
                    .iter()
                    .any(|r| r == "org_admin");
            admins.insert(ev.actor.clone(), is_admin);
        }
        if !admins.get(&ev.actor).copied().unwrap_or(false) {
            rejected += 1;
            continue;
        }
        let seen = sqlx::query_scalar::<_, i32>("SELECT 1 FROM audit_log WHERE org_id = $1::uuid AND action = ANY($2::text[]) AND meta ->> 'eventId' = $3")
            .bind(&org_id)
            .bind(&all_actions)
            .bind(&ev.id)
            .fetch_optional(tx.conn())
            .await?;
        if seen.is_some() {
            duplicates += 1;
            continue;
        }
        write_audit(
            &mut tx,
            &org_id,
            Some(&ev.actor),
            ev.action,
            Some(&org_id),
            Some(&ev.meta),
        )
        .await?;
        written += 1;
    }
    tx.commit().await?;
    Ok(Json(
        json!({"written": written, "duplicates": duplicates, "rejected": rejected}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authz_publish::SUSPENDED_STATES;

    #[test]
    fn reports_plan_and_not_suspended() {
        assert_eq!(
            entitlement_body(
                "org-1",
                Some("enterprise"),
                Some("PAID_ACTIVE"),
                "TRIAL",
                true
            ),
            json!({"orgId": "org-1", "plan": "enterprise", "suspended": false, "subscriptionType": "TRIAL", "access": true})
        );
    }

    #[test]
    fn every_suspension_state_reads_as_suspended() {
        for state in SUSPENDED_STATES {
            assert_eq!(
                entitlement_body("org-1", Some("enterprise"), Some(state), "TRIAL", true)["suspended"],
                true,
                "{state}"
            );
        }
        for state in [
            "ACTIVE",
            "TRIAL_ACTIVE",
            "TRIAL_EXPIRED",
            "CANCELLED",
            "PAST_DUE",
        ] {
            assert_eq!(
                entitlement_body("org-1", None, Some(state), "PAID", true)["suspended"],
                false
            );
        }
    }

    #[test]
    fn missing_plan_and_missing_subscription_default_safely() {
        assert_eq!(
            entitlement_body("org-1", None, None, "TRIAL", true),
            json!({"orgId": "org-1", "plan": "free", "suspended": false, "subscriptionType": "TRIAL", "access": true})
        );
        assert_eq!(
            entitlement_body("org-1", Some(""), None, "TRIAL", true)["plan"],
            "free"
        );
    }

    #[test]
    fn reports_the_billing_entitlement_not_the_retired_plan_label() {
        for (sub_type, access) in [
            ("PAID", true),
            ("COMPLIMENTARY", true),
            ("TRIAL", true),
            ("PAID", false),
        ] {
            let out = entitlement_body("org-1", Some("free"), Some("ACTIVE"), sub_type, access);
            assert_eq!(out["plan"], "free");
            assert_eq!(out["subscriptionType"], sub_type);
            assert_eq!(out["access"], access);
        }
        assert_eq!(
            entitlement_body("o", None, None, "TRIAL", true)
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect::<Vec<_>>(),
            ["orgId", "plan", "suspended", "subscriptionType", "access"]
        );
    }
}
