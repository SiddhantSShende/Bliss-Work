//! Caller-as-assignee and caller-as-sender task reads, ported from `services/task-svc/app/routes/
//! tasks_read.py`: `GET /tasks/inbox`, `/tasks/sticky`, `/tasks/assigned`, `/tasks/{id}/detail` and
//! `/tasks/sent`.
//!
//! This REPLACES the earlier simplified `/tasks/inbox` (a flat `TaskDto` with six fields and no
//! pagination), which did not match the legacy contract: the legacy inbox is the same `StickyTaskDTO`
//! list as `/tasks/sticky`, with `limit` (1..=100, default 50) and `offset` (>= 0) query parameters.
//!
//! Behaviour preserved:
//! * Ordering is `assigned_at DESC, task_id DESC` (the task id breaks ties: a bulk assignment shares one
//!   `assigned_at`, and without a total order OFFSET pages skip or repeat rows). `/tasks/sent` pages by
//!   TASK (`created_at DESC, id DESC`), then hydrates every assignee row of those tasks, so one task's
//!   assignees never split across pages.
//! * A sender never sees an assignee who ignored the task (`sender_dismissed`) unless `includeIgnored` is
//!   passed (the alias is exactly `includeIgnored`; `include_ignored` is not accepted).
//! * `/tasks/{id}/detail` resolves one task for the caller-as-assignee at ANY status (terminal tasks
//!   opened from the unified inbox must not 404). An id PostgreSQL cannot parse is an unhandled driver
//!   error in the legacy service (HTTP 500), so it is here too.
//! * `channelId` is the first channel in `task_channels` (`created_at, channel_id`); `participants` is the
//!   per-task assignee list as `{userId, username, displayName, status}` ordered by `assigned_at,
//!   assignee_id`; `actions` derives from the caller's status.
//! * Decryption failures are 500s, as in the legacy handlers. The legacy list path warms DEK versions and
//!   decrypts in one off-loop batch; per-row decryption here yields identical plaintext (same key
//!   selection and AAD) and is not a behaviour difference.
//!
//! Field order of every DTO below is the pydantic declaration order (the differential tests compare it).
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use bliss_db::{Tenant, Tx};
use bliss_error::{ApiError, FieldError, Loc};
use serde::Serialize;
use serde_json::{Map, Value, json};
use sqlx::Row;
use sqlx::postgres::PgRow;
use uuid::Uuid;

use crate::app::{AppState, TaskCryptor, authenticated, internal_db_error, parse_org, parse_user};
use crate::comments::{bearer, last_param, limit_value, parse_uuid, python_iso, timestamp_text};

const DEFAULT_LIMIT: i64 = 50;
const MAX_LIMIT: i64 = 100;
const ACTIVE: [&str; 2] = ["SENT", "ACKNOWLEDGED"];
const ALL_STATUSES: [&str; 6] = [
    "SENT",
    "ACKNOWLEDGED",
    "IGNORED",
    "COMPLETED",
    "LEFT",
    "MISSED",
];

/// `actions_for` in `schemas.py`.
pub(crate) fn actions_for(status: &str) -> Vec<&'static str> {
    match status {
        "SENT" => vec!["ACKNOWLEDGE", "IGNORE"],
        "ACKNOWLEDGED" => vec!["COMPLETE", "LEAVE"],
        _ => Vec::new(),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StickyTask {
    pub task_id: String,
    pub org_id: String,
    pub title: String,
    pub description: String,
    pub project_id: Option<String>,
    pub channel_id: Option<String>,
    pub sender_id: String,
    pub sender_username: String,
    pub sender_display_name: String,
    pub my_status: String,
    pub actions: Vec<&'static str>,
    pub status_version: i32,
    pub assigned_at: Option<String>,
    pub acknowledged_at: Option<String>,
    pub completed_at: Option<String>,
    pub ignored_at: Option<String>,
    pub left_at: Option<String>,
    pub reviewed_at: Option<String>,
    pub review: Option<String>,
    pub review_rating: Option<i16>,
    pub deadline_at: Option<String>,
    pub missed_at: Option<String>,
    pub reassign_count: i32,
    pub reassigned_at: Option<String>,
    pub participants: Value,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SentAssignee {
    pub assignee_id: String,
    pub assignee_username: String,
    pub status: String,
    pub assigned_at: Option<String>,
    pub acknowledged_at: Option<String>,
    pub completed_at: Option<String>,
    pub ignored_at: Option<String>,
    pub left_at: Option<String>,
    pub reviewed_at: Option<String>,
    pub review: Option<String>,
    pub review_rating: Option<i16>,
    pub missed_at: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SentTask {
    pub task_id: String,
    pub title: String,
    pub description: String,
    pub created_at: Option<String>,
    pub project_id: Option<String>,
    pub deadline_at: Option<String>,
    pub assignees: Vec<SentAssignee>,
    pub participants: Vec<Value>,
}

// ---------------------------------------------------------------------------------------------
// Query parameters (FastAPI shapes)
// ---------------------------------------------------------------------------------------------

pub(crate) fn offset_value(params: &[(String, String)]) -> Result<i64, FieldError> {
    let Some(raw) = last_param(params, "offset") else {
        return Ok(0);
    };
    let loc = || vec![Loc::from("query"), Loc::from("offset")];
    let Ok(value) = raw.trim().parse::<i64>() else {
        return Err(FieldError::new(
            "int_parsing",
            loc(),
            "Input should be a valid integer, unable to parse string as an integer",
            json!(raw),
        ));
    };
    if value < 0 {
        let mut ctx = Map::new();
        ctx.insert("ge".to_owned(), json!(0));
        return Err(FieldError::new(
            "greater_than_equal",
            loc(),
            "Input should be greater than or equal to 0",
            json!(raw),
        )
        .with_ctx(ctx));
    }
    Ok(value)
}

/// pydantic lax `bool` from a query string.
fn include_ignored_value(params: &[(String, String)]) -> Result<bool, FieldError> {
    let Some(raw) = last_param(params, "includeIgnored") else {
        return Ok(false);
    };
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "t" | "yes" | "y" | "on" => Ok(true),
        "0" | "false" | "f" | "no" | "n" | "off" => Ok(false),
        _ => Err(FieldError::new(
            "bool_parsing",
            vec![Loc::from("query"), Loc::from("includeIgnored")],
            "Input should be a valid boolean, unable to interpret input",
            json!(raw),
        )),
    }
}

/// FastAPI validates every declared query parameter and reports all failures in ONE 422, in declaration
/// order (`limit`, `offset`, then `includeIgnored` where the route has it).
fn page_params(params: &[(String, String)]) -> Result<(i64, i64), ApiError> {
    let limit = limit_value(params, DEFAULT_LIMIT, MAX_LIMIT);
    let offset = offset_value(params);
    match (limit, offset) {
        (Ok(limit), Ok(offset)) => Ok((limit, offset)),
        (limit, offset) => Err(ApiError::validation(
            &[limit.err(), offset.err()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>(),
        )),
    }
}

fn sent_params(params: &[(String, String)]) -> Result<(i64, i64, bool), ApiError> {
    let limit = limit_value(params, DEFAULT_LIMIT, MAX_LIMIT);
    let offset = offset_value(params);
    let flag = include_ignored_value(params);
    match (limit, offset, flag) {
        (Ok(limit), Ok(offset), Ok(flag)) => Ok((limit, offset, flag)),
        (limit, offset, flag) => Err(ApiError::validation(
            &[limit.err(), offset.err(), flag.err()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>(),
        )),
    }
}

// ---------------------------------------------------------------------------------------------
// Shared pieces
// ---------------------------------------------------------------------------------------------

/// Timestamp columns are fetched as text (no date-time crate; owner decision D-C1) and rendered with
/// Python's `isoformat()`.
fn ts(column: &str, alias: &str) -> String {
    format!("{} AS {alias}", timestamp_text(column))
}

fn opt_iso(row: &PgRow, column: &str) -> Result<Option<String>, ApiError> {
    let value: Option<String> = row
        .try_get(column)
        .map_err(|error| internal_db_error("read timestamp", error))?;
    Ok(value.as_deref().map(python_iso))
}

fn get<'r, T>(row: &'r PgRow, column: &str) -> Result<T, ApiError>
where
    T: sqlx::Decode<'r, sqlx::Postgres> + sqlx::Type<sqlx::Postgres>,
{
    row.try_get(column)
        .map_err(|error| internal_db_error("read task row", error))
}

async fn decrypt(
    cryptor: &TaskCryptor,
    tx: &mut Tx,
    org: &str,
    blob: Option<Vec<u8>>,
) -> Result<Option<String>, ApiError> {
    cryptor
        .decrypt(tx, org, blob.as_deref())
        .await
        .map_err(|error| internal_db_error("decrypt task field", error))
}

fn sticky_select() -> String {
    format!(
        "SELECT t.id, t.org_id, t.title_enc, t.description_enc, t.project_id, t.sender_id, \
                CAST(ta.status AS text) AS status, ta.status_version, {assigned}, {acknowledged}, \
                {completed}, {ignored}, {left}, {reviewed}, ta.review_enc, ta.review_rating, {missed}, \
                {deadline}, ta.reassign_count, {reassigned}, \
                COALESCE(up.username, '') AS sender_username, \
                COALESCE(up.display_name, '') AS sender_display_name, \
                (SELECT tc.channel_id FROM task_channels tc \
                   WHERE tc.task_id = t.id AND tc.org_id = t.org_id \
                   ORDER BY tc.created_at, tc.channel_id LIMIT 1) AS channel_id, \
                CAST(COALESCE((SELECT json_agg(json_build_object(\
                  'userId', p.assignee_id, 'username', COALESCE(pu.username, ''), \
                  'displayName', COALESCE(pu.display_name, ''), 'status', p.status) \
                  ORDER BY p.assigned_at, p.assignee_id) \
                  FROM task_assignees p LEFT JOIN user_projection pu \
                    ON pu.user_id = p.assignee_id AND pu.org_id = p.org_id \
                  WHERE p.task_id = ta.task_id AND p.org_id = ta.org_id), '[]'::json) AS text) AS participants \
         FROM task_assignees ta \
         JOIN tasks t ON t.id = ta.task_id \
         LEFT JOIN user_projection up ON up.user_id = t.sender_id AND up.org_id = t.org_id ",
        assigned = ts("ta.assigned_at", "assigned_at"),
        acknowledged = ts("ta.acknowledged_at", "acknowledged_at"),
        completed = ts("ta.completed_at", "completed_at"),
        ignored = ts("ta.ignored_at", "ignored_at"),
        left = ts("ta.left_at", "left_at"),
        reviewed = ts("ta.reviewed_at", "reviewed_at"),
        missed = ts("ta.missed_at", "missed_at"),
        deadline = ts("t.deadline_at", "deadline_at"),
        reassigned = ts("ta.reassigned_at", "reassigned_at"),
    )
}

async fn sticky_from_row(
    cryptor: &TaskCryptor,
    tx: &mut Tx,
    row: &PgRow,
) -> Result<StickyTask, ApiError> {
    let org: Uuid = get(row, "org_id")?;
    let org_text = org.to_string();
    let title = decrypt(cryptor, tx, &org_text, get(row, "title_enc")?).await?;
    let description = decrypt(cryptor, tx, &org_text, get(row, "description_enc")?).await?;
    let review_enc: Option<Vec<u8>> = get(row, "review_enc")?;
    let review = if review_enc.is_some() {
        decrypt(cryptor, tx, &org_text, review_enc).await?
    } else {
        None
    };
    let status: String = get(row, "status")?;
    let project_id: Option<Uuid> = get(row, "project_id")?;
    let channel_id: Option<Uuid> = get(row, "channel_id")?;
    let participants: String = get(row, "participants")?;
    let task: Uuid = get(row, "id")?;
    let sender: Uuid = get(row, "sender_id")?;
    Ok(StickyTask {
        task_id: task.to_string(),
        org_id: org_text,
        title: title.unwrap_or_default(),
        description: description.unwrap_or_default(),
        project_id: project_id.map(|value| value.to_string()),
        channel_id: channel_id.map(|value| value.to_string()),
        sender_id: sender.to_string(),
        sender_username: get(row, "sender_username")?,
        sender_display_name: get(row, "sender_display_name")?,
        actions: actions_for(&status),
        my_status: status,
        status_version: get(row, "status_version")?,
        assigned_at: opt_iso(row, "assigned_at")?,
        acknowledged_at: opt_iso(row, "acknowledged_at")?,
        completed_at: opt_iso(row, "completed_at")?,
        ignored_at: opt_iso(row, "ignored_at")?,
        left_at: opt_iso(row, "left_at")?,
        reviewed_at: opt_iso(row, "reviewed_at")?,
        review,
        review_rating: get(row, "review_rating")?,
        deadline_at: opt_iso(row, "deadline_at")?,
        missed_at: opt_iso(row, "missed_at")?,
        reassign_count: get(row, "reassign_count")?,
        reassigned_at: opt_iso(row, "reassigned_at")?,
        participants: serde_json::from_str(&participants)
            .map_err(|error| internal_db_error("decode participants", error))?,
    })
}

async fn sticky_list(
    state: &AppState,
    headers: &HeaderMap,
    params: &[(String, String)],
    statuses: &[&str],
) -> Result<Json<Vec<StickyTask>>, ApiError> {
    let principal = authenticated(state.auth.verify_bearer(bearer(headers), "GET", None).await)?;
    let (limit, offset) = page_params(params)?;
    let org = parse_org(&principal.org_id)?;
    let me = parse_user(&principal.user_id)?;
    let placeholders = (0..statuses.len())
        .map(|index| format!("CAST(${} AS assignee_status)", index + 3))
        .collect::<Vec<_>>()
        .join(", ");
    let limit_index = statuses.len() + 3;
    let sql = format!(
        "{}WHERE ta.org_id = $1 AND ta.assignee_id = $2 AND ta.status IN ({placeholders}) \
         ORDER BY ta.assigned_at DESC, ta.task_id DESC LIMIT ${limit_index} OFFSET ${}",
        sticky_select(),
        limit_index + 1
    );
    let mut tx = state
        .db
        .begin(Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin task read", error))?;
    let mut query = sqlx::query(&sql).bind(org.as_uuid()).bind(me.as_uuid());
    for status in statuses {
        query = query.bind(*status);
    }
    let rows = query
        .bind(limit)
        .bind(offset)
        .fetch_all(tx.conn())
        .await
        .map_err(|error| internal_db_error("list assigned tasks", error))?;
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        out.push(sticky_from_row(&state.cryptor, &mut tx, row).await?);
    }
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit task read", error))?;
    Ok(Json(out))
}

// ---------------------------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------------------------

pub async fn inbox(
    State(state): State<AppState>,
    Query(params): Query<Vec<(String, String)>>,
    headers: HeaderMap,
) -> Result<Json<Vec<StickyTask>>, ApiError> {
    sticky_list(&state, &headers, &params, &ACTIVE).await
}

pub async fn sticky(
    State(state): State<AppState>,
    Query(params): Query<Vec<(String, String)>>,
    headers: HeaderMap,
) -> Result<Json<Vec<StickyTask>>, ApiError> {
    sticky_list(&state, &headers, &params, &ACTIVE).await
}

/// All tasks assigned to the caller, any status (the frontend buckets them into views).
pub async fn assigned(
    State(state): State<AppState>,
    Query(params): Query<Vec<(String, String)>>,
    headers: HeaderMap,
) -> Result<Json<Vec<StickyTask>>, ApiError> {
    sticky_list(&state, &headers, &params, &ALL_STATUSES).await
}

pub async fn task_detail(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<StickyTask>, ApiError> {
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "GET", None)
            .await,
    )?;
    let org = parse_org(&principal.org_id)?;
    let me = parse_user(&principal.user_id)?;
    let task = parse_uuid(&task_id)?;
    let sql = format!(
        "{}WHERE ta.org_id = $1 AND ta.assignee_id = $2 AND ta.task_id = $3",
        sticky_select()
    );
    let mut tx = state
        .db
        .begin(Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin task detail", error))?;
    let row = sqlx::query(&sql)
        .bind(org.as_uuid())
        .bind(me.as_uuid())
        .bind(task)
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| internal_db_error("read task detail", error))?;
    let Some(row) = row else {
        return Err(ApiError::new(404, "task not found"));
    };
    let detail = sticky_from_row(&state.cryptor, &mut tx, &row).await?;
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit task detail", error))?;
    Ok(Json(detail))
}

pub async fn sent(
    State(state): State<AppState>,
    Query(params): Query<Vec<(String, String)>>,
    headers: HeaderMap,
) -> Result<Json<Vec<SentTask>>, ApiError> {
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "GET", None)
            .await,
    )?;
    let (limit, offset, include_ignored) = sent_params(&params)?;
    let org = parse_org(&principal.org_id)?;
    let me = parse_user(&principal.user_id)?;
    let mut tx = state
        .db
        .begin(Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin sent tasks", error))?;
    // Page the distinct task ids, then hydrate each with all its assignee rows.
    let task_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT t.id FROM tasks t \
          WHERE t.org_id = $1 AND t.sender_id = $2 \
            AND EXISTS (SELECT 1 FROM task_assignees ta \
                         WHERE ta.task_id = t.id AND ($3 OR ta.sender_dismissed = false)) \
          ORDER BY t.created_at DESC, t.id DESC LIMIT $4 OFFSET $5",
    )
    .bind(org.as_uuid())
    .bind(me.as_uuid())
    .bind(include_ignored)
    .bind(limit)
    .bind(offset)
    .fetch_all(tx.conn())
    .await
    .map_err(|error| internal_db_error("page sent tasks", error))?;
    if task_ids.is_empty() {
        tx.commit()
            .await
            .map_err(|error| internal_db_error("commit sent tasks", error))?;
        return Ok(Json(Vec::new()));
    }
    let sql = format!(
        "SELECT t.id, t.org_id, t.title_enc, t.description_enc, t.project_id, {created}, {deadline}, \
                ta.assignee_id, CAST(ta.status AS text) AS status, {assigned}, {acknowledged}, \
                {completed}, {ignored}, {left}, {missed}, {reviewed}, ta.review_enc, ta.review_rating, \
                COALESCE(up.username, '') AS assignee_username, \
                COALESCE(up.display_name, '') AS assignee_display_name \
           FROM tasks t JOIN task_assignees ta ON ta.task_id = t.id \
           LEFT JOIN user_projection up ON up.user_id = ta.assignee_id AND up.org_id = ta.org_id \
          WHERE t.org_id = $1 AND t.sender_id = $2 AND ($3 OR ta.sender_dismissed = false) \
            AND t.id = ANY($4) \
          ORDER BY t.created_at DESC, t.id DESC, ta.assigned_at ASC",
        created = ts("t.created_at", "created_at"),
        deadline = ts("t.deadline_at", "deadline_at"),
        assigned = ts("ta.assigned_at", "assigned_at"),
        acknowledged = ts("ta.acknowledged_at", "acknowledged_at"),
        completed = ts("ta.completed_at", "completed_at"),
        ignored = ts("ta.ignored_at", "ignored_at"),
        left = ts("ta.left_at", "left_at"),
        missed = ts("ta.missed_at", "missed_at"),
        reviewed = ts("ta.reviewed_at", "reviewed_at"),
    );
    let rows = sqlx::query(&sql)
        .bind(org.as_uuid())
        .bind(me.as_uuid())
        .bind(include_ignored)
        .bind(&task_ids[..])
        .fetch_all(tx.conn())
        .await
        .map_err(|error| internal_db_error("hydrate sent tasks", error))?;

    let mut out: Vec<SentTask> = Vec::new();
    for row in &rows {
        let task: Uuid = get(row, "id")?;
        let org_text = get::<Uuid>(row, "org_id")?.to_string();
        let task_text = task.to_string();
        if out
            .last()
            .is_none_or(|current| current.task_id != task_text)
        {
            let title = decrypt(&state.cryptor, &mut tx, &org_text, get(row, "title_enc")?).await?;
            let description = decrypt(
                &state.cryptor,
                &mut tx,
                &org_text,
                get(row, "description_enc")?,
            )
            .await?;
            let project_id: Option<Uuid> = get(row, "project_id")?;
            out.push(SentTask {
                task_id: task_text,
                title: title.unwrap_or_default(),
                description: description.unwrap_or_default(),
                created_at: opt_iso(row, "created_at")?,
                project_id: project_id.map(|value| value.to_string()),
                deadline_at: opt_iso(row, "deadline_at")?,
                assignees: Vec::new(),
                participants: Vec::new(),
            });
        }
        let review_enc: Option<Vec<u8>> = get(row, "review_enc")?;
        let review = if review_enc.is_some() {
            decrypt(&state.cryptor, &mut tx, &org_text, review_enc).await?
        } else {
            None
        };
        let assignee: Uuid = get(row, "assignee_id")?;
        let username: String = get(row, "assignee_username")?;
        let status: String = get(row, "status")?;
        let display_name: String = get(row, "assignee_display_name")?;
        let Some(current) = out.last_mut() else {
            continue;
        };
        current.participants.push(json!({
            "userId": assignee.to_string(),
            "username": username,
            "displayName": display_name,
            "status": status,
        }));
        current.assignees.push(SentAssignee {
            assignee_id: assignee.to_string(),
            assignee_username: username,
            status,
            assigned_at: opt_iso(row, "assigned_at")?,
            acknowledged_at: opt_iso(row, "acknowledged_at")?,
            completed_at: opt_iso(row, "completed_at")?,
            ignored_at: opt_iso(row, "ignored_at")?,
            left_at: opt_iso(row, "left_at")?,
            reviewed_at: opt_iso(row, "reviewed_at")?,
            review,
            review_rating: get(row, "review_rating")?,
            missed_at: opt_iso(row, "missed_at")?,
        });
    }
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit sent tasks", error))?;
    Ok(Json(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    fn fields(error: &ApiError) -> Vec<Value> {
        match &error.body("")["error"]["details"]["fields"] {
            Value::Array(items) => items.clone(),
            _ => Vec::new(),
        }
    }

    #[test]
    fn actions_follow_the_callers_status() {
        assert_eq!(actions_for("SENT"), ["ACKNOWLEDGE", "IGNORE"]);
        assert_eq!(actions_for("ACKNOWLEDGED"), ["COMPLETE", "LEAVE"]);
        for terminal in ["IGNORED", "COMPLETED", "LEFT", "MISSED"] {
            assert!(actions_for(terminal).is_empty(), "{terminal}");
        }
    }

    #[test]
    fn paging_defaults_and_bounds_match_the_legacy_queries() {
        assert_eq!(page_params(&params(&[])).unwrap(), (50, 0));
        assert_eq!(
            page_params(&params(&[("limit", "100"), ("offset", "7")])).unwrap(),
            (100, 7)
        );
        assert_eq!(
            fields(&page_params(&params(&[("limit", "101")])).unwrap_err())[0]["loc"],
            json!(["query", "limit"])
        );
        assert_eq!(
            fields(&page_params(&params(&[("offset", "-1")])).unwrap_err())[0]["type"],
            "greater_than_equal"
        );
    }

    #[test]
    fn every_bad_query_parameter_is_reported_in_one_422_in_declaration_order() {
        let error = page_params(&params(&[("limit", "0"), ("offset", "x")])).unwrap_err();
        assert_eq!(error.status(), 422);
        let found = fields(&error);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0]["loc"], json!(["query", "limit"]));
        assert_eq!(found[1]["loc"], json!(["query", "offset"]));
    }

    #[test]
    fn include_ignored_uses_the_camel_case_alias_and_pydantic_boolean_words() {
        assert!(!sent_params(&params(&[])).map(|p| p.2).unwrap());
        assert!(
            !sent_params(&params(&[("include_ignored", "true")]))
                .map(|p| p.2)
                .unwrap(),
            "only the alias counts"
        );
        for yes in ["true", "TRUE", "1", "yes", "on", "t", "y"] {
            assert!(
                sent_params(&params(&[("includeIgnored", yes)]))
                    .map(|p| p.2)
                    .unwrap(),
                "{yes}"
            );
        }
        for no in ["false", "0", "no", "off", "f", "n"] {
            assert!(
                !sent_params(&params(&[("includeIgnored", no)]))
                    .map(|p| p.2)
                    .unwrap(),
                "{no}"
            );
        }
        let error = sent_params(&params(&[("includeIgnored", "maybe")])).unwrap_err();
        assert_eq!(fields(&error)[0]["type"], "bool_parsing");
    }

    #[test]
    fn sticky_json_keeps_the_pydantic_field_order() {
        let task = StickyTask {
            task_id: "t".into(),
            org_id: "o".into(),
            title: String::new(),
            description: String::new(),
            project_id: None,
            channel_id: None,
            sender_id: "s".into(),
            sender_username: String::new(),
            sender_display_name: String::new(),
            my_status: "SENT".into(),
            actions: actions_for("SENT"),
            status_version: 0,
            assigned_at: None,
            acknowledged_at: None,
            completed_at: None,
            ignored_at: None,
            left_at: None,
            reviewed_at: None,
            review: None,
            review_rating: None,
            deadline_at: None,
            missed_at: None,
            reassign_count: 0,
            reassigned_at: None,
            participants: json!([]),
        };
        let keys: Vec<String> = serde_json::to_value(&task)
            .unwrap()
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        assert_eq!(
            keys,
            [
                "taskId",
                "orgId",
                "title",
                "description",
                "projectId",
                "channelId",
                "senderId",
                "senderUsername",
                "senderDisplayName",
                "myStatus",
                "actions",
                "statusVersion",
                "assignedAt",
                "acknowledgedAt",
                "completedAt",
                "ignoredAt",
                "leftAt",
                "reviewedAt",
                "review",
                "reviewRating",
                "deadlineAt",
                "missedAt",
                "reassignCount",
                "reassignedAt",
                "participants"
            ]
        );
    }
}
