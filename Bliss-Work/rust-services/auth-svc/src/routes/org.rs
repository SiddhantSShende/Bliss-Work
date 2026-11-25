//! `routes/org_lifecycle.py` + `org_delete_notices.py`: org read, deletion request / cancel, MFA policy.
//!
//! * `GET /auth/org` (org_admin): `{id, name, slug, deleteRequestedAt, purgeAfter, deletedAt, ownerUserId}` (`iso_z`).
//! * `POST /auth/org/delete` (CSRF-guarded): Owner only (live check under the org-admins lock); the slug must be typed exactly (400);
//!   idempotent when already scheduled; schedules `purge_after = now + ORG_DELETE_GRACE_DAYS`, revokes every non-Owner refresh token of the org and
//!   bumps their authorization versions, queues `org.delete_requested` (Owner email and name for the notice; stripped before Kafka), audits it.
//!   The actual purge is the scheduled job (NOT ported yet: `jobs/purge_orgs.py`).
//! * `POST /auth/org/delete/cancel`: the Owner may cancel during the grace period (idempotent when nothing is scheduled).
//! * Owner-governance DENIALS (`OWNER_REQUIRED`, `INSUFFICIENT_ROLE_PERMISSIONS`) on delete/cancel are audited (`org.delete_denied`,
//!   `org.delete_cancel_denied`) in their own transaction with the token roles.
//! * `GET|POST /auth/org/mfa`: the "require MFA for admins" policy with a grace period (`MFA_GRACE_PERIOD_DAYS`), audit `org.mfa_policy_changed`.
//! * [`owner_notice_fields`] and [`warn_expiring`] build the Owner-notice payloads (7-day outbox TTL for the address).
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use bliss_db::Tx;
use serde_json::{Value, json};
use sqlx::Row;

use crate::audit::{context_meta, write_audit};
use crate::dbx;
use crate::error::{ApiErr, ApiResult, FieldIssue};
use crate::events::{TOPIC_AUTH, build_event, enqueue_event};
use crate::members::{require_live_admin, require_live_owner};
use crate::rbac::{INSUFFICIENT_ROLE_PERMISSIONS, OWNER_REQUIRED};
use crate::security::{Authed, OrgAdmin, Principal, RequestCtx, enforce_origin};
use crate::service;
use crate::state::AppState;
use crate::validate::Fields;

pub const WARN_WINDOW_SECONDS: i64 = 48 * 3600;

async fn load(tx: &mut Tx, org_id: &str) -> ApiResult<Value> {
    let sql = format!(
        "SELECT id::text AS id, name, slug, {} AS requested, {} AS purge_after, {} AS deleted_at, owner_user_id::text AS owner FROM orgs WHERE id = $1::uuid",
        dbx::iso_z("delete_requested_at"),
        dbx::iso_z("purge_after"),
        dbx::iso_z("deleted_at")
    );
    let row = sqlx::query(&sql)
        .bind(org_id)
        .fetch_optional(tx.conn())
        .await?;
    let row = row.ok_or_else(|| ApiErr::not_found("organization not found"))?;
    Ok(json!({
        "id": row.try_get::<String, _>("id")?,
        "name": row.try_get::<String, _>("name")?,
        "slug": row.try_get::<Option<String>, _>("slug")?,
        "deleteRequestedAt": row.try_get::<Option<String>, _>("requested")?,
        "purgeAfter": row.try_get::<Option<String>, _>("purge_after")?,
        "deletedAt": row.try_get::<Option<String>, _>("deleted_at")?,
        "ownerUserId": row.try_get::<Option<String>, _>("owner")?,
    }))
}

pub async fn get_org(
    State(state): State<AppState>,
    OrgAdmin(p): OrgAdmin,
) -> ApiResult<Json<Value>> {
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    let org = load(&mut tx, &p.org_id).await?;
    tx.commit().await?;
    Ok(Json(org))
}

/// `owner_notice_fields`: the recipient fields every deletion notice carries (`ownerUserId`, `orgName`, `expiresAt`, `ownerEmail`).
/// The transaction must be scoped to the org (or hold the bypass).
pub async fn owner_notice_fields(
    state: &AppState,
    tx: &mut Tx,
    org_id: &str,
    owner_id: Option<&str>,
) -> ApiResult<Vec<(&'static str, Value)>> {
    let name: Option<String> = sqlx::query_scalar("SELECT name FROM orgs WHERE id = $1::uuid")
        .bind(org_id)
        .fetch_optional(tx.conn())
        .await?;
    let expires: String = sqlx::query_scalar(&format!(
        "SELECT {} FROM (SELECT now() + interval '7 days' AS t) c",
        dbx::iso_z("c.t")
    ))
    .fetch_one(tx.conn())
    .await?;
    let mut fields: Vec<(&'static str, Value)> = vec![
        ("ownerUserId", json!(owner_id)),
        ("orgName", json!(name)),
        ("expiresAt", json!(expires)),
    ];
    if let Some(owner) = owner_id
        && let Some(dto) = service::user_dto(state, tx, owner, false).await?
        && !dto.email.is_empty()
    {
        fields.push(("ownerEmail", json!(dto.email)));
    }
    Ok(fields)
}

/// `warn_expiring`: one `org.delete_expiring` per scheduled deletion that ends within 48 h (warned exactly once). Returns the count.
pub async fn warn_expiring(state: &AppState, dry_run: bool) -> ApiResult<usize> {
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let sql = format!(
        "SELECT id::text AS id, owner_user_id::text AS owner, {} AS purge_after FROM orgs WHERE deleted_at IS NULL AND purge_after IS NOT NULL \
         AND purge_after > now() AND purge_after <= now() + make_interval(secs => $1::float8) AND delete_warned_at IS NULL \
         ORDER BY purge_after FOR UPDATE SKIP LOCKED",
        dbx::iso_z("purge_after")
    );
    let rows = sqlx::query(&sql)
        .bind(WARN_WINDOW_SECONDS as f64)
        .fetch_all(tx.conn())
        .await?;
    if dry_run {
        return Ok(rows.len());
    }
    for r in &rows {
        let org_id: String = r.try_get("id")?;
        let owner: Option<String> = r.try_get("owner")?;
        let purge_after: String = r.try_get("purge_after")?;
        sqlx::query("UPDATE orgs SET delete_warned_at = now() WHERE id = $1::uuid")
            .bind(&org_id)
            .execute(tx.conn())
            .await?;
        let mut payload = vec![("purgeAfter", json!(purge_after))];
        payload.extend(owner_notice_fields(state, &mut tx, &org_id, owner.as_deref()).await?);
        enqueue_event(
            &mut tx,
            TOPIC_AUTH,
            &org_id,
            &build_event("org.delete_expiring", &org_id, payload),
        )
        .await?;
        tracing::warn!(org_id = %org_id, purge_after = %purge_after, "org_delete_expiring_notice");
    }
    tx.commit().await?;
    Ok(rows.len())
}

async fn audit_denied(
    state: &AppState,
    p: &Principal,
    action: &str,
    error: &ApiErr,
    ctx: &RequestCtx,
) {
    let code = error.code.clone().unwrap_or_default();
    if code != OWNER_REQUIRED && code != INSUFFICIENT_ROLE_PERMISSIONS {
        return;
    }
    let result: ApiResult<()> = async {
        let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
        let mut roles = p.roles.clone();
        roles.sort();
        let meta = context_meta(
            None,
            ctx.ip.as_deref(),
            ctx.user_agent.as_deref(),
            ctx.request_id.as_deref(),
            vec![
                ("status", json!("denied")),
                ("code", json!(code)),
                ("tokenRole", json!(roles)),
            ],
        );
        write_audit(
            &mut tx,
            &p.org_id,
            Some(&p.user_id),
            action,
            Some(&p.org_id),
            Some(&meta),
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
    .await;
    if result.is_err() {
        tracing::error!(org_id = %p.org_id, action = action, "org_lifecycle_denial_audit_failed");
    }
}

async fn request_delete_inner(state: &AppState, p: &Principal, slug: &str) -> ApiResult<Value> {
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    require_live_owner(&mut tx, p, true).await?;
    let org = load(&mut tx, &p.org_id).await?;
    if !org["deletedAt"].is_null() {
        return Err(ApiErr::conflict("organization is already deleted"));
    }
    if !org["purgeAfter"].is_null() {
        return Ok(org);
    }
    if slug.trim() != org["slug"].as_str().unwrap_or("") {
        return Err(ApiErr::bad_request(
            "type the organization's slug exactly to confirm deletion",
        ));
    }
    let purge_iso: String = sqlx::query_scalar(&format!(
        "UPDATE orgs SET delete_requested_at = now(), delete_requested_by = $1::uuid, purge_after = now() + make_interval(days => $2::int) \
         WHERE id = $3::uuid AND deleted_at IS NULL RETURNING {}",
        dbx::iso_z("purge_after")
    ))
    .bind(&p.user_id)
    .bind(state.settings.org_delete_grace_days as i32)
    .bind(&p.org_id)
    .fetch_optional(tx.conn())
    .await?
    .ok_or_else(|| ApiErr::conflict("organization is already deleted"))?;
    sqlx::query("UPDATE refresh_tokens SET revoked = true WHERE NOT revoked AND user_id <> $2::uuid AND user_id IN (SELECT id FROM users WHERE org_id = $1::uuid)")
        .bind(&p.org_id)
        .bind(&p.user_id)
        .execute(tx.conn())
        .await?;
    let others: Vec<String> =
        sqlx::query_scalar("SELECT id::text FROM users WHERE org_id = $1::uuid AND id <> $2::uuid")
            .bind(&p.org_id)
            .bind(&p.user_id)
            .fetch_all(tx.conn())
            .await?;
    service::bump_authz(&mut tx, &others).await?;
    let mut payload = vec![
        ("actorId", json!(p.user_id)),
        ("purgeAfter", json!(purge_iso)),
    ];
    payload.extend(owner_notice_fields(state, &mut tx, &p.org_id, Some(&p.user_id)).await?);
    enqueue_event(
        &mut tx,
        TOPIC_AUTH,
        &p.org_id,
        &build_event("org.delete_requested", &p.org_id, payload),
    )
    .await?;
    write_audit(
        &mut tx,
        &p.org_id,
        Some(&p.user_id),
        "org.delete_requested",
        Some(&p.org_id),
        Some(&json!({"purgeAfter": purge_iso})),
    )
    .await?;
    tracing::warn!(org_id = %p.org_id, actor_id = %p.user_id, purge_after = %purge_iso, "org_delete_requested");
    let out = load(&mut tx, &p.org_id).await?;
    tx.commit().await?;
    Ok(out)
}

pub async fn request_delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    ctx: RequestCtx,
    Authed(p): Authed,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    let mut f = Fields::parse(&body)?;
    let slug = match f.raw("slug").cloned() {
        None => {
            f.push(FieldIssue::body_missing("slug"));
            None
        }
        Some(Value::String(s)) => Some(s),
        Some(_) => {
            f.push(FieldIssue::new(
                "string_type",
                &["body", "slug"],
                "Input should be a valid string",
            ));
            None
        }
    };
    f.finish()?;
    let slug = slug.ok_or_else(ApiErr::internal)?;
    match request_delete_inner(&state, &p, &slug).await {
        Ok(v) => Ok(Json(v)),
        Err(e) => {
            audit_denied(&state, &p, "org.delete_denied", &e, &ctx).await;
            Err(e)
        }
    }
}

async fn cancel_delete_inner(state: &AppState, p: &Principal) -> ApiResult<Value> {
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    require_live_owner(&mut tx, p, true).await?;
    let org = load(&mut tx, &p.org_id).await?;
    if !org["deletedAt"].is_null() {
        return Err(ApiErr::conflict("organization is already deleted"));
    }
    if org["purgeAfter"].is_null() {
        return Ok(org);
    }
    let result = sqlx::query(
        "UPDATE orgs SET delete_requested_at = NULL, delete_requested_by = NULL, purge_after = NULL, delete_warned_at = NULL WHERE id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(&p.org_id)
    .execute(tx.conn())
    .await?;
    if result.rows_affected() == 0 {
        return Err(ApiErr::conflict("organization is already deleted"));
    }
    let mut payload = vec![("actorId", json!(p.user_id))];
    payload.extend(owner_notice_fields(state, &mut tx, &p.org_id, Some(&p.user_id)).await?);
    enqueue_event(
        &mut tx,
        TOPIC_AUTH,
        &p.org_id,
        &build_event("org.delete_cancelled", &p.org_id, payload),
    )
    .await?;
    write_audit(
        &mut tx,
        &p.org_id,
        Some(&p.user_id),
        "org.delete_cancelled",
        Some(&p.org_id),
        None,
    )
    .await?;
    tracing::info!(org_id = %p.org_id, actor_id = %p.user_id, "org_delete_cancelled");
    let out = load(&mut tx, &p.org_id).await?;
    tx.commit().await?;
    Ok(out)
}

pub async fn cancel_delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    ctx: RequestCtx,
    Authed(p): Authed,
) -> ApiResult<Json<Value>> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    match cancel_delete_inner(&state, &p).await {
        Ok(v) => Ok(Json(v)),
        Err(e) => {
            audit_denied(&state, &p, "org.delete_cancel_denied", &e, &ctx).await;
            Err(e)
        }
    }
}

async fn load_mfa_settings(tx: &mut Tx, org_id: &str) -> ApiResult<Value> {
    let sql = format!(
        "SELECT require_mfa_for_admins, {} AS ends FROM orgs WHERE id = $1::uuid",
        dbx::iso_z("mfa_grace_period_ends_at")
    );
    let row = sqlx::query(&sql)
        .bind(org_id)
        .fetch_optional(tx.conn())
        .await?;
    let row = row.ok_or_else(|| ApiErr::not_found("organization not found"))?;
    Ok(json!({
        "requireMfaForAdmins": row.try_get::<Option<bool>, _>("require_mfa_for_admins")?.unwrap_or(false),
        "mfaGracePeriodEndsAt": row.try_get::<Option<String>, _>("ends")?,
    }))
}

pub async fn get_mfa_settings(
    State(state): State<AppState>,
    OrgAdmin(p): OrgAdmin,
) -> ApiResult<Json<Value>> {
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    let out = load_mfa_settings(&mut tx, &p.org_id).await?;
    tx.commit().await?;
    Ok(Json(out))
}

pub async fn set_mfa_settings(
    State(state): State<AppState>,
    headers: HeaderMap,
    OrgAdmin(p): OrgAdmin,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    enforce_origin(&headers, &state.settings.web_origin)?;
    let mut f = Fields::parse(&body)?;
    let require = match f.raw("requireMfaForAdmins").cloned() {
        None => {
            f.push(FieldIssue::body_missing("requireMfaForAdmins"));
            None
        }
        Some(Value::Bool(b)) => Some(b),
        Some(_) => {
            f.push(FieldIssue::new(
                "bool_type",
                &["body", "requireMfaForAdmins"],
                "Input should be a valid boolean",
            ));
            None
        }
    };
    f.finish()?;
    let require = require.ok_or_else(ApiErr::internal)?;
    let mut tx = dbx::begin_org_str(&state.db, &p.org_id).await?;
    require_live_admin(&mut tx, &p).await?;
    sqlx::query(
        "UPDATE orgs SET require_mfa_for_admins = $1, mfa_grace_period_ends_at = CASE WHEN $1 THEN now() + make_interval(days => $2::int) ELSE NULL END WHERE id = $3::uuid",
    )
    .bind(require)
    .bind(state.settings.mfa_grace_period_days as i32)
    .bind(&p.org_id)
    .execute(tx.conn())
    .await?;
    write_audit(
        &mut tx,
        &p.org_id,
        Some(&p.user_id),
        "org.mfa_policy_changed",
        Some(&p.org_id),
        Some(&json!({"requireMfaForAdmins": require})),
    )
    .await?;
    tracing::info!(org_id = %p.org_id, actor_id = %p.user_id, require_mfa_for_admins = require, "org_mfa_policy_changed");
    let out = load_mfa_settings(&mut tx, &p.org_id).await?;
    tx.commit().await?;
    Ok(Json(out))
}
