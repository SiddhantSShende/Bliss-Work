//! Task comment routes: the Rust port of `services/task-svc/app/routes/tasks_comments.py`.
//!
//! * `GET  /api/v1/tasks/{task_id}/comments`                      top-level, newest first
//! * `POST /api/v1/tasks/{task_id}/comments`                      new top-level comment
//! * `GET  /api/v1/tasks/{task_id}/comments/{comment_id}/replies` replies, oldest first
//! * `POST /api/v1/tasks/{task_id}/comments/{comment_id}/replies` new reply
//!
//! Behaviour preserved from the legacy handlers (order matters, FastAPI resolves it this way):
//! malformed JSON (422) -> authentication (401/403) -> field validation (422) -> task access
//! (404 for a missing task, another org's task, or a non-participant alike) -> cursor (400) ->
//! parent-comment check (404). Comment text is encrypted at rest with the org DEK and is NEVER put
//! on the `task.comment_created` event; the event carries ids and the member list only.
//!
//! STATUS: written without a compiler (no build is allowed on the production host). Nothing in
//! this file has been compiled, linted or executed; see `docs/migration/rust/task-svc-migration.md`.

use axum::Json;
use axum::body::{Body, to_bytes};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Request};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE;
use bliss_auth::authenticate::Principal;
use bliss_db::{Db, Tenant, Tx};
use bliss_error::{ApiError, FieldError, Loc};
use serde::Serialize;
use serde_json::{Map, Value, json};
use sqlx::Row;
use uuid::Uuid;

use crate::app::{
    AppState, TaskCryptor, authenticated, database_timestamp, enqueue_task_event,
    internal_db_error, parse_org, parse_user,
};

const TOP_LEVEL_DEFAULT_LIMIT: i64 = 3;
const TOP_LEVEL_MAX_LIMIT: i64 = 20;
const REPLIES_DEFAULT_LIMIT: i64 = 10;
const REPLIES_MAX_LIMIT: i64 = 50;
const MAX_COMMENT_LENGTH: usize = 4_000;
const MAX_BODY_BYTES: usize = 1 << 20;

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TaskCommentDto {
    pub id: String,
    pub task_id: String,
    pub parent_comment_id: Option<String>,
    pub author_id: String,
    pub author_username: String,
    pub author_display_name: String,
    pub body: String,
    pub created_at: String,
    pub updated_at: String,
    pub reply_count: i64,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TaskCommentPage {
    pub comments: Vec<TaskCommentDto>,
    pub next_cursor: Option<String>,
    pub has_more: bool,
}

// ---------------------------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------------------------

pub async fn list_comments(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    Query(params): Query<Vec<(String, String)>>,
    headers: HeaderMap,
) -> Result<Json<TaskCommentPage>, ApiError> {
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "GET", None)
            .await,
    )?;
    let limit = parse_limit(&params, TOP_LEVEL_DEFAULT_LIMIT, TOP_LEVEL_MAX_LIMIT)?;
    let cursor = last_param(&params, "cursor").filter(|value| !value.is_empty());
    comment_page(
        &state.db,
        &state.cryptor,
        &principal,
        &task_id,
        None,
        cursor,
        limit,
    )
    .await
    .map(Json)
}

pub async fn list_replies(
    State(state): State<AppState>,
    Path((task_id, comment_id)): Path<(String, String)>,
    Query(params): Query<Vec<(String, String)>>,
    headers: HeaderMap,
) -> Result<Json<TaskCommentPage>, ApiError> {
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "GET", None)
            .await,
    )?;
    let limit = parse_limit(&params, REPLIES_DEFAULT_LIMIT, REPLIES_MAX_LIMIT)?;
    let cursor = last_param(&params, "cursor").filter(|value| !value.is_empty());
    comment_page(
        &state.db,
        &state.cryptor,
        &principal,
        &task_id,
        Some(&comment_id),
        cursor,
        limit,
    )
    .await
    .map(Json)
}

pub async fn create_comment(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    request: Request<Body>,
) -> Result<Json<TaskCommentDto>, ApiError> {
    let (headers, raw) = read_body(request).await?;
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "POST", None)
            .await,
    )?;
    let body = validate_comment_body(&raw)?;
    add_comment(&state.db, &state.cryptor, &principal, &task_id, None, body)
        .await
        .map(Json)
}

pub async fn create_reply(
    State(state): State<AppState>,
    Path((task_id, comment_id)): Path<(String, String)>,
    request: Request<Body>,
) -> Result<Json<TaskCommentDto>, ApiError> {
    let (headers, raw) = read_body(request).await?;
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "POST", None)
            .await,
    )?;
    let body = validate_comment_body(&raw)?;
    add_comment(
        &state.db,
        &state.cryptor,
        &principal,
        &task_id,
        Some(&comment_id),
        body,
    )
    .await
    .map(Json)
}

pub(crate) fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
}

// ---------------------------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------------------------

/// One page of comments (`parent == None`: top-level, newest first) or of replies to `parent`
/// (oldest first). Everything runs in one tenant-scoped transaction for `principal`'s org.
pub async fn comment_page(
    db: &Db,
    cryptor: &TaskCryptor,
    principal: &Principal,
    task_id: &str,
    parent: Option<&str>,
    cursor: Option<&str>,
    limit: i64,
) -> Result<TaskCommentPage, ApiError> {
    let org = parse_org(&principal.org_id)?;
    let me = parse_user(&principal.user_id)?;
    let org_id = org.as_uuid();
    let org_text = org_id.to_string();
    let task_uuid = parse_uuid(task_id)?;
    let mut tx = db
        .begin(Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin comment list", error))?;
    require_access(&mut tx, org_id, task_uuid, me.as_uuid()).await?;

    // Legacy order: access check, then cursor (400), then the parent id reaches the database.
    let cursor = cursor.map(decode_cursor).transpose()?;
    let parent_id = parent.map(parse_uuid).transpose()?;
    let top_level = parent_id.is_none();
    let (comparison, direction) = if top_level {
        ("<", "DESC")
    } else {
        (">", "ASC")
    };
    let reply_count = if top_level {
        "(SELECT count(*) FROM task_comments r WHERE r.parent_comment_id = c.id)"
    } else {
        "0::bigint"
    };

    let mut next_param = 3;
    let parent_clause = if parent_id.is_some() {
        next_param += 1;
        format!("c.parent_comment_id = ${next_param}")
    } else {
        "c.parent_comment_id IS NULL".to_owned()
    };
    let cursor_clause = if cursor.is_some() {
        let (stamp, id) = (next_param + 1, next_param + 2);
        format!("AND (c.created_at, c.id) {comparison} (CAST(${stamp} AS timestamptz), ${id}) ")
    } else {
        String::new()
    };
    let sql = format!(
        "SELECT c.id, c.parent_comment_id, c.author_id, c.body_enc, \
                {created} AS created_text, {updated} AS updated_text, \
                COALESCE(up.username, '') AS author_username, \
                COALESCE(up.display_name, '') AS author_display_name, \
                {reply_count} AS reply_count \
         FROM task_comments c \
         LEFT JOIN user_projection up ON up.user_id = c.author_id AND up.org_id = c.org_id \
         WHERE c.task_id = $1 AND c.org_id = $2 AND {parent_clause} {cursor_clause}\
         ORDER BY c.created_at {direction}, c.id {direction} \
         LIMIT $3",
        created = timestamp_text("c.created_at"),
        updated = timestamp_text("c.updated_at"),
    );
    let mut query = sqlx::query(&sql)
        .bind(task_uuid)
        .bind(org_id)
        .bind(limit + 1);
    if let Some(parent_id) = parent_id {
        query = query.bind(parent_id);
    }
    if let Some((stamp, id)) = &cursor {
        query = query.bind(stamp.clone()).bind(*id);
    }
    let rows = query
        .fetch_all(tx.conn())
        .await
        .map_err(|error| internal_db_error("list task comments", error))?;

    let has_more = i64::try_from(rows.len()).unwrap_or(i64::MAX) > limit;
    let kept = usize::try_from(limit).unwrap_or(usize::MAX);
    let mut comments = Vec::new();
    let mut last_cursor = None;
    for row in rows.into_iter().take(kept) {
        let read = |error: sqlx::Error| internal_db_error("read comment row", error);
        let id: Uuid = row.try_get("id").map_err(read)?;
        let parent_comment_id: Option<Uuid> = row.try_get("parent_comment_id").map_err(read)?;
        let author_id: Uuid = row.try_get("author_id").map_err(read)?;
        let body_enc: Option<Vec<u8>> = row.try_get("body_enc").map_err(read)?;
        let created_text: String = row.try_get("created_text").map_err(read)?;
        let updated_text: String = row.try_get("updated_text").map_err(read)?;
        let author_username: String = row.try_get("author_username").map_err(read)?;
        let author_display_name: String = row.try_get("author_display_name").map_err(read)?;
        let reply_count: i64 = row.try_get("reply_count").map_err(read)?;
        let body = cryptor
            .decrypt(&mut tx, &org_text, body_enc.as_deref())
            .await
            .map_err(|error| internal_db_error("decrypt comment body", error))?
            .unwrap_or_default();
        let created_at = python_iso(&created_text);
        last_cursor = Some(encode_cursor(&created_at, &id.to_string()));
        comments.push(TaskCommentDto {
            id: id.to_string(),
            task_id: task_uuid.to_string(),
            parent_comment_id: parent_comment_id.map(|value| value.to_string()),
            author_id: author_id.to_string(),
            author_username,
            author_display_name,
            body,
            created_at,
            updated_at: python_iso(&updated_text),
            reply_count,
        });
    }
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit comment list", error))?;
    Ok(TaskCommentPage {
        comments,
        next_cursor: if has_more { last_cursor } else { None },
        has_more,
    })
}

// ---------------------------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------------------------

/// Insert a comment (or, with `parent`, a reply) and enqueue `task.comment_created` in the same
/// tenant-scoped transaction; either both are durable or neither is.
pub async fn add_comment(
    db: &Db,
    cryptor: &TaskCryptor,
    principal: &Principal,
    task_id: &str,
    parent: Option<&str>,
    body: String,
) -> Result<TaskCommentDto, ApiError> {
    let org = parse_org(&principal.org_id)?;
    let me = parse_user(&principal.user_id)?;
    let org_id = org.as_uuid();
    let me_id = me.as_uuid();
    let task_uuid = parse_uuid(task_id)?;
    let mut tx = db
        .begin(Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin comment create", error))?;
    let (sender_id, assignee_ids) = require_access(&mut tx, org_id, task_uuid, me_id).await?;

    // A reply's parent must be a TOP-LEVEL comment on THIS task: no third level, and no reply
    // smuggled onto another task's comment through a guessed id.
    let parent_id = match parent {
        Some(raw) => {
            let parent_id = parse_uuid(raw)?;
            let found = sqlx::query(
                "SELECT 1 FROM task_comments \
                 WHERE id = $1 AND org_id = $2 AND task_id = $3 AND parent_comment_id IS NULL",
            )
            .bind(parent_id)
            .bind(org_id)
            .bind(task_uuid)
            .fetch_optional(tx.conn())
            .await
            .map_err(|error| internal_db_error("check parent comment", error))?;
            if found.is_none() {
                return Err(ApiError::new(404, "comment not found"));
            }
            Some(parent_id)
        }
        None => None,
    };

    let comment_id = Uuid::now_v7();
    let body_enc = cryptor
        .encrypt(&mut tx, &org_id.to_string(), Some(&body))
        .await
        .map_err(|error| internal_db_error("encrypt comment body", error))?;
    let (created_text, updated_text) = sqlx::query_as::<_, (String, String)>(&format!(
        "INSERT INTO task_comments (id, org_id, task_id, parent_comment_id, author_id, body_enc) \
         VALUES ($1, $2, $3, $4, $5, $6) \
         RETURNING {created}, {updated}",
        created = timestamp_text("created_at"),
        updated = timestamp_text("updated_at"),
    ))
    .bind(comment_id)
    .bind(org_id)
    .bind(task_uuid)
    .bind(parent_id)
    .bind(me_id)
    .bind(body_enc)
    .fetch_one(tx.conn())
    .await
    .map_err(|error| internal_db_error("insert task comment", error))?;

    let author = sqlx::query_as::<_, (String, String)>(
        "SELECT COALESCE(username, ''), COALESCE(display_name, '') \
         FROM user_projection WHERE user_id = $1 AND org_id = $2",
    )
    .bind(me_id)
    .bind(org_id)
    .fetch_optional(tx.conn())
    .await
    .map_err(|error| internal_db_error("resolve comment author", error))?
    .unwrap_or_default();

    let occurred_at = database_timestamp(&mut tx).await?;
    let event = comment_created_event(CommentEvent {
        event_id: Uuid::now_v7(),
        org_id,
        occurred_at,
        task_id: task_uuid,
        comment_id,
        parent_comment_id: parent_id,
        author_id: me_id,
        members: member_list(sender_id, &assignee_ids),
    });
    enqueue_task_event(&mut tx, task_uuid, event).await?;
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit comment create", error))?;

    Ok(TaskCommentDto {
        id: comment_id.to_string(),
        task_id: task_uuid.to_string(),
        parent_comment_id: parent_id.map(|value| value.to_string()),
        author_id: me_id.to_string(),
        author_username: author.0,
        author_display_name: author.1,
        body,
        created_at: python_iso(&created_text),
        updated_at: python_iso(&updated_text),
        reply_count: 0,
    })
}

/// `(sender_id, assignee_ids)` after checking `me` is one of them. 404 whether the task does not
/// exist, belongs to another org, or `me` is not a participant: existence is never disclosed.
async fn require_access(
    tx: &mut Tx,
    org_id: Uuid,
    task_id: Uuid,
    me: Uuid,
) -> Result<(Uuid, Vec<Uuid>), ApiError> {
    let not_found = || ApiError::new(404, "task not found");
    let sender_id =
        sqlx::query_scalar::<_, Uuid>("SELECT sender_id FROM tasks WHERE id = $1 AND org_id = $2")
            .bind(task_id)
            .bind(org_id)
            .fetch_optional(tx.conn())
            .await
            .map_err(|error| internal_db_error("resolve task sender", error))?
            .ok_or_else(not_found)?;
    let assignee_ids = sqlx::query_scalar::<_, Uuid>(
        "SELECT assignee_id FROM task_assignees WHERE task_id = $1 AND org_id = $2",
    )
    .bind(task_id)
    .bind(org_id)
    .fetch_all(tx.conn())
    .await
    .map_err(|error| internal_db_error("resolve task assignees", error))?;
    if me != sender_id && !assignee_ids.contains(&me) {
        return Err(not_found());
    }
    Ok((sender_id, assignee_ids))
}

// ---------------------------------------------------------------------------------------------
// Events
// ---------------------------------------------------------------------------------------------

struct CommentEvent {
    event_id: Uuid,
    org_id: Uuid,
    occurred_at: String,
    task_id: Uuid,
    comment_id: Uuid,
    parent_comment_id: Option<Uuid>,
    author_id: Uuid,
    members: Vec<String>,
}

/// `sorted({sender_id, *assignee_ids})` over the string forms, as the legacy handler computes it.
fn member_list(sender_id: Uuid, assignee_ids: &[Uuid]) -> Vec<String> {
    let mut members: std::collections::BTreeSet<String> =
        assignee_ids.iter().map(Uuid::to_string).collect();
    members.insert(sender_id.to_string());
    members.into_iter().collect()
}

/// `events.task_comment_created`: signal only, the comment text is never on the event.
fn comment_created_event(event: CommentEvent) -> Value {
    json!({
        "eventId": event.event_id.to_string(),
        "orgId": event.org_id.to_string(),
        "occurredAt": event.occurred_at,
        "type": "task.comment_created",
        "taskId": event.task_id.to_string(),
        "commentId": event.comment_id.to_string(),
        "parentCommentId": event.parent_comment_id.map(|value| value.to_string()),
        "authorId": event.author_id.to_string(),
        "members": event.members,
    })
}

// ---------------------------------------------------------------------------------------------
// Request parsing and validation (FastAPI / pydantic v2 error shapes)
// ---------------------------------------------------------------------------------------------

pub(crate) enum RawBody {
    Empty,
    Json(Value),
}

/// FastAPI reads the body before it resolves dependencies, so syntactically invalid JSON is a 422
/// even for an unauthenticated caller. Field-level rules run after authentication.
pub(crate) async fn read_body(request: Request<Body>) -> Result<(HeaderMap, RawBody), ApiError> {
    let (parts, body) = request.into_parts();
    let bytes = to_bytes(body, MAX_BODY_BYTES)
        .await
        .map_err(|_| ApiError::new(413, "request entity too large"))?;
    if bytes.is_empty() {
        return Ok((parts.headers, RawBody::Empty));
    }
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(value) => Ok((parts.headers, RawBody::Json(value))),
        Err(error) => {
            let mut ctx = Map::new();
            ctx.insert("error".to_owned(), json!("Expecting value"));
            let position = u64::try_from(error.column().saturating_sub(1)).unwrap_or(0);
            Err(ApiError::validation(&[FieldError::new(
                "json_invalid",
                vec![Loc::from("body"), Loc::from(position)],
                "JSON decode error",
                json!({}),
            )
            .with_ctx(ctx)]))
        }
    }
}

fn validate_comment_body(raw: &RawBody) -> Result<String, ApiError> {
    let body_loc = || vec![Loc::from("body"), Loc::from("body")];
    let invalid = |error: FieldError| ApiError::validation(&[error]);
    let value = match raw {
        RawBody::Empty => {
            return Err(invalid(FieldError::new(
                "missing",
                vec![Loc::from("body")],
                "Field required",
                Value::Null,
            )));
        }
        RawBody::Json(value) => value,
    };
    let Value::Object(map) = value else {
        return Err(invalid(FieldError::new(
            "model_attributes_type",
            vec![Loc::from("body")],
            "Input should be a valid dictionary or object to extract fields from",
            value.clone(),
        )));
    };
    let Some(field) = map.get("body") else {
        return Err(invalid(FieldError::new(
            "missing",
            body_loc(),
            "Field required",
            value.clone(),
        )));
    };
    let Value::String(text) = field else {
        return Err(invalid(FieldError::new(
            "string_type",
            body_loc(),
            "Input should be a valid string",
            field.clone(),
        )));
    };
    let length = text.chars().count();
    if length < 1 {
        let mut ctx = Map::new();
        ctx.insert("min_length".to_owned(), json!(1));
        return Err(invalid(
            FieldError::new(
                "string_too_short",
                body_loc(),
                "String should have at least 1 character",
                field.clone(),
            )
            .with_ctx(ctx),
        ));
    }
    if length > MAX_COMMENT_LENGTH {
        let mut ctx = Map::new();
        ctx.insert("max_length".to_owned(), json!(MAX_COMMENT_LENGTH));
        return Err(invalid(
            FieldError::new(
                "string_too_long",
                body_loc(),
                format!("String should have at most {MAX_COMMENT_LENGTH} characters"),
                field.clone(),
            )
            .with_ctx(ctx),
        ));
    }
    // min_length=1 alone lets a single space through: reject all-whitespace, but never trim.
    if text.trim().is_empty() {
        let mut ctx = Map::new();
        ctx.insert("error".to_owned(), json!("comment body must not be blank"));
        return Err(invalid(
            FieldError::new(
                "value_error",
                body_loc(),
                "Value error, comment body must not be blank",
                field.clone(),
            )
            .with_ctx(ctx),
        ));
    }
    Ok(text.clone())
}

pub(crate) fn last_param<'a>(params: &'a [(String, String)], name: &str) -> Option<&'a str> {
    params
        .iter()
        .rev()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

pub(crate) fn parse_limit(params: &[(String, String)], default: i64, max: i64) -> Result<i64, ApiError> {
    limit_value(params, default, max).map_err(|error| ApiError::validation(&[error]))
}

/// `limit: int = Query(default, ge=1, le=max)` as the single pydantic field error, so a route with several
/// query parameters can report every failing one in one 422.
pub(crate) fn limit_value(
    params: &[(String, String)],
    default: i64,
    max: i64,
) -> Result<i64, FieldError> {
    let Some(raw) = last_param(params, "limit") else {
        return Ok(default);
    };
    let loc = || vec![Loc::from("query"), Loc::from("limit")];
    let Ok(value) = raw.trim().parse::<i64>() else {
        return Err(FieldError::new(
            "int_parsing",
            loc(),
            "Input should be a valid integer, unable to parse string as an integer",
            json!(raw),
        ));
    };
    if value < 1 {
        let mut ctx = Map::new();
        ctx.insert("ge".to_owned(), json!(1));
        return Err(FieldError::new(
            "greater_than_equal",
            loc(),
            "Input should be greater than or equal to 1",
            json!(raw),
        )
        .with_ctx(ctx));
    }
    if value > max {
        let mut ctx = Map::new();
        ctx.insert("le".to_owned(), json!(max));
        return Err(FieldError::new(
            "less_than_equal",
            loc(),
            format!("Input should be less than or equal to {max}"),
            json!(raw),
        )
        .with_ctx(ctx));
    }
    Ok(value)
}

/// The legacy handlers pass ids to PostgreSQL as text, and an invalid UUID there is an unhandled
/// driver error (HTTP 500); the Rust transition routes already mirror that, so this does too.
pub(crate) fn parse_uuid(value: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(value).map_err(|error| {
        tracing::error!(error = %error, "invalid UUID in comment route");
        ApiError::internal()
    })
}

// ---------------------------------------------------------------------------------------------
// Timestamps and cursors (byte-compatible with Python's `datetime.isoformat()` and the legacy
// `base64.urlsafe_b64encode("<iso>|<id>")` cursor)
// ---------------------------------------------------------------------------------------------

/// SQL that renders a timestamptz as `YYYY-MM-DDTHH:MM:SS.ffffff` in UTC.
pub(crate) fn timestamp_text(column: &str) -> String {
    format!(r#"to_char({column} AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US')"#)
}

/// Python's `isoformat()` of a UTC-aware datetime: `+00:00`, and no fraction when it is zero.
pub(crate) fn python_iso(text: &str) -> String {
    let base = text.strip_suffix(".000000").unwrap_or(text);
    format!("{base}+00:00")
}

fn encode_cursor(created_at: &str, comment_id: &str) -> String {
    URL_SAFE.encode(format!("{created_at}|{comment_id}"))
}

fn decode_cursor(cursor: &str) -> Result<(String, Uuid), ApiError> {
    let invalid = || ApiError::new(400, "invalid cursor");
    if !cursor.is_ascii() {
        return Err(invalid());
    }
    let raw = URL_SAFE.decode(cursor.as_bytes()).map_err(|_| invalid())?;
    let raw = String::from_utf8(raw).map_err(|_| invalid())?;
    let (created_at, comment_id) = raw.split_once('|').ok_or_else(invalid)?;
    if !is_iso_timestamp(created_at) {
        return Err(invalid());
    }
    // An id that is not a UUID reaches PostgreSQL in the legacy service and fails there (500).
    Ok((created_at.to_owned(), parse_uuid(comment_id)?))
}

fn is_iso_timestamp(text: &str) -> bool {
    fn digits(bytes: &[u8]) -> Option<u32> {
        if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
            return None;
        }
        std::str::from_utf8(bytes).ok()?.parse().ok()
    }
    let bytes = text.as_bytes();
    if bytes.len() < 25 {
        return false;
    }
    let shape = bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b'T'
        && bytes[13] == b':'
        && bytes[16] == b':';
    let (Some(_), Some(month), Some(day), Some(hour), Some(minute), Some(second)) = (
        digits(&bytes[0..4]),
        digits(&bytes[5..7]),
        digits(&bytes[8..10]),
        digits(&bytes[11..13]),
        digits(&bytes[14..16]),
        digits(&bytes[17..19]),
    ) else {
        return false;
    };
    if !shape
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return false;
    }
    let mut index = 19;
    if bytes[index] == b'.' {
        let start = index + 1;
        let mut end = start;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        if !(1..=6).contains(&(end - start)) {
            return false;
        }
        index = end;
    }
    let offset = &bytes[index..];
    offset.len() == 6
        && (offset[0] == b'+' || offset[0] == b'-')
        && offset[3] == b':'
        && digits(&offset[1..3]).is_some_and(|hours| hours <= 23)
        && digits(&offset[4..6]).is_some_and(|minutes| minutes <= 59)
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

    fn fields(error: &ApiError) -> Value {
        error.body("")["error"]["details"]["fields"].clone()
    }

    #[test]
    fn python_iso_matches_datetime_isoformat() {
        assert_eq!(
            python_iso("2026-11-20T06:03:22.120000"),
            "2026-11-20T06:03:22.120000+00:00"
        );
        assert_eq!(
            python_iso("2026-11-20T06:03:22.000000"),
            "2026-11-20T06:03:22+00:00"
        );
    }

    #[test]
    fn cursor_round_trips_and_is_padded_urlsafe_base64() {
        let id = Uuid::from_u128(0x0123_4567_89ab_4def_8123_4567_89ab_cdef);
        let cursor = encode_cursor("2026-11-20T06:03:22.120000+00:00", &id.to_string());
        assert!(cursor.ends_with('=') || cursor.len().is_multiple_of(4));
        assert!(!cursor.contains('+') && !cursor.contains('/'));
        let (stamp, decoded) = decode_cursor(&cursor).expect("round trip");
        assert_eq!(stamp, "2026-11-20T06:03:22.120000+00:00");
        assert_eq!(decoded, id);
    }

    #[test]
    fn malformed_cursors_are_a_400() {
        let cases: Vec<String> = vec![
            "!!!".to_owned(),
            "bm90LWEtY3Vyc29y".to_owned(),
            "é".to_owned(),
            URL_SAFE.encode("2026-13-40T00:00:00+00:00|x"),
            URL_SAFE.encode("no separator"),
        ];
        for bad in &cases {
            let error = decode_cursor(bad).expect_err(bad);
            assert_eq!(error.status(), 400, "{bad}");
        }
    }

    #[test]
    fn limit_follows_fastapi_bounds() {
        assert_eq!(parse_limit(&params(&[]), 3, 20).unwrap(), 3);
        assert_eq!(parse_limit(&params(&[("limit", "20")]), 3, 20).unwrap(), 20);
        for (raw, kind) in [
            ("0", "greater_than_equal"),
            ("21", "less_than_equal"),
            ("abc", "int_parsing"),
            ("", "int_parsing"),
        ] {
            let error = parse_limit(&params(&[("limit", raw)]), 3, 20).unwrap_err();
            assert_eq!(error.status(), 422);
            assert_eq!(fields(&error)[0]["type"], kind, "{raw}");
            assert_eq!(fields(&error)[0]["loc"], json!(["query", "limit"]));
        }
        assert_eq!(
            parse_limit(&params(&[("limit", "1"), ("limit", "7")]), 3, 20).unwrap(),
            7,
            "the last repeated value wins, as in Starlette"
        );
    }

    #[test]
    fn comment_body_rules_match_the_pydantic_model() {
        let ok = RawBody::Json(json!({"body": "  keep my spaces \n"}));
        assert_eq!(validate_comment_body(&ok).unwrap(), "  keep my spaces \n");
        let cases = [
            (RawBody::Empty, "missing", json!(["body"])),
            (
                RawBody::Json(json!([1])),
                "model_attributes_type",
                json!(["body"]),
            ),
            (
                RawBody::Json(json!({})),
                "missing",
                json!(["body", "body"]),
            ),
            (
                RawBody::Json(json!({"body": 5})),
                "string_type",
                json!(["body", "body"]),
            ),
            (
                RawBody::Json(json!({"body": ""})),
                "string_too_short",
                json!(["body", "body"]),
            ),
            (
                RawBody::Json(json!({"body": "x".repeat(4001)})),
                "string_too_long",
                json!(["body", "body"]),
            ),
            (
                RawBody::Json(json!({"body": " \t\n"})),
                "value_error",
                json!(["body", "body"]),
            ),
        ];
        for (raw, kind, loc) in cases {
            let error = validate_comment_body(&raw).unwrap_err();
            assert_eq!(error.status(), 422);
            assert_eq!(fields(&error)[0]["type"], kind);
            assert_eq!(fields(&error)[0]["loc"], loc);
        }
        assert!(
            validate_comment_body(&RawBody::Json(json!({"body": "x".repeat(4000)}))).is_ok(),
            "exactly 4000 characters is allowed; length counts characters, not bytes"
        );
        assert!(
            validate_comment_body(&RawBody::Json(json!({"body": "é".repeat(4000)}))).is_ok()
        );
    }

    #[test]
    fn event_keeps_the_legacy_envelope_order_and_never_carries_comment_text() {
        let id = |n: u128| Uuid::from_u128(n);
        let event = comment_created_event(CommentEvent {
            event_id: Uuid::nil(),
            org_id: id(0x11),
            occurred_at: "2026-01-02T03:04:05.006Z".to_owned(),
            task_id: id(0x22),
            comment_id: id(0x33),
            parent_comment_id: None,
            author_id: id(0x44),
            members: member_list(id(0x55), &[id(0x44), id(0x55), id(0x01)]),
        });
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
                "orgId",
                "occurredAt",
                "type",
                "taskId",
                "commentId",
                "parentCommentId",
                "authorId",
                "members"
            ]
        );
        assert_eq!(event["type"], "task.comment_created");
        assert_eq!(event["parentCommentId"], Value::Null);
        assert_eq!(
            event["members"],
            json!([
                id(0x01).to_string(),
                id(0x44).to_string(),
                id(0x55).to_string()
            ]),
            "sorted, de-duplicated sender + assignees"
        );
    }
}
