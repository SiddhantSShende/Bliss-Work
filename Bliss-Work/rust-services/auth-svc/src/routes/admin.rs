//! The part of the platform-admin API (`/admin/v1`, `app/admin/*`) that depends only on authdb: `me`, the platform admin audit chain, and exemptions.
//!
//! Every route requires `super_admin` (the single role holds all ten permissions, so `require_permission(...)` reduces to the role check).
//!
//! * `GET /admin/v1/me`: `{email, role, permissions[10], roles, source: "auth-svc"}`.
//! * Admin audit (`admin/audit.py`): append-only, hash-chained, PLATFORM-wide (separate from the per-org `audit_log`; survives org deletion). One advisory lock
//!   (`pg_advisory_xact_lock(hashtext('blisswork:admin_audit'))`) serialises writers; `entry_hash = SHA256(prev_hash || canonical)`, canonical =
//!   `json.dumps({actorId, actorEmail, action, targetType, targetId, outcome, meta, at}, sort_keys, compact)` with `at` = `%Y-%m-%dT%H:%M:%S.%fZ` (6 digits, rendered
//!   by PostgreSQL). `GET /admin/v1/audit` (filters from/to/action/outcome/q, paged 1..200) and `GET /admin/v1/audit/verify` (first break, `valid`/`checked`/`brokenAt`).
//! * Exemptions (`admin/exemptions.py`): `GET /admin/v1/exemptions` (+ stats), `POST /admin/v1/exemptions` (201; overlapping grants for the exact same target are refused under
//!   an advisory lock), `POST /admin/v1/exemptions/check`, `POST /admin/v1/exemptions/{id}/revoke`, `GET /admin/v1/exemptions/{id}/audit`. Every mutation is audited
//!   (`exemption.created|create_failed|consumed|revoked`).
//!
//! NOT ported yet (remaining, ~35 routes): monitoring, overview, users, workspaces, platforms, credits, ledger, modules, geo, visitors, downloads, trials, currency,
//! social, alerts (+settings/scan/ack/resolve), integrations, settings, CSV exports; they read telemetrydb/billingdb through separate read-only engines.
//!
//! Differences: `startsAt`/`expiresAt` are accepted as ISO-8601 strings and validated for a timezone designator by pattern; pydantic's exact datetime error texts are not
//! reproduced.
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{StatusCode, Uri};
use bliss_db::Tx;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use sqlx::Row;

use crate::dbx;
use crate::error::{ApiErr, ApiResult, FieldIssue};
use crate::exemptions::{
    PRECEDENCE_LABEL, STATUS_SQL, effective_exemption, serialize, serialize_columns,
};
use crate::pyjson;
use crate::routes::auth::query_pairs;
use crate::security::{Principal, SuperAdmin};
use crate::state::AppState;
use crate::validate::{Fields, parse_optional};

pub const PERMISSIONS: [&str; 10] = [
    "analytics:view",
    "billing:view",
    "credits:manage",
    "exemptions:manage",
    "ip:view",
    "integrations:manage",
    "admins:manage",
    "exports:create",
    "alerts:manage",
    "audit:view",
];
const AUDIT_LOCK: &str = "blisswork:admin_audit";
const GENESIS: [u8; 32] = [0u8; 32];

pub(crate) fn actor_email(state: &AppState, p: &Principal) -> String {
    if state.settings.super_admin_email.is_empty() {
        p.username.clone()
    } else {
        state.settings.super_admin_email.clone()
    }
}

pub async fn admin_me(State(state): State<AppState>, SuperAdmin(p): SuperAdmin) -> Json<Value> {
    Json(
        json!({"email": state.settings.super_admin_email, "role": "super_admin", "permissions": PERMISSIONS, "roles": p.roles, "source": "auth-svc"}),
    )
}

// ── admin audit chain ────────────────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
fn canonical(
    actor_id: &str,
    actor_email: Option<&str>,
    action: &str,
    target_type: Option<&str>,
    target_id: Option<&str>,
    outcome: &str,
    meta: &Value,
    at: &str,
) -> Vec<u8> {
    let payload = json!({
        "actorId": actor_id, "actorEmail": actor_email, "action": action, "targetType": target_type, "targetId": target_id, "outcome": outcome, "meta": meta, "at": at,
    });
    pyjson::dumps_canonical(&payload).into_bytes()
}

pub fn chain_hash(prev: &[u8], canonical: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(prev);
    h.update(canonical);
    h.finalize().into()
}

const AT_KEY_SQL: &str = "to_char(c.t AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US') || 'Z'";

/// `write_audit`: append one entry in the caller's transaction (the lock and the INSERT must commit together). Returns the entry id.
pub async fn write_admin_audit(
    tx: &mut Tx,
    actor_id: &str,
    actor_email: &str,
    action: &str,
    target_type: Option<&str>,
    target_id: Option<&str>,
    outcome: &str,
    meta: &Value,
) -> ApiResult<String> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(AUDIT_LOCK)
        .execute(tx.conn())
        .await?;
    let at: String = sqlx::query_scalar(&format!(
        "SELECT {AT_KEY_SQL} FROM (SELECT clock_timestamp() AS t) c"
    ))
    .fetch_one(tx.conn())
    .await?;
    let prev: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT entry_hash FROM admin_audit_log ORDER BY seq DESC LIMIT 1")
            .fetch_optional(tx.conn())
            .await?;
    let prev = prev.unwrap_or_else(|| GENESIS.to_vec());
    let hash = chain_hash(
        &prev,
        &canonical(
            actor_id,
            Some(actor_email),
            action,
            target_type,
            target_id,
            outcome,
            meta,
            &at,
        ),
    );
    let id = uuid::Uuid::new_v4();
    sqlx::query(
        "INSERT INTO admin_audit_log (id, actor_id, actor_email, action, target_type, target_id, outcome, meta, prev_hash, entry_hash, at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, CAST($8 AS jsonb), $9, $10, $11::timestamptz)",
    )
    .bind(id)
    .bind(actor_id)
    .bind(actor_email)
    .bind(action)
    .bind(target_type)
    .bind(target_id)
    .bind(outcome)
    .bind(pyjson::dumps_default(meta))
    .bind(prev)
    .bind(hash.to_vec())
    .bind(at)
    .execute(tx.conn())
    .await?;
    Ok(dbx::s(id))
}

/// `verify_chain`: recompute the chain and report the first break (read-only diagnostic).
pub async fn verify_chain(tx: &mut Tx, limit: i64) -> ApiResult<Value> {
    let sql = "SELECT id::text AS id, actor_id, actor_email, action, target_type, target_id, outcome, meta::text AS meta, prev_hash, entry_hash, \
                to_char(a.at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US') || 'Z' AS at_key FROM admin_audit_log a ORDER BY seq ASC, at ASC, id ASC LIMIT $1".to_string();
    let rows = sqlx::query(&sql).bind(limit).fetch_all(tx.conn()).await?;
    let mut expected: Vec<u8> = GENESIS.to_vec();
    let mut checked = 0i64;
    for row in &rows {
        let meta: Value = row
            .try_get::<Option<String>, _>("meta")?
            .and_then(|m| serde_json::from_str(&m).ok())
            .unwrap_or(Value::Object(Map::new()));
        let meta = if meta.is_null() {
            Value::Object(Map::new())
        } else {
            meta
        };
        let c = canonical(
            &row.try_get::<String, _>("actor_id")?,
            row.try_get::<Option<String>, _>("actor_email")?.as_deref(),
            &row.try_get::<String, _>("action")?,
            row.try_get::<Option<String>, _>("target_type")?.as_deref(),
            row.try_get::<Option<String>, _>("target_id")?.as_deref(),
            &row.try_get::<String, _>("outcome")?,
            &meta,
            &row.try_get::<String, _>("at_key")?,
        );
        let computed = chain_hash(&expected, &c);
        let stored_prev: Vec<u8> = row
            .try_get::<Option<Vec<u8>>, _>("prev_hash")?
            .unwrap_or_else(|| GENESIS.to_vec());
        let stored_hash: Vec<u8> = row.try_get("entry_hash")?;
        if stored_prev != expected || stored_hash != computed.to_vec() {
            return Ok(
                json!({"valid": false, "checked": checked, "brokenAt": row.try_get::<String, _>("id")?, "reason": "hash chain mismatch"}),
            );
        }
        expected = stored_hash;
        checked += 1;
    }
    Ok(
        json!({"valid": true, "checked": checked, "truncated": rows.len() as i64 >= limit, "brokenAt": null, "reason": null}),
    )
}

pub async fn audit_verify(
    State(state): State<AppState>,
    SuperAdmin(_p): SuperAdmin,
) -> ApiResult<Json<Value>> {
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let out = verify_chain(&mut tx, 50_000).await?;
    tx.commit().await?;
    Ok(Json(out))
}

pub(crate) fn page_params(
    pairs: &[(String, String)],
    default_size: i64,
    errors: &mut Vec<FieldIssue>,
) -> (i64, i64) {
    let mut int = |name: &str, default: i64, ge: i64, le: Option<i64>| -> i64 {
        match pairs.iter().find(|(k, _)| k == name) {
            None => default,
            Some((_, v)) => match v.trim().parse::<i64>() {
                Ok(n) if n >= ge && le.is_none_or(|l| n <= l) => n,
                Ok(n) if n < ge => {
                    errors.push(FieldIssue::new(
                        "greater_than_equal",
                        &["query", name],
                        format!("Input should be greater than or equal to {ge}"),
                    ));
                    default
                }
                Ok(_) => {
                    errors.push(FieldIssue::new(
                        "less_than_equal",
                        &["query", name],
                        format!("Input should be less than or equal to {}", le.unwrap_or(0)),
                    ));
                    default
                }
                Err(_) => {
                    errors.push(FieldIssue::new(
                        "int_parsing",
                        &["query", name],
                        "Input should be a valid integer, unable to parse string as an integer",
                    ));
                    default
                }
            },
        }
    };
    (
        int("page", 1, 1, None),
        int("page_size", default_size, 1, Some(200)),
    )
}

const MAX_RANGE_DAYS: i64 = 400;

pub async fn audit_log(
    State(state): State<AppState>,
    SuperAdmin(_p): SuperAdmin,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    let pairs = query_pairs(&uri);
    let get = |n: &str| {
        pairs
            .iter()
            .find(|(k, _)| k == n)
            .map(|(_, v)| v.clone())
            .filter(|v| !v.is_empty())
    };
    let mut errors = Vec::new();
    let (page, page_size) = page_params(&pairs, 50, &mut errors);
    if !errors.is_empty() {
        return Err(ApiErr::validation(errors));
    }
    let outcome = get("outcome");
    if outcome
        .as_deref()
        .is_some_and(|o| o != "success" && o != "failure")
    {
        return Err(ApiErr::bad_request("outcome must be success or failure"));
    }
    let mut tx = dbx::begin_bypass(&state.db).await?;
    // `resolve_range`: inclusive UTC days, default last 30; `end` exclusive. Dates validated by PostgreSQL (`::date`).
    let bounds = sqlx::query(
        "SELECT to_char(f, 'YYYY-MM-DD') AS from_s, to_char(t, 'YYYY-MM-DD') AS to_s, (t - f + 1) AS days \
           FROM (SELECT COALESCE($2::date, (now() AT TIME ZONE 'UTC')::date) AS t, COALESCE($1::date, COALESCE($2::date, (now() AT TIME ZONE 'UTC')::date) - 29) AS f) r",
    )
    .bind(get("from"))
    .bind(get("to"))
    .fetch_one(tx.conn())
    .await
    .map_err(|_| ApiErr::bad_request("invalid date"))?;
    let days: i32 = bounds.try_get("days")?;
    let (from_s, to_s): (String, String) = (bounds.try_get("from_s")?, bounds.try_get("to_s")?);
    if from_s > to_s {
        return Err(ApiErr::bad_request("'from' must be on or before 'to'"));
    }
    if i64::from(days) > MAX_RANGE_DAYS {
        return Err(ApiErr::bad_request(format!(
            "date range cannot exceed {MAX_RANGE_DAYS} days"
        )));
    }
    let mut clauses = vec![
        "at >= ($1::date)::timestamp AT TIME ZONE 'UTC'".to_owned(),
        "at < (($2::date) + 1)::timestamp AT TIME ZONE 'UTC'".to_owned(),
    ];
    let mut binds: Vec<String> = vec![from_s.clone(), to_s.clone()];
    if let Some(a) = get("action") {
        binds.push(a);
        clauses.push(format!("action = ${}", binds.len()));
    }
    if let Some(o) = outcome {
        binds.push(o);
        clauses.push(format!("outcome = ${}", binds.len()));
    }
    if let Some(q) = get("q") {
        binds.push(format!("%{q}%"));
        let n = binds.len();
        clauses.push(format!(
            "(actor_email ILIKE ${n} OR target_id ILIKE ${n} OR action ILIKE ${n})"
        ));
    }
    let where_sql = format!(" WHERE {}", clauses.join(" AND "));
    let count_sql = format!("SELECT count(*) FROM admin_audit_log{where_sql}");
    let mut count = sqlx::query_scalar::<_, i64>(&count_sql);
    for b in &binds {
        count = count.bind(b);
    }
    let total = count.fetch_one(tx.conn()).await?;
    let sql = format!(
        "SELECT id::text AS id, actor_id, actor_email, action, target_type, target_id, outcome, meta::text AS meta, entry_hash, {} AS at FROM admin_audit_log{where_sql} \
         ORDER BY at DESC, id DESC LIMIT {page_size} OFFSET {}",
        dbx::isoformat("at"),
        (page - 1) * page_size
    );
    let mut query = sqlx::query(&sql);
    for b in &binds {
        query = query.bind(b);
    }
    let rows = query.fetch_all(tx.conn()).await?;
    tx.commit().await?;
    let items = rows
        .iter()
        .map(|r| {
            Ok(json!({
                "id": r.try_get::<String, _>("id")?, "actorId": r.try_get::<Option<String>, _>("actor_id")?, "actorEmail": r.try_get::<Option<String>, _>("actor_email")?,
                "action": r.try_get::<String, _>("action")?, "targetType": r.try_get::<Option<String>, _>("target_type")?, "targetId": r.try_get::<Option<String>, _>("target_id")?,
                "outcome": r.try_get::<String, _>("outcome")?, "meta": r.try_get::<Option<String>, _>("meta")?.and_then(|m| serde_json::from_str::<Value>(&m).ok()),
                "entryHash": r.try_get::<Option<Vec<u8>>, _>("entry_hash")?.map(|h| crate::tokens::hex(&h)), "at": r.try_get::<String, _>("at")?,
            }))
        })
        .collect::<Result<Vec<Value>, sqlx::Error>>()?;
    Ok(Json(
        json!({"items": items, "total": total, "page": page, "pageSize": page_size, "range": {"from": from_s, "to": to_s, "days": days, "timezone": "UTC"}}),
    ))
}

// ── exemptions ───────────────────────────────────────────────────────────────

pub async fn list_exemptions(
    State(state): State<AppState>,
    SuperAdmin(_p): SuperAdmin,
    uri: Uri,
) -> ApiResult<Json<Value>> {
    let pairs = query_pairs(&uri);
    let get = |n: &str| pairs.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone());
    let mut errors = Vec::new();
    let (page, page_size) = page_params(&pairs, 25, &mut errors);
    if !errors.is_empty() {
        return Err(ApiErr::validation(errors));
    }
    let scope = get("scope").filter(|s| !s.is_empty());
    if scope
        .as_deref()
        .is_some_and(|s| !["user", "workspace", "module", "feature"].contains(&s))
    {
        return Err(ApiErr::bad_request("unknown exemption scope"));
    }
    let status = get("status").filter(|s| !s.is_empty());
    if status
        .as_deref()
        .is_some_and(|s| !["active", "scheduled", "exhausted", "expired", "revoked"].contains(&s))
    {
        return Err(ApiErr::bad_request("unknown exemption status"));
    }
    let q = get("q").filter(|s| !s.is_empty());
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let (items, total) = list_exemptions_core(&mut tx, scope, status, q, page, page_size).await?;
    let stats = exemption_stats(&mut tx).await?;
    tx.commit().await?;
    Ok(Json(
        json!({"items": items, "total": total, "page": page, "pageSize": page_size, "stats": stats}),
    ))
}

/// `exemptions.list_exemptions`: filters, status ordering, paging.
pub(crate) async fn list_exemptions_core(
    tx: &mut Tx,
    scope: Option<String>,
    status: Option<String>,
    q: Option<String>,
    page: i64,
    page_size: i64,
) -> ApiResult<(Vec<Value>, i64)> {
    let mut binds: Vec<String> = Vec::new();
    let mut clauses: Vec<String> = Vec::new();
    if let Some(s) = scope {
        binds.push(s);
        clauses.push(format!("scope = ${}", binds.len()));
    }
    if let Some(q) = q {
        binds.push(format!("%{q}%"));
        binds.push(q);
        let (a, b) = (binds.len() - 1, binds.len());
        clauses.push(format!(
            "(COALESCE(module_key, '') ILIKE ${a} OR COALESCE(feature_key, '') ILIKE ${a} OR reason ILIKE ${a} OR COALESCE(user_id::text, '') = ${b} OR COALESCE(workspace_id::text, '') = ${b})"
        ));
    }
    let mut inner = format!(
        "SELECT {}, created_at AS created_sort FROM admin_exemptions",
        serialize_columns()
    );
    if !clauses.is_empty() {
        inner.push_str(&format!(" WHERE {}", clauses.join(" AND ")));
    }
    let status_clause = match status {
        Some(s) => {
            binds.push(s);
            format!(" WHERE status = ${}", binds.len())
        }
        None => String::new(),
    };
    let count_sql = format!("SELECT count(*) FROM ({inner}) x{status_clause}");
    let mut count = sqlx::query_scalar::<_, i64>(&count_sql);
    for b in &binds {
        count = count.bind(b);
    }
    let total = count.fetch_one(tx.conn()).await?;
    let sql = format!(
        "SELECT * FROM ({inner}) x{status_clause} ORDER BY CASE status WHEN 'active' THEN 0 WHEN 'scheduled' THEN 1 WHEN 'exhausted' THEN 2 WHEN 'expired' THEN 3 ELSE 4 END, created_sort DESC LIMIT {page_size} OFFSET {}",
        (page - 1) * page_size
    );
    let mut query = sqlx::query(&sql);
    for b in &binds {
        query = query.bind(b);
    }
    let rows = query.fetch_all(tx.conn()).await?;
    let items = rows
        .iter()
        .map(|r| serialize(r, None))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((items, total))
}

pub(crate) async fn exemption_stats(tx: &mut Tx) -> ApiResult<Value> {
    let rows = sqlx::query(&format!("SELECT {STATUS_SQL} AS status, scope, count(*) AS count, COALESCE(SUM(usage_count), 0)::bigint AS usage FROM admin_exemptions GROUP BY 1, 2")).fetch_all(tx.conn()).await?;
    let (mut by_status, mut by_scope): (Map<String, Value>, Map<String, Value>) =
        (Map::new(), Map::new());
    let mut usage = 0i64;
    let bump = |m: &mut Map<String, Value>, k: String, n: i64| {
        let cur = m.get(&k).and_then(Value::as_i64).unwrap_or(0);
        m.insert(k, json!(cur + n));
    };
    for r in &rows {
        let n: i64 = r.try_get("count")?;
        bump(&mut by_status, r.try_get("status")?, n);
        bump(&mut by_scope, r.try_get("scope")?, n);
        usage += r.try_get::<i64, _>("usage")?;
    }
    let expiring: i64 = sqlx::query_scalar("SELECT count(*) FROM admin_exemptions WHERE revoked_at IS NULL AND expires_at IS NOT NULL AND expires_at > now() AND expires_at <= now() + interval '7 days'").fetch_one(tx.conn()).await?;
    let modules = sqlx::query(
        "SELECT COALESCE(module_key, '(all modules)') AS module, COUNT(*) AS exemptions, COALESCE(SUM(usage_count), 0)::bigint AS usage FROM admin_exemptions WHERE revoked_at IS NULL \
         GROUP BY 1 ORDER BY usage DESC, exemptions DESC LIMIT 10",
    )
    .fetch_all(tx.conn())
    .await?;
    let n = |k: &str| by_status.get(k).and_then(Value::as_i64).unwrap_or(0);
    Ok(json!({
        "active": n("active"), "scheduled": n("scheduled"), "exhausted": n("exhausted"), "expired": n("expired"), "revoked": n("revoked"),
        "total": by_status.values().filter_map(Value::as_i64).sum::<i64>(), "usageEvents": usage, "expiringSoon": expiring,
        "byStatus": by_status, "byScope": by_scope,
        "mostExemptedModules": modules.iter().map(|m| Ok(json!({"moduleKey": m.try_get::<String, _>("module")?, "exemptions": m.try_get::<i64, _>("exemptions")?, "usage": m.try_get::<i64, _>("usage")?}))).collect::<Result<Vec<Value>, sqlx::Error>>()?,
        "creditsSaved": null,
        "creditsSavedReason": "No per-usage credit price is recorded alongside exemption consumption, so the credits that would otherwise have been charged cannot be calculated.",
        "precedence": PRECEDENCE_LABEL,
    }))
}

fn has_tz(s: &str) -> bool {
    s.ends_with('Z')
        || s.ends_with('z')
        || s.rsplit_once(['+', '-']).is_some_and(|(head, tail)| {
            head.contains('T')
                && tail.len() >= 2
                && tail.chars().all(|c| c.is_ascii_digit() || c == ':')
        })
}

struct CreateReq {
    scope: String,
    user_id: Option<String>,
    workspace_id: Option<String>,
    module_key: Option<String>,
    feature_key: Option<String>,
    starts_at: Option<String>,
    expires_at: Option<String>,
    usage_limit: Option<i64>,
    reason: String,
}

fn parse_create(body: &Bytes) -> ApiResult<CreateReq> {
    let mut f = Fields::parse(body)?;
    let scope = match f.raw("scope").cloned() {
        None => {
            f.push(FieldIssue::body_missing("scope"));
            None
        }
        Some(Value::String(s))
            if ["user", "workspace", "module", "feature"].contains(&s.as_str()) =>
        {
            Some(s)
        }
        Some(_) => {
            f.push(FieldIssue::new(
                "literal_error",
                &["body", "scope"],
                "Input should be 'user', 'workspace', 'module' or 'feature'",
            ));
            None
        }
    };
    let user_id = f.str_opt("userId", 0, usize::MAX);
    let workspace_id = f.str_opt("workspaceId", 0, usize::MAX);
    let module_key = f.str_opt("moduleKey", 0, 120);
    let feature_key = f.str_opt("featureKey", 0, 120);
    let starts_at = f.str_opt("startsAt", 0, usize::MAX);
    let expires_at = f.str_opt("expiresAt", 0, usize::MAX);
    let usage_limit = match f.raw("usageLimit").cloned() {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) if n.as_i64().is_some_and(|v| v > 0) => n.as_i64(),
        Some(Value::Number(n)) if n.as_i64().is_some() => {
            f.push(FieldIssue::new(
                "greater_than",
                &["body", "usageLimit"],
                "Input should be greater than 0",
            ));
            None
        }
        Some(_) => {
            f.push(FieldIssue::new(
                "int_type",
                &["body", "usageLimit"],
                "Input should be a valid integer",
            ));
            None
        }
    };
    let reason = f.str_req("reason", 3, 2000);
    let confirm = f
        .raw("confirmPermanent")
        .is_some_and(|v| v == &Value::Bool(true));
    if f.is_clean() && expires_at.is_none() && !confirm {
        f.push(FieldIssue::new(
            "value_error",
            &["body"],
            "Value error, a permanent exemption requires confirmPermanent=true",
        ));
    }
    f.finish()?;
    let (Some(scope), Some(reason)) = (scope, reason) else {
        return Err(ApiErr::internal());
    };
    Ok(CreateReq {
        scope,
        user_id,
        workspace_id,
        module_key,
        feature_key,
        starts_at,
        expires_at,
        usage_limit,
        reason,
    })
}

fn uuid_field(v: &Option<String>, field: &str) -> Result<Option<String>, String> {
    match v.as_deref().filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(s) => uuid::Uuid::parse_str(s)
            .map(|u| Some(u.hyphenated().to_string()))
            .map_err(|_| format!("{field} must be a valid UUID")),
    }
}

/// `_validate_target` + the rest of `create_exemption`; `Err(message)` is an `ExemptionError` (400).
async fn create_exemption(
    tx: &mut Tx,
    req: &CreateReq,
    actor: &str,
    actor_email: &str,
) -> ApiResult<Result<Value, String>> {
    let user_id = match uuid_field(&req.user_id, "user_id") {
        Ok(v) => v,
        Err(e) => return Ok(Err(e)),
    };
    let workspace_id = match uuid_field(&req.workspace_id, "workspace_id") {
        Ok(v) => v,
        Err(e) => return Ok(Err(e)),
    };
    let module_key = req
        .module_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let feature_key = req
        .feature_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let (u, w, m, f) = match req.scope.as_str() {
        "user" => {
            if user_id.is_none()
                || workspace_id.is_some()
                || module_key.is_some()
                || feature_key.is_some()
            {
                return Ok(Err("a user exemption requires user_id only".into()));
            }
            (user_id, None, None, None)
        }
        "workspace" => {
            if workspace_id.is_none()
                || user_id.is_some()
                || module_key.is_some()
                || feature_key.is_some()
            {
                return Ok(Err(
                    "a workspace exemption requires workspace_id only".into()
                ));
            }
            (None, workspace_id, None, None)
        }
        "module" => {
            if module_key.is_none()
                || feature_key.is_some()
                || user_id.is_some()
                || workspace_id.is_some()
            {
                return Ok(Err("a module exemption requires module_key only".into()));
            }
            (None, None, module_key, None)
        }
        _ => {
            if module_key.is_none()
                || feature_key.is_none()
                || user_id.is_some()
                || workspace_id.is_some()
            {
                return Ok(Err(
                    "a feature exemption requires module_key and feature_key".into(),
                ));
            }
            (None, None, module_key, feature_key)
        }
    };
    if req.reason.trim().is_empty() {
        return Ok(Err("a reason is required".into()));
    }
    for (name, v) in [
        ("starts_at", &req.starts_at),
        ("expires_at", &req.expires_at),
    ] {
        if v.as_deref().is_some_and(|s| !has_tz(s)) {
            return Ok(Err(format!("{name} must include a timezone")));
        }
    }
    let starts_iso: String = sqlx::query_scalar(&format!(
        "SELECT {} FROM (SELECT COALESCE($1::timestamptz, now() - interval '1 second') AS t) c",
        dbx::isoformat("c.t")
    ))
    .bind(&req.starts_at)
    .fetch_one(tx.conn())
    .await
    .map_err(|_| {
        ApiErr::validation(vec![FieldIssue::new(
            "datetime_parsing",
            &["body", "startsAt"],
            "Input should be a valid datetime",
        )])
    })?;
    if let Some(e) = &req.expires_at {
        let bad: bool = sqlx::query_scalar("SELECT $1::timestamptz <= $2::timestamptz")
            .bind(e)
            .bind(&starts_iso)
            .fetch_one(tx.conn())
            .await
            .map_err(|_| {
                ApiErr::validation(vec![FieldIssue::new(
                    "datetime_parsing",
                    &["body", "expiresAt"],
                    "Input should be a valid datetime",
                )])
            })?;
        if bad {
            return Ok(Err("expires_at must be after starts_at".into()));
        }
    }
    if req.usage_limit.is_some_and(|l| l <= 0) {
        return Ok(Err("usage_limit must be positive".into()));
    }
    if req.scope == "user"
        && sqlx::query_scalar::<_, i32>("SELECT 1 FROM users WHERE id = $1::uuid")
            .bind(&u)
            .fetch_optional(tx.conn())
            .await?
            .is_none()
    {
        return Ok(Err("user not found".into()));
    }
    if req.scope == "workspace"
        && sqlx::query_scalar::<_, i32>("SELECT 1 FROM orgs WHERE id = $1::uuid")
            .bind(&w)
            .fetch_optional(tx.conn())
            .await?
            .is_none()
    {
        return Ok(Err("workspace not found".into()));
    }
    let key = format!(
        "{}:{}:{}:{}",
        req.scope,
        u.clone().or_else(|| w.clone()).unwrap_or_default(),
        m.clone().unwrap_or_default(),
        f.clone().unwrap_or_default()
    );
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("exemption:{key}"))
        .execute(tx.conn())
        .await?;
    let overlap = sqlx::query_scalar::<_, uuid::Uuid>(
        "SELECT id FROM admin_exemptions WHERE exemption_key = $1 AND revoked_at IS NULL AND tstzrange(starts_at, COALESCE(expires_at, 'infinity'::timestamptz), '[)') \
         && tstzrange($2::timestamptz, COALESCE($3::timestamptz, 'infinity'::timestamptz), '[)') LIMIT 1",
    )
    .bind(&key)
    .bind(&starts_iso)
    .bind(&req.expires_at)
    .fetch_optional(tx.conn())
    .await?;
    if overlap.is_some() {
        return Ok(Err("an overlapping exemption already exists for this exact target; edit or revoke it instead of stacking a second grant".into()));
    }
    let sql = format!(
        "WITH ins AS (INSERT INTO admin_exemptions (id, scope, user_id, workspace_id, module_key, feature_key, starts_at, expires_at, usage_limit, reason, created_by, created_by_email, approved_by, approved_by_email, approved_at) \
         VALUES ($1, $2, $3::uuid, $4::uuid, $5, $6, $7::timestamptz, $8::timestamptz, $9, $10, $11, $12, $11, $12, now()) RETURNING *) SELECT {} FROM ins",
        serialize_columns()
    );
    let row = sqlx::query(&sql)
        .bind(uuid::Uuid::new_v4())
        .bind(&req.scope)
        .bind(&u)
        .bind(&w)
        .bind(&m)
        .bind(&f)
        .bind(&starts_iso)
        .bind(&req.expires_at)
        .bind(req.usage_limit.map(|l| l as i32))
        .bind(req.reason.trim())
        .bind(actor)
        .bind(actor_email)
        .fetch_one(tx.conn())
        .await?;
    Ok(Ok(serialize(&row, None)?))
}

pub async fn create_exemption_route(
    State(state): State<AppState>,
    SuperAdmin(p): SuperAdmin,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let req = parse_create(&body)?;
    let email = actor_email(&state, &p);
    let mut tx = dbx::begin_bypass(&state.db).await?;
    match create_exemption(&mut tx, &req, &p.user_id, &email).await? {
        Ok(created) => {
            let meta = json!({"scope": created["scope"], "target": created["target"], "startsAt": created["startsAt"], "expiresAt": created["expiresAt"], "usageLimit": created["usageLimit"], "reason": created["reason"]});
            write_admin_audit(
                &mut tx,
                &p.user_id,
                &email,
                "exemption.created",
                Some("exemption"),
                created["id"].as_str(),
                "success",
                &meta,
            )
            .await?;
            tx.commit().await?;
            Ok((StatusCode::CREATED, Json(created)))
        }
        Err(message) => {
            drop(tx);
            let mut tx = dbx::begin_bypass(&state.db).await?;
            write_admin_audit(
                &mut tx,
                &p.user_id,
                &email,
                "exemption.create_failed",
                Some("exemption"),
                None,
                "failure",
                &json!({"scope": req.scope, "reason": message}),
            )
            .await?;
            tx.commit().await?;
            Err(ApiErr::bad_request(message))
        }
    }
}

pub async fn check_exemption_route(
    State(state): State<AppState>,
    SuperAdmin(p): SuperAdmin,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let Some(object) = parse_optional(&body)? else {
        return Err(ApiErr::validation(vec![FieldIssue::new(
            "missing",
            &["body"],
            "Field required",
        )]));
    };
    let mut f = Fields::from_object(object);
    let (user, workspace, module, feature) = (
        f.str_opt("userId", 0, usize::MAX),
        f.str_opt("workspaceId", 0, usize::MAX),
        f.str_opt("moduleKey", 0, usize::MAX),
        f.str_opt("featureKey", 0, usize::MAX),
    );
    let consume = f.raw("consume").is_some_and(|v| v == &Value::Bool(true));
    if f.is_clean()
        && [&user, &workspace, &module, &feature]
            .iter()
            .all(|v| v.as_deref().is_none_or(str::is_empty))
    {
        f.push(FieldIssue::new(
            "value_error",
            &["body"],
            "Value error, at least one of userId, workspaceId, moduleKey, featureKey is required",
        ));
    }
    f.finish()?;
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let found = effective_exemption(
        &mut tx,
        user.as_deref(),
        workspace.as_deref(),
        module.as_deref(),
        feature.as_deref(),
        consume,
    )
    .await?;
    if consume {
        let meta = json!({"request": {"userId": user, "workspaceId": workspace, "moduleKey": module, "featureKey": feature, "consume": consume}, "exempt": found.is_some()});
        let target = found
            .as_ref()
            .and_then(|f| f["id"].as_str().map(str::to_owned));
        write_admin_audit(
            &mut tx,
            &p.user_id,
            &actor_email(&state, &p),
            "exemption.consumed",
            Some("exemption"),
            target.as_deref(),
            "success",
            &meta,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(Json(
        json!({"exempt": found.is_some(), "exemption": found, "precedence": PRECEDENCE_LABEL}),
    ))
}

pub async fn revoke_exemption_route(
    State(state): State<AppState>,
    SuperAdmin(p): SuperAdmin,
    Path(exemption_id): Path<String>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let mut f = Fields::parse(&body)?;
    let reason = f.str_req("reason", 3, 2000);
    f.finish()?;
    let reason = reason.ok_or_else(ApiErr::internal)?;
    let email = actor_email(&state, &p);
    let id = uuid::Uuid::parse_str(&exemption_id)
        .map_err(|_| ApiErr::bad_request("exemption_id must be a valid UUID"))?;
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let sql = format!(
        "WITH upd AS (UPDATE admin_exemptions SET revoked_at = now(), revoked_by = $2, revoked_by_email = $3, revoke_reason = $4, updated_at = now() WHERE id = $1 AND revoked_at IS NULL RETURNING *) SELECT {} FROM upd",
        serialize_columns()
    );
    let row = sqlx::query(&sql)
        .bind(id)
        .bind(&p.user_id)
        .bind(&email)
        .bind(reason.trim())
        .fetch_optional(tx.conn())
        .await?;
    let Some(row) = row else {
        return Err(ApiErr::not_found("exemption not found or already revoked"));
    };
    let revoked = serialize(&row, None)?;
    write_admin_audit(
        &mut tx,
        &p.user_id,
        &email,
        "exemption.revoked",
        Some("exemption"),
        Some(&exemption_id),
        "success",
        &json!({"reason": reason}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(revoked))
}

pub async fn exemption_audit(
    State(state): State<AppState>,
    SuperAdmin(_p): SuperAdmin,
    Path(exemption_id): Path<String>,
) -> ApiResult<Json<Value>> {
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let sql = format!(
        "SELECT id::text AS id, actor_id, actor_email, action, target_type, target_id, outcome, meta::text AS meta, {} AS at FROM admin_audit_log \
         WHERE target_type = 'exemption' AND target_id = $1 ORDER BY at DESC LIMIT 200",
        dbx::isoformat("at")
    );
    let rows = sqlx::query(&sql)
        .bind(&exemption_id)
        .fetch_all(tx.conn())
        .await?;
    tx.commit().await?;
    let items = rows
        .iter()
        .map(|r| {
            Ok(json!({
                "id": r.try_get::<String, _>("id")?, "actorId": r.try_get::<Option<String>, _>("actor_id")?, "actorEmail": r.try_get::<Option<String>, _>("actor_email")?,
                "action": r.try_get::<String, _>("action")?, "targetType": r.try_get::<Option<String>, _>("target_type")?, "targetId": r.try_get::<Option<String>, _>("target_id")?,
                "outcome": r.try_get::<String, _>("outcome")?, "meta": r.try_get::<Option<String>, _>("meta")?.and_then(|m| serde_json::from_str::<Value>(&m).ok()),
                "at": r.try_get::<String, _>("at")?,
            }))
        })
        .collect::<Result<Vec<Value>, sqlx::Error>>()?;
    Ok(Json(json!({"items": items})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chain_hash_is_sha256_of_prev_then_canonical() {
        let c = canonical(
            "a",
            Some("e"),
            "x",
            None,
            None,
            "success",
            &json!({"k": 1}),
            "2026-01-01T00:00:00.000000Z",
        );
        assert_eq!(
            String::from_utf8_lossy(&c),
            r#"{"action":"x","actorEmail":"e","actorId":"a","at":"2026-01-01T00:00:00.000000Z","meta":{"k":1},"outcome":"success","targetId":null,"targetType":null}"#
        );
        let mut h = Sha256::new();
        h.update(GENESIS);
        h.update(&c);
        assert_eq!(chain_hash(&GENESIS, &c).to_vec(), h.finalize().to_vec());
    }

    #[test]
    fn timezone_designator_detection() {
        assert!(has_tz("2026-01-01T00:00:00Z"));
        assert!(has_tz("2026-01-01T00:00:00+05:30"));
        assert!(has_tz("2026-01-01T00:00:00-0800"));
        assert!(!has_tz("2026-01-01T00:00:00"));
        assert!(!has_tz("2026-01-01"));
    }

    #[test]
    fn permissions_are_the_ten_legacy_ones() {
        assert_eq!(PERMISSIONS.len(), 10);
        assert!(PERMISSIONS.contains(&"exemptions:manage"));
    }
}
