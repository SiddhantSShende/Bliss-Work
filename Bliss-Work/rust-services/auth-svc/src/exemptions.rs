//! Exemption policy core (`app/admin/exemptions.py`, `app/admin/internal.py`): serialization, precedence and the enforcement check that
//! billing-svc calls (`POST /internal/v1/admin/exemptions/check`, contract matched to `rust-services/billing-svc/src/exemptions.rs`).
//!
//! Policy: `feature > module > user > workspace`; the most specific LIVE exemption wins; with `consume=true` a usage slot is taken atomically
//! (`UPDATE ... RETURNING usage_count`; a concurrent exhaustion makes the candidate be skipped, not failed). Missing context skips a level.
//! A malformed `userId`/`workspaceId` is a 400 (`<field> must be a valid UUID`), never a database 500.
//!
//! Request: `{userId?, workspaceId?, moduleKey?, featureKey?, consume=false}` with at least one target (422 `Value error, at least one of userId,
//! workspaceId, moduleKey, featureKey is required`). Response: `{"exempt": bool, "exemption": <serialized + precedence + precedencePolicy>|null,
//! "precedence": "feature > module > user > workspace"}`. `X-Internal-Token` (fail closed) is checked BEFORE the body is validated.
//!
//! NOT here (remaining, admin panel): list/stats/create/revoke/audit of exemptions (`/admin/v1/exemptions*`).
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use bliss_db::Tx;
use serde_json::{Value, json};
use sqlx::Row;

use crate::dbx;
use crate::error::{ApiErr, ApiResult, FieldIssue};
use crate::state::AppState;
use crate::validate::{Fields, parse_optional};

pub const PRECEDENCE_LABEL: &str = "feature > module > user > workspace";

/// `_STATUS_SQL`.
pub const STATUS_SQL: &str = "CASE WHEN revoked_at IS NOT NULL THEN 'revoked' WHEN expires_at IS NOT NULL AND expires_at <= now() THEN 'expired' \
    WHEN usage_limit IS NOT NULL AND usage_count >= usage_limit THEN 'exhausted' WHEN starts_at > now() THEN 'scheduled' ELSE 'active' END";

/// `_LIVE_SQL`.
pub const LIVE_SQL: &str = "revoked_at IS NULL AND starts_at <= now() AND (expires_at IS NULL OR expires_at > now()) AND (usage_limit IS NULL OR usage_count < usage_limit)";

pub fn precedence(scope: &str) -> i64 {
    match scope {
        "feature" => 0,
        "module" => 1,
        "user" => 2,
        _ => 3,
    }
}

/// The columns [`serialize`] needs, with timestamps rendered as Python `isoformat()` (`+00:00`).
pub fn serialize_columns() -> String {
    format!(
        "id::text AS id, scope, user_id::text AS user_id, workspace_id::text AS workspace_id, module_key, feature_key, {} AS starts_at, {} AS expires_at, \
         usage_limit, usage_count, reason, {STATUS_SQL} AS status, created_by::text AS created_by, created_by_email, approved_by::text AS approved_by, approved_by_email, \
         {} AS approved_at, revoked_by::text AS revoked_by, {} AS revoked_at, revoke_reason, {} AS created_at, {} AS updated_at",
        dbx::isoformat("starts_at"),
        dbx::isoformat("expires_at"),
        dbx::isoformat("approved_at"),
        dbx::isoformat("revoked_at"),
        dbx::isoformat("created_at"),
        dbx::isoformat("updated_at")
    )
}

/// `serialize_exemption` over a row of [`serialize_columns`].
pub fn serialize(
    row: &sqlx::postgres::PgRow,
    usage_count_override: Option<i64>,
) -> Result<Value, sqlx::Error> {
    let scope: String = row.try_get("scope")?;
    let s = |c: &str| row.try_get::<Option<String>, _>(c);
    let (user_id, workspace_id, module_key, feature_key) = (
        s("user_id")?,
        s("workspace_id")?,
        s("module_key")?,
        s("feature_key")?,
    );
    let target = match scope.as_str() {
        "user" => user_id.clone(),
        "workspace" => workspace_id.clone(),
        "module" => module_key.clone(),
        "feature" => Some(format!(
            "{}:{}",
            module_key.clone().unwrap_or_default(),
            feature_key.clone().unwrap_or_default()
        )),
        _ => None,
    };
    let usage_limit: Option<i64> = row
        .try_get::<Option<i32>, _>("usage_limit")
        .map(|v| v.map(i64::from))
        .or_else(|_| row.try_get::<Option<i64>, _>("usage_limit"))?;
    let usage_count = match usage_count_override {
        Some(c) => c,
        None => row
            .try_get::<Option<i32>, _>("usage_count")
            .map(|v| v.map(i64::from))
            .or_else(|_| row.try_get::<Option<i64>, _>("usage_count"))?
            .unwrap_or(0),
    };
    Ok(json!({
        "id": row.try_get::<String, _>("id")?, "scope": scope, "target": target,
        "userId": user_id, "workspaceId": workspace_id, "moduleKey": module_key, "featureKey": feature_key,
        "startsAt": s("starts_at")?, "expiresAt": s("expires_at")?, "usageLimit": usage_limit, "usageCount": usage_count,
        "reason": s("reason")?, "status": s("status")?, "createdBy": s("created_by")?, "createdByEmail": s("created_by_email")?,
        "approvedBy": s("approved_by")?, "approvedByEmail": s("approved_by_email")?, "approvedAt": s("approved_at")?,
        "revokedBy": s("revoked_by")?, "revokedAt": s("revoked_at")?, "revokeReason": s("revoke_reason")?,
        "createdAt": s("created_at")?, "updatedAt": s("updated_at")?,
    }))
}

fn uuid_value(value: Option<&str>, field: &str) -> ApiResult<Option<String>> {
    match value {
        None => Ok(None),
        Some(v) => uuid::Uuid::parse_str(v)
            .map(|u| Some(u.hyphenated().to_string()))
            .map_err(|_| ApiErr::bad_request(format!("{field} must be a valid UUID"))),
    }
}

/// `effective_exemption`: the most specific live exemption (and consume a slot when asked), else `None`.
pub async fn effective_exemption(
    tx: &mut Tx,
    user_id: Option<&str>,
    workspace_id: Option<&str>,
    module_key: Option<&str>,
    feature_key: Option<&str>,
    consume: bool,
) -> ApiResult<Option<Value>> {
    let user_id = uuid_value(user_id.filter(|v| !v.is_empty()), "user_id")?;
    let workspace_id = uuid_value(workspace_id.filter(|v| !v.is_empty()), "workspace_id")?;
    let module_key = module_key
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned);
    let feature_key = feature_key
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned);

    // (scope, WHERE fragment, binds) in precedence order.
    let mut candidates: Vec<(&str, &str, Vec<String>)> = Vec::new();
    if let (Some(m), Some(f)) = (&module_key, &feature_key) {
        candidates.push((
            "feature",
            "scope = 'feature' AND module_key = $1 AND feature_key = $2",
            vec![m.clone(), f.clone()],
        ));
    }
    if let Some(m) = &module_key {
        candidates.push((
            "module",
            "scope = 'module' AND module_key = $1",
            vec![m.clone()],
        ));
    }
    if let Some(u) = &user_id {
        candidates.push((
            "user",
            "scope = 'user' AND user_id = $1::uuid",
            vec![u.clone()],
        ));
    }
    if let Some(w) = &workspace_id {
        candidates.push((
            "workspace",
            "scope = 'workspace' AND workspace_id = $1::uuid",
            vec![w.clone()],
        ));
    }
    for (scope, clause, binds) in candidates {
        let sql = format!(
            "SELECT {} FROM admin_exemptions WHERE {clause} AND {LIVE_SQL} ORDER BY approved_at ASC LIMIT 1",
            serialize_columns()
        );
        let mut query = sqlx::query(&sql);
        for b in &binds {
            query = query.bind(b);
        }
        let Some(row) = query.fetch_optional(tx.conn()).await? else {
            continue;
        };
        let mut consumed_count: Option<i64> = None;
        if consume {
            let id: String = row.try_get("id")?;
            let updated: Option<i64> = sqlx::query_scalar(
                "UPDATE admin_exemptions SET usage_count = usage_count + 1, updated_at = now() WHERE id = $1::uuid AND revoked_at IS NULL AND starts_at <= now() \
                 AND (expires_at IS NULL OR expires_at > now()) AND (usage_limit IS NULL OR usage_count < usage_limit) RETURNING usage_count::bigint",
            )
            .bind(&id)
            .fetch_optional(tx.conn())
            .await?;
            match updated {
                None => continue,
                Some(c) => consumed_count = Some(c),
            }
        }
        let mut out = serialize(&row, consumed_count)?;
        out["precedence"] = json!(precedence(scope));
        out["precedencePolicy"] = json!(PRECEDENCE_LABEL);
        return Ok(Some(out));
    }
    Ok(None)
}

/// `POST /internal/v1/admin/exemptions/check`.
pub async fn check_exemption_internal(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    let provided = headers
        .get(bliss_internal_auth::HEADER)
        .and_then(|v| v.to_str().ok());
    if !bliss_internal_auth::matches(provided, &state.settings.internal_token) {
        return Err(ApiErr::unauthorized("bad internal token"));
    }
    let Some(object) = parse_optional(&body)? else {
        return Err(ApiErr::validation(vec![FieldIssue::new(
            "missing",
            &["body"],
            "Field required",
        )]));
    };
    let mut f = Fields::from_object(object);
    let user = f.str_opt("userId", 0, usize::MAX);
    let workspace = f.str_opt("workspaceId", 0, usize::MAX);
    let module = f.str_opt("moduleKey", 0, usize::MAX);
    let feature = f.str_opt("featureKey", 0, usize::MAX);
    let consume = match f.raw("consume").cloned() {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => b,
        Some(_) => {
            f.push(FieldIssue::new(
                "bool_type",
                &["body", "consume"],
                "Input should be a valid boolean",
            ));
            false
        }
    };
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
    tx.commit().await?;
    Ok(Json(
        json!({"exempt": found.is_some(), "exemption": found, "precedence": PRECEDENCE_LABEL}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precedence_order_is_feature_module_user_workspace() {
        assert!(precedence("feature") < precedence("module"));
        assert!(precedence("module") < precedence("user"));
        assert!(precedence("user") < precedence("workspace"));
    }

    #[test]
    fn bad_uuid_is_a_400_with_the_field_name() {
        assert_eq!(
            uuid_value(Some("x"), "user_id").unwrap_err().message,
            "user_id must be a valid UUID"
        );
        assert_eq!(uuid_value(None, "user_id").expect("ok"), None);
    }
}
