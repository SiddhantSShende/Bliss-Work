//! `routes/members.py` (+ the leave route of `routes/auth.py`): member administration and the org audit trail.
//!
//! * `GET /auth/members` (org_admin; includes suspended/removed members; optional `limit` 1..2000);
//! * `PATCH /auth/members/{id}/role`, `POST /auth/members/{id}/deactivate|reactivate`, `DELETE /auth/members/{id}` (CSRF-guarded; every
//!   decision is re-verified against the DATABASE by `members::*_tx`);
//! * `GET /auth/members/{id}/sessions`, `DELETE /auth/members/{id}/sessions/{family}` (admin view/revoke, 409 on yourself, owner protected);
//! * `GET /auth/audit` (keyset page over `audit_log`, newest first; `before` must be a uuid);
//! * `POST /auth/orgs/{org_id}/leave` (identity-wide step-up when any membership has MFA; counted against the identity lockout).
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use serde_json::{Value, json};
use sqlx::Row;

use crate::dbx;
use crate::error::{ApiErr, ApiResult, FieldIssue};
use crate::members::{self, MemberDto};
use crate::mfa::{self, StepErr, StepUpRequest};
use crate::rbac;
use crate::routes::auth::query_pairs;
use crate::security::{Authed, OrgAdmin, RequestCtx, enforce_origin};
use crate::service;
use crate::session_events::{device_label, ip_prefix, session_origins, session_revoked};
use crate::state::AppState;
use crate::validate::{Fields, parse_optional};

const SELF_ACTION: &str = "you cannot do this to your own account \u{2014} ask another admin";

pub async fn list_members(
    State(state): State<AppState>,
    OrgAdmin(p): OrgAdmin,
    uri: Uri,
) -> ApiResult<Json<Vec<MemberDto>>> {
    let pairs = query_pairs(&uri);
    let limit = match pairs.iter().find(|(k, _)| k == "limit") {
        None => None,
        Some((_, v)) => match v.trim().parse::<i64>() {
            Ok(n) if n < 1 => {
                return Err(ApiErr::validation(vec![FieldIssue::new(
                    "greater_than_equal",
                    &["query", "limit"],
                    "Input should be greater than or equal to 1",
                )]));
            }
            Ok(n) if n > 2000 => {
                return Err(ApiErr::validation(vec![FieldIssue::new(
                    "less_than_equal",
                    &["query", "limit"],
                    "Input should be less than or equal to 2000",
                )]));
            }
            Ok(n) => Some(n),
            Err(_) => {
                return Err(ApiErr::validation(vec![FieldIssue::new(
                    "int_parsing",
                    &["query", "limit"],
                    "Input should be a valid integer, unable to parse string as an integer",
                )]));
            }
        },
    };
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    let out = members::load_members_for_org(&state, &mut tx, &p.org_id, limit).await?;
    tx.commit().await?;
    Ok(Json(out))
}

pub async fn change_role(
    State(state): State<AppState>,
    headers: HeaderMap,
    ctx: RequestCtx,
    OrgAdmin(p): OrgAdmin,
    Path(user_id): Path<String>,
    body: Bytes,
) -> ApiResult<Json<MemberDto>> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    let mut f = Fields::parse(&body)?;
    let role = match f.raw("role").cloned() {
        None => {
            f.push(FieldIssue::body_missing("role"));
            None
        }
        Some(Value::String(r)) if r == "org_admin" || r == "member" => Some(r),
        Some(_) => {
            f.push(FieldIssue::new(
                "literal_error",
                &["body", "role"],
                "Input should be 'org_admin' or 'member'",
            ));
            None
        }
    };
    f.finish()?;
    let role = role.ok_or_else(ApiErr::internal)?;
    // Raw `str` path id handed to a uuid column in legacy (400 `invalid request`).
    dbx::parse_uuid(&user_id)?;
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    let member = members::change_role_tx(&state, &mut tx, &p, &user_id, &role, &ctx).await?;
    tx.commit().await?;
    tracing::info!(org_id = %p.org_id, actor_id = %p.user_id, user_id = %user_id, role = %role, "member_role_changed");
    Ok(Json(member))
}

async fn status_change(
    state: &AppState,
    headers: &HeaderMap,
    ctx: &RequestCtx,
    p: &crate::security::Principal,
    user_id: &str,
    new_status: &str,
    log: &'static str,
) -> ApiResult<Json<MemberDto>> {
    enforce_origin(headers, &state.settings.web_origin)?;
    dbx::parse_uuid(user_id)?;
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    let member = members::set_status_tx(state, &mut tx, p, user_id, new_status, ctx).await?;
    tx.commit().await?;
    tracing::info!(org_id = %p.org_id, user_id = %user_id, "{}", log);
    Ok(Json(member))
}

pub async fn deactivate_member(
    State(state): State<AppState>,
    headers: HeaderMap,
    ctx: RequestCtx,
    OrgAdmin(p): OrgAdmin,
    Path(user_id): Path<String>,
) -> ApiResult<Json<MemberDto>> {
    status_change(
        &state,
        &headers,
        &ctx,
        &p,
        &user_id,
        "suspended",
        "member_deactivated",
    )
    .await
}

pub async fn reactivate_member(
    State(state): State<AppState>,
    headers: HeaderMap,
    ctx: RequestCtx,
    OrgAdmin(p): OrgAdmin,
    Path(user_id): Path<String>,
) -> ApiResult<Json<MemberDto>> {
    status_change(
        &state,
        &headers,
        &ctx,
        &p,
        &user_id,
        "active",
        "member_reactivated",
    )
    .await
}

pub async fn remove_member(
    State(state): State<AppState>,
    headers: HeaderMap,
    ctx: RequestCtx,
    OrgAdmin(p): OrgAdmin,
    Path(user_id): Path<String>,
) -> ApiResult<Json<MemberDto>> {
    status_change(
        &state,
        &headers,
        &ctx,
        &p,
        &user_id,
        "removed",
        "member_removed",
    )
    .await
}

pub async fn list_member_sessions(
    State(state): State<AppState>,
    OrgAdmin(p): OrgAdmin,
    Path(user_id): Path<String>,
) -> ApiResult<Json<Vec<Value>>> {
    dbx::parse_uuid(&user_id)?;
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    members::load_member(&state, &mut tx, &p.org_id, &user_id).await?;
    let families = service::list_active_sessions(&mut tx, &user_id).await?;
    let ids: Vec<String> = families.iter().map(|f| f.family_id.clone()).collect();
    let origins = session_origins(&mut tx, &p.org_id, &ids).await?;
    tx.commit().await?;
    Ok(Json(
        families
            .iter()
            .map(|f| {
                let (ip, ua) = origins.get(&f.family_id).cloned().unwrap_or((None, None));
                json!({"id": f.family_id, "createdAt": f.created_at, "lastSeenAt": f.last_seen_at, "device": device_label(ua.as_deref()), "approxLocation": ip_prefix(ip.as_deref())})
            })
            .collect(),
    ))
}

pub async fn revoke_member_session(
    State(state): State<AppState>,
    headers: HeaderMap,
    ctx: RequestCtx,
    OrgAdmin(p): OrgAdmin,
    Path((user_id, family_id)): Path<(String, String)>,
) -> ApiResult<StatusCode> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    if user_id == p.user_id {
        return Err(ApiErr::conflict(SELF_ACTION));
    }
    dbx::parse_uuid(&user_id)?;
    dbx::parse_uuid(&family_id)?;
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    members::require_live_admin(&mut tx, &p).await?;
    if members::get_owner_id(&mut tx, &p.org_id).await?.as_deref() == Some(user_id.as_str()) {
        return Err(rbac::insufficient_role(
            "the organization owner's sessions can only be ended by the owner",
        ));
    }
    members::load_member(&state, &mut tx, &p.org_id, &user_id).await?;
    let revoked = service::revoke_family_by_id(&mut tx, &user_id, &family_id).await?;
    if revoked {
        session_revoked(
            &mut tx, &p.org_id, &user_id, &family_id, &p.user_id, "admin", &ctx,
        )
        .await?;
    }
    tx.commit().await?;
    if !revoked {
        return Err(ApiErr::not_found("session not found"));
    }
    tracing::info!(org_id = %p.org_id, actor_id = %p.user_id, user_id = %user_id, family_id = %family_id, by = "admin", "session_revoked");
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_audit(
    State(state): State<AppState>,
    OrgAdmin(p): OrgAdmin,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    let pairs = query_pairs(&uri);
    let get = |n: &str| pairs.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone());
    let mut errors = Vec::new();
    let max_len = |name: &str, v: &Option<String>, errors: &mut Vec<FieldIssue>| {
        if v.as_ref().is_some_and(|s| s.chars().count() > 64) {
            errors.push(FieldIssue::new(
                "string_too_long",
                &["query", name],
                "String should have at most 64 characters",
            ));
        }
    };
    let (before, action, target) = (get("before"), get("action"), get("targetId"));
    max_len("before", &before, &mut errors);
    max_len("action", &action, &mut errors);
    max_len("targetId", &target, &mut errors);
    let limit = match get("limit") {
        None => 50,
        Some(v) => match v.trim().parse::<i64>() {
            Ok(n) if (1..=200).contains(&n) => n,
            Ok(n) if n < 1 => {
                errors.push(FieldIssue::new(
                    "greater_than_equal",
                    &["query", "limit"],
                    "Input should be greater than or equal to 1",
                ));
                50
            }
            Ok(_) => {
                errors.push(FieldIssue::new(
                    "less_than_equal",
                    &["query", "limit"],
                    "Input should be less than or equal to 200",
                ));
                50
            }
            Err(_) => {
                errors.push(FieldIssue::new(
                    "int_parsing",
                    &["query", "limit"],
                    "Input should be a valid integer, unable to parse string as an integer",
                ));
                50
            }
        },
    };
    if !errors.is_empty() {
        return Err(ApiErr::validation(errors));
    }
    let before = match before {
        Some(b) => Some(
            uuid::Uuid::parse_str(&b)
                .map_err(|_| ApiErr::bad_request("before must be a valid uuid"))?
                .hyphenated()
                .to_string(),
        ),
        None => None,
    };
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    let sql = format!(
        "SELECT id::text AS id, actor_id::text AS actor_id, action, target, meta::text AS meta, {} AS at FROM audit_log \
         WHERE org_id = $1::uuid AND ($2::uuid IS NULL OR id < $2::uuid) AND ($3::text IS NULL OR action = $3::text) AND ($4::text IS NULL OR target = $4::text) \
         ORDER BY id DESC LIMIT $5",
        dbx::iso_z("at")
    );
    let rows = sqlx::query(&sql)
        .bind(&p.org_id)
        .bind(before)
        .bind(action)
        .bind(target)
        .bind(limit + 1)
        .fetch_all(tx.conn())
        .await?;
    tx.commit().await?;
    let page = &rows[..rows.len().min(limit as usize)];
    let mut entries = Vec::new();
    for r in page {
        let meta: Option<String> = r.try_get("meta")?;
        entries.push(json!({
            "id": r.try_get::<String, _>("id")?,
            "actorId": r.try_get::<Option<String>, _>("actor_id")?,
            "action": r.try_get::<String, _>("action")?,
            "target": r.try_get::<Option<String>, _>("target")?,
            "meta": meta.and_then(|m| serde_json::from_str::<Value>(&m).ok()),
            "at": r.try_get::<String, _>("at")?,
        }));
    }
    let next = if rows.len() as i64 > limit {
        page.last()
            .map(|r| r.try_get::<String, _>("id"))
            .transpose()?
    } else {
        None
    };
    Ok(Json(json!({"entries": entries, "nextCursor": next})))
}

/// `MfaStepUpRequest | None` for leave: absent/empty body -> `None`.
fn optional_step_up(body: &Bytes) -> ApiResult<Option<StepUpRequest>> {
    let Some(object) = parse_optional(body)? else {
        return Ok(None);
    };
    let mut f = Fields::from_object(object);
    let password = f.str_req("password", 1, 256);
    let totp = f.str_opt("totpCode", 6, 10);
    let backup = f.str_opt("backupCode", 1, 32);
    f.finish()?;
    Ok(password.map(|password| StepUpRequest {
        password,
        totp_code: totp,
        backup_code: backup,
    }))
}

pub async fn leave_org(
    State(state): State<AppState>,
    headers: HeaderMap,
    ctx: RequestCtx,
    Authed(p): Authed,
    Path(org_id): Path<String>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    let step_up = optional_step_up(&body)?;
    let outcome: Result<String, StepErr> = async {
        let mut tx = dbx::begin_bypass(&state.db).await?;
        let Some(iid) = service::identity_id_for_user(&mut tx, &p.user_id).await? else {
            return Err(ApiErr::forbidden("cannot leave organizations").into());
        };
        mfa::require_identity_step_up(&state, &mut tx, &iid, step_up.as_ref()).await?;
        dbx::parse_uuid(&org_id)?;
        let left = members::leave_org_tx(&state, &mut tx, &iid, &org_id, &ctx).await?;
        tx.commit().await.map_err(ApiErr::from)?;
        Ok(left)
    }
    .await;
    match outcome {
        Ok(left) => {
            tracing::info!(user_id = %left, org_id = %org_id, "org_left");
            Ok(StatusCode::NO_CONTENT)
        }
        Err(e) => Err(e.resolve(&state).await),
    }
}
