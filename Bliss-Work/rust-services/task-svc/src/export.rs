//! `GET /api/v1/tasks/export`, ported from `services/task-svc/app/routes/tasks_export.py`.
//!
//! The caller's assignment rows (scope `sent`, `received` or `all`, default `all`) with an optional
//! `[from, to)` window on `assigned_at`, newest first, at most 5000 rows, each row's title, description
//! and review decrypted. Order of checks (FastAPI): authentication, then `scope` (422 `scope must be one
//! of: sent, received, all`), then `from`, then `to` (422 `<field> must be ISO-8601`); these are
//! `HTTPException(422, detail=<text>)`, so the body is the canonical error shape with that message and no
//! `details`.
//!
//! `from`/`to` follow `datetime.fromisoformat(value.replace("Z", "+00:00"))` (Python 3.13 rules, see
//! [`crate::calendar::parse_iso_datetime`]); a value without an offset is read as UTC (the legacy
//! container's local zone, which is how asyncpg encoded a naive `datetime`). The parsed instant is handed
//! to PostgreSQL as UTC text, so the range comparison itself is PostgreSQL's (owner decision D-C1).
//!
//! RATE LIMIT (owner decision D-06 open): the route's own `15/minute` per-user budget is applied by
//! `middleware::rate_limit_middleware` (`limit_for`), legacy numbers and scope, not slowapi bucket keys.
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use bliss_db::Tenant;
use bliss_error::ApiError;
use serde::Serialize;
use sqlx::Row;
use uuid::Uuid;

use crate::app::{AppState, authenticated, internal_db_error, parse_org, parse_user};
use crate::calendar;
use crate::comments::{bearer, last_param, python_iso, timestamp_text};

/// Hard cap on exported rows (each row decrypts title, description and review).
pub const MAX_EXPORT_ROWS: i64 = 5000;

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TaskExportRow {
    pub task_id: String,
    pub title: String,
    pub description: String,
    pub allocated_by_id: String,
    pub allocated_by_username: String,
    pub allocated_to_id: String,
    pub allocated_to_username: String,
    pub status: String,
    pub allocated_at: String,
    pub acknowledged_at: Option<String>,
    pub ignored_at: Option<String>,
    pub completed_at: Option<String>,
    pub left_at: Option<String>,
    pub time_taken_seconds: Option<i64>,
    pub reviewed_at: Option<String>,
    pub review: Option<String>,
    pub review_rating: Option<i16>,
    pub deadline_at: Option<String>,
    pub missed_at: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Sent,
    Received,
    All,
}

impl Scope {
    /// `scope not in _SCOPES` is a 422 HTTPException.
    pub fn parse(value: Option<&str>) -> Result<Self, ApiError> {
        match value.unwrap_or("all") {
            "sent" => Ok(Self::Sent),
            "received" => Ok(Self::Received),
            "all" => Ok(Self::All),
            _ => Err(ApiError::new(
                422,
                "scope must be one of: sent, received, all",
            )),
        }
    }

    /// `scope_sql`, with the caller bound at `$2`.
    pub fn sql(self) -> &'static str {
        match self {
            Self::Sent => "t.sender_id = $2",
            Self::Received => "ta.assignee_id = $2",
            Self::All => "(t.sender_id = $2 OR ta.assignee_id = $2)",
        }
    }
}

/// `_parse_dt`: `None` when the parameter is absent; the UTC text PostgreSQL parses otherwise; 422
/// `<field> must be ISO-8601` for anything `fromisoformat` rejects.
pub fn parse_bound(value: Option<&str>, field: &str) -> Result<Option<String>, ApiError> {
    let Some(value) = value else { return Ok(None) };
    calendar::parse_iso_datetime(&value.replace('Z', "+00:00"))
        .map(|parsed| Some(parsed.canonical_utc()))
        .ok_or_else(|| ApiError::new(422, format!("{field} must be ISO-8601")))
}

/// The export SQL for the given scope and bounds. Parameters: `$1` org, `$2` caller, `$3` limit, then
/// `from` and `to` (as many as present, in that order).
pub fn export_sql(scope: Scope, has_from: bool, has_to: bool) -> String {
    let mut date_sql = String::new();
    let mut next = 4;
    if has_from {
        date_sql.push_str(&format!(
            " AND ta.assigned_at >= CAST(${next} AS timestamptz)"
        ));
        next += 1;
    }
    if has_to {
        date_sql.push_str(&format!(
            " AND ta.assigned_at < CAST(${next} AS timestamptz)"
        ));
    }
    format!(
        "SELECT t.id, t.org_id, t.title_enc, t.description_enc, t.sender_id, ta.assignee_id, ta.status::text AS status, \
                {assigned} AS assigned_at, {acknowledged} AS acknowledged_at, {ignored} AS ignored_at, \
                {completed} AS completed_at, {left} AS left_at, {missed} AS missed_at, {deadline} AS deadline_at, \
                {reviewed} AS reviewed_at, ta.review_enc, ta.review_rating, \
                CASE WHEN ta.completed_at IS NOT NULL \
                     THEN EXTRACT(EPOCH FROM (ta.completed_at - ta.assigned_at))::bigint END AS time_taken_seconds, \
                COALESCE(ups.username, '') AS sender_username, COALESCE(upa.username, '') AS assignee_username \
         FROM task_assignees ta \
         JOIN tasks t ON t.id = ta.task_id \
         LEFT JOIN user_projection ups ON ups.user_id = t.sender_id AND ups.org_id = t.org_id \
         LEFT JOIN user_projection upa ON upa.user_id = ta.assignee_id AND upa.org_id = ta.org_id \
         WHERE ta.org_id = $1 AND {scope}{date_sql} \
         ORDER BY ta.assigned_at DESC, ta.assignee_id, t.id LIMIT $3",
        assigned = timestamp_text("ta.assigned_at"),
        acknowledged = timestamp_text("ta.acknowledged_at"),
        ignored = timestamp_text("ta.ignored_at"),
        completed = timestamp_text("ta.completed_at"),
        left = timestamp_text("ta.left_at"),
        missed = timestamp_text("ta.missed_at"),
        deadline = timestamp_text("t.deadline_at"),
        reviewed = timestamp_text("ta.reviewed_at"),
        scope = scope.sql(),
    )
}

pub async fn export_tasks(
    State(state): State<AppState>,
    Query(params): Query<Vec<(String, String)>>,
    headers: HeaderMap,
) -> Result<Json<Vec<TaskExportRow>>, ApiError> {
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "GET", None)
            .await,
    )?;
    let scope = Scope::parse(last_param(&params, "scope"))?;
    let from = parse_bound(last_param(&params, "from"), "from")?;
    let to = parse_bound(last_param(&params, "to"), "to")?;
    let org = parse_org(&principal.org_id)?;
    let me = parse_user(&principal.user_id)?;

    let sql = export_sql(scope, from.is_some(), to.is_some());
    let mut query = sqlx::query(&sql)
        .bind(org.as_uuid())
        .bind(me.as_uuid())
        .bind(MAX_EXPORT_ROWS);
    if let Some(from) = &from {
        query = query.bind(from);
    }
    if let Some(to) = &to {
        query = query.bind(to);
    }
    let mut tx = state
        .db
        .begin(Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin export", error))?;
    let rows = query
        .fetch_all(tx.conn())
        .await
        .map_err(|error| internal_db_error("export tasks", error))?;
    let read = |error: sqlx::Error| internal_db_error("read export row", error);
    let iso = |row: &sqlx::postgres::PgRow, column: &str| -> Result<Option<String>, ApiError> {
        let value: Option<String> = row.try_get(column).map_err(read)?;
        Ok(value.map(|text| python_iso(&text)))
    };
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        let row_org: Uuid = row.try_get("org_id").map_err(read)?;
        let org_text = row_org.to_string();
        let review_enc: Option<Vec<u8>> = row.try_get("review_enc").map_err(read)?;
        let title_enc: Option<Vec<u8>> = row.try_get("title_enc").map_err(read)?;
        let description_enc: Option<Vec<u8>> = row.try_get("description_enc").map_err(read)?;
        let review = match &review_enc {
            Some(blob) => state
                .cryptor
                .decrypt(&mut tx, &org_text, Some(blob))
                .await
                .map_err(|error| internal_db_error("decrypt export review", error))?,
            None => None,
        };
        out.push(TaskExportRow {
            task_id: row.try_get::<Uuid, _>("id").map_err(read)?.to_string(),
            title: state
                .cryptor
                .decrypt(&mut tx, &org_text, title_enc.as_deref())
                .await
                .map_err(|error| internal_db_error("decrypt export title", error))?
                .unwrap_or_default(),
            description: state
                .cryptor
                .decrypt(&mut tx, &org_text, description_enc.as_deref())
                .await
                .map_err(|error| internal_db_error("decrypt export description", error))?
                .unwrap_or_default(),
            allocated_by_id: row
                .try_get::<Uuid, _>("sender_id")
                .map_err(read)?
                .to_string(),
            allocated_by_username: row.try_get("sender_username").map_err(read)?,
            allocated_to_id: row
                .try_get::<Uuid, _>("assignee_id")
                .map_err(read)?
                .to_string(),
            allocated_to_username: row.try_get("assignee_username").map_err(read)?,
            status: row.try_get("status").map_err(read)?,
            allocated_at: iso(row, "assigned_at")?.unwrap_or_default(),
            acknowledged_at: iso(row, "acknowledged_at")?,
            ignored_at: iso(row, "ignored_at")?,
            completed_at: iso(row, "completed_at")?,
            left_at: iso(row, "left_at")?,
            time_taken_seconds: row.try_get("time_taken_seconds").map_err(read)?,
            reviewed_at: iso(row, "reviewed_at")?,
            review,
            review_rating: row.try_get("review_rating").map_err(read)?,
            deadline_at: iso(row, "deadline_at")?,
            missed_at: iso(row, "missed_at")?,
        });
    }
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit export", error))?;
    Ok(Json(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_defaults_to_all_and_rejects_others_with_the_legacy_text() {
        assert_eq!(Scope::parse(None).unwrap(), Scope::All);
        assert_eq!(Scope::parse(Some("sent")).unwrap(), Scope::Sent);
        let error = Scope::parse(Some("everything")).unwrap_err();
        assert_eq!(error.status(), 422);
        assert_eq!(
            error.body("")["error"]["message"],
            "scope must be one of: sent, received, all"
        );
        assert_eq!(error.body("")["error"]["code"], "validation_error");
    }

    #[test]
    fn bounds_accept_python_iso_forms_and_become_utc() {
        assert_eq!(parse_bound(None, "from").unwrap(), None);
        assert_eq!(
            parse_bound(Some("2026-11-01T00:00:00Z"), "from")
                .unwrap()
                .unwrap(),
            "2026-11-01 00:00:00.000000+00:00"
        );
        assert_eq!(
            parse_bound(Some("2026-11-01T05:30:00+05:30"), "to")
                .unwrap()
                .unwrap(),
            "2026-11-01 00:00:00.000000+00:00"
        );
        // A bare date and a naive datetime are read as UTC.
        assert_eq!(
            parse_bound(Some("2026-11-01"), "from").unwrap().unwrap(),
            "2026-11-01 00:00:00.000000+00:00"
        );
        assert_eq!(
            parse_bound(Some("2026-11-01T12:00"), "from")
                .unwrap()
                .unwrap(),
            "2026-11-01 12:00:00.000000+00:00"
        );
        for bad in ["", "yesterday", "2026-13-01", "2026-11-01T25:00:00Z"] {
            let error = parse_bound(Some(bad), "to").unwrap_err();
            assert_eq!(
                error.body("")["error"]["message"],
                "to must be ISO-8601",
                "{bad:?}"
            );
        }
    }

    #[test]
    fn sql_numbers_its_optional_bounds_after_the_limit() {
        let sql = export_sql(Scope::Sent, true, true);
        assert!(sql.contains("ta.assigned_at >= CAST($4 AS timestamptz)"));
        assert!(sql.contains("ta.assigned_at < CAST($5 AS timestamptz)"));
        assert!(sql.contains("t.sender_id = $2") && sql.contains("LIMIT $3"));
        let only_to = export_sql(Scope::All, false, true);
        assert!(only_to.contains("ta.assigned_at < CAST($4 AS timestamptz)"));
        assert!(!only_to.contains("$5"));
    }
}
