//! Internal (service-to-service) routes, ported from `routes/internal_attribution.py` and
//! `routes/tasks_write.py::delete_task_by_title_internal`. Both are mounted under `/api/v1` and
//! authenticated by the shared `X-Internal-Token` (this service's own `TASK_INTERNAL_TOKEN`), compared
//! in constant time and failing closed when the secret is unset.
//!
//! * `POST   /api/v1/internal/tasks/attribution`          may this person attribute activity to these tasks?
//! * `DELETE /api/v1/internal/tasks/by-title/{title}`     admin hard delete by (decrypted) title within ONE org
//!
//! Order of checks (FastAPI): malformed JSON / query validation (422) happen BEFORE the token check
//! (401 for attribution, 403 for delete): the token is read in the handler, not by a dependency.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Request};
use bliss_db::{Db, OrgId, Tenant};
use bliss_error::{ApiError, FieldError, Loc};
use serde_json::{Map, Value, json};
use sqlx::Row;
use uuid::Uuid;

use crate::app::{
    AppState, TaskCryptor, database_timestamp, enqueue_task_event, internal_db_error,
};
use crate::comments::{RawBody, last_param, read_body};
use crate::events::{TaskDeleted, task_deleted};
use crate::validate::{body_object, validation_error};

pub const MAX_ATTRIBUTION_IDS: usize = 100;
/// Both delete branches are capped so a caller cannot force an unbounded decrypt loop or an
/// unbounded-blast-radius delete; hitting the cap is a 400 asking the caller to narrow.
pub const CANDIDATE_LIMIT: i64 = 100;

fn token_matches(headers: &HeaderMap, expected: &str) -> bool {
    bliss_internal_auth::matches(
        headers
            .get("x-internal-token")
            .and_then(|value| value.to_str().ok()),
        expected,
    )
}

// ---------------------------------------------------------------------------------------------
// POST /internal/tasks/attribution
// ---------------------------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
pub struct AttributionRequest {
    pub org_id: Uuid,
    pub user_id: Uuid,
    pub task_ids: Vec<Uuid>,
}

pub async fn attribution_route(
    State(state): State<AppState>,
    request: Request<Body>,
) -> Result<Json<Value>, ApiError> {
    let (headers, raw) = read_body(request).await?;
    let body = validate_attribution(&raw)?;
    if !token_matches(&headers, &state.internal_token) {
        return Err(ApiError::new(401, "bad internal token"));
    }
    let allowed = allowed_tasks(&state.db, &body).await?;
    Ok(Json(json!({
        "allowed": allowed.iter().map(Uuid::to_string).collect::<Vec<_>>()
    })))
}

fn uuid_field(map: &Map<String, Value>, name: &str) -> Result<Uuid, FieldError> {
    let loc = || vec![Loc::from("body"), Loc::from(name)];
    let Some(value) = map.get(name) else {
        return Err(FieldError::new(
            "missing",
            loc(),
            "Field required",
            Value::Object(map.clone()),
        ));
    };
    parse_uuid_value(value, loc())
}

fn parse_uuid_value(value: &Value, loc: Vec<Loc>) -> Result<Uuid, FieldError> {
    let Some(text) = value.as_str() else {
        return Err(FieldError::new(
            "uuid_type",
            loc,
            "UUID input should be a string, bytes or UUID object",
            value.clone(),
        ));
    };
    Uuid::parse_str(text).map_err(|error| {
        let mut ctx = Map::new();
        ctx.insert("error".to_owned(), json!(error.to_string()));
        FieldError::new(
            "uuid_parsing",
            loc,
            format!("Input should be a valid UUID, {error}"),
            value.clone(),
        )
        .with_ctx(ctx)
    })
}

/// `AttributionRequest` (`extra="forbid"`): `orgId`, `userId` UUIDs and `taskIds` a list of 1..=100 UUIDs.
pub(crate) fn validate_attribution(raw: &RawBody) -> Result<AttributionRequest, ApiError> {
    let map = body_object(raw).map_err(|error| validation_error(vec![error]))?;
    let mut errors = Vec::new();
    let org_id = uuid_field(map, "orgId").map_err(|e| errors.push(e)).ok();
    let user_id = uuid_field(map, "userId").map_err(|e| errors.push(e)).ok();
    let mut task_ids = Vec::new();
    match map.get("taskIds") {
        None => errors.push(FieldError::new(
            "missing",
            vec![Loc::from("body"), Loc::from("taskIds")],
            "Field required",
            Value::Object(map.clone()),
        )),
        Some(Value::Array(items)) => {
            let mut item_errors = Vec::new();
            for (index, item) in items.iter().enumerate() {
                match parse_uuid_value(
                    item,
                    vec![
                        Loc::from("body"),
                        Loc::from("taskIds"),
                        Loc::from(index as u64),
                    ],
                ) {
                    Ok(id) => task_ids.push(id),
                    Err(error) => item_errors.push(error),
                }
            }
            if !item_errors.is_empty() {
                errors.extend(item_errors);
            } else if items.is_empty() {
                errors.push(length_error(
                    "too_short",
                    "at least 1 item",
                    "min_length",
                    1,
                    0,
                    map,
                ));
            } else if items.len() > MAX_ATTRIBUTION_IDS {
                errors.push(length_error(
                    "too_long",
                    &format!("at most {MAX_ATTRIBUTION_IDS} items"),
                    "max_length",
                    MAX_ATTRIBUTION_IDS,
                    items.len(),
                    map,
                ));
            }
        }
        Some(other) => errors.push(FieldError::new(
            "list_type",
            vec![Loc::from("body"), Loc::from("taskIds")],
            "Input should be a valid list",
            other.clone(),
        )),
    }
    for (key, value) in map {
        if !matches!(key.as_str(), "orgId" | "userId" | "taskIds") {
            errors.push(FieldError::new(
                "extra_forbidden",
                vec![Loc::from("body"), Loc::from(key.as_str())],
                "Extra inputs are not permitted",
                value.clone(),
            ));
        }
    }
    match (org_id, user_id) {
        (Some(org_id), Some(user_id)) if errors.is_empty() => Ok(AttributionRequest {
            org_id,
            user_id,
            task_ids,
        }),
        _ => Err(validation_error(errors)),
    }
}

fn length_error(
    kind: &str,
    bound: &str,
    ctx_key: &str,
    limit: usize,
    actual: usize,
    map: &Map<String, Value>,
) -> FieldError {
    let mut ctx = Map::new();
    ctx.insert("field_type".to_owned(), json!("List"));
    ctx.insert(ctx_key.to_owned(), json!(limit));
    ctx.insert("actual_length".to_owned(), json!(actual));
    FieldError::new(
        kind,
        vec![Loc::from("body"), Loc::from("taskIds")],
        format!("List should have {bound} after validation, not {actual}"),
        map.get("taskIds").cloned().unwrap_or(Value::Null),
    )
    .with_ctx(ctx)
}

/// The rule: the task is in the person's own organisation AND they are its allocator or an assignee
/// who has not left or ignored it. Everything else (another org's task, a task they have nothing to do
/// with, one that does not exist) is simply absent, so the reply cannot be used to discover which task
/// ids exist. The org is bound as the RLS context first, so the database itself refuses to look beyond it.
pub async fn allowed_tasks(db: &Db, request: &AttributionRequest) -> Result<Vec<Uuid>, ApiError> {
    let mut tx = db
        .begin(Tenant::new(OrgId::new(request.org_id)))
        .await
        .map_err(|error| internal_db_error("begin task attribution", error))?;
    let unique: Vec<Uuid> = request
        .task_ids
        .iter()
        .copied()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let rows = sqlx::query_scalar::<_, Uuid>(
        "SELECT t.id FROM tasks t \
          WHERE t.org_id = $1 AND t.id = ANY(CAST($2 AS uuid[])) \
            AND (t.sender_id = $3 \
                 OR EXISTS (SELECT 1 FROM task_assignees a \
                             WHERE a.task_id = t.id AND a.org_id = t.org_id \
                               AND a.assignee_id = $3 \
                               AND a.status NOT IN ('LEFT', 'IGNORED')))",
    )
    .bind(request.org_id)
    .bind(&unique[..])
    .bind(request.user_id)
    .fetch_all(tx.conn())
    .await
    .map_err(|error| internal_db_error("attribute tasks", error))?;
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit task attribution", error))?;
    Ok(rows)
}

// ---------------------------------------------------------------------------------------------
// DELETE /internal/tasks/by-title/{title}
// ---------------------------------------------------------------------------------------------

pub async fn delete_by_title_route(
    State(state): State<AppState>,
    Path(title): Path<String>,
    Query(params): Query<Vec<(String, String)>>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    // `org_id` is a required query parameter (a missing one is the usual 422).
    let Some(org_id) = last_param(&params, "org_id") else {
        return Err(validation_error(vec![FieldError::new(
            "missing",
            vec![Loc::from("query"), Loc::from("org_id")],
            "Field required",
            Value::Null,
        )]));
    };
    let username = last_param(&params, "username");
    // Constant-time, fail closed (an unset secret never accepts anyone).
    if !token_matches(&headers, &state.internal_token) {
        return Err(ApiError::new(403, "invalid internal token"));
    }
    delete_tasks_by_title(&state.db, &state.cryptor, org_id, &title, username)
        .await
        .map(Json)
}

/// Delete every task in ONE org whose decrypted title equals `title` (optionally only those whose
/// sender has `username`). Titles are encrypted under each org's DEK with no search index, so matching
/// fetches capped candidates and decrypts them. One `task.deleted` event per deleted assignee is
/// enqueued so projections that only close on a terminal event do not go stale.
pub async fn delete_tasks_by_title(
    db: &Db,
    cryptor: &TaskCryptor,
    org_id: &str,
    title: &str,
    username: Option<&str>,
) -> Result<Value, ApiError> {
    // `org_id` is bound as the RLS context as given; a value that is not a UUID makes the legacy first
    // query fail inside PostgreSQL (HTTP 500), which is what an unparsable id is here.
    let org_uuid = Uuid::parse_str(org_id).map_err(|error| {
        tracing::error!(error = %error, "internal delete by title with a non-UUID org_id");
        ApiError::internal()
    })?;
    let mut tx = db
        .begin(Tenant::new(OrgId::new(org_uuid)))
        .await
        .map_err(|error| internal_db_error("begin delete by title", error))?;

    // An empty `username` is falsy in the legacy handler: the unscoped branch.
    let scoped = username.filter(|name| !name.is_empty());
    let candidates = if let Some(name) = scoped {
        sqlx::query(
            "SELECT t.id, t.org_id, t.title_enc FROM tasks t \
             JOIN user_projection u ON t.sender_id = u.user_id \
             WHERE u.username = $1 AND t.org_id = $2 LIMIT $3",
        )
        .bind(name)
        .bind(org_uuid)
        .bind(CANDIDATE_LIMIT + 1)
        .fetch_all(tx.conn())
        .await
    } else {
        sqlx::query("SELECT id, org_id, title_enc FROM tasks WHERE org_id = $1 LIMIT $2")
            .bind(org_uuid)
            .bind(CANDIDATE_LIMIT + 1)
            .fetch_all(tx.conn())
            .await
    }
    .map_err(|error| internal_db_error("list delete candidates", error))?;
    if i64::try_from(candidates.len()).unwrap_or(i64::MAX) > CANDIDATE_LIMIT {
        return Err(ApiError::new(
            400,
            match scoped {
                Some(name) => format!(
                    "{name} has more than {CANDIDATE_LIMIT} tasks in this org; \
                     narrow further or delete in batches"
                ),
                None => format!(
                    "org has more than {CANDIDATE_LIMIT} tasks; pass `username` to narrow the delete"
                ),
            },
        ));
    }

    let mut matching: Vec<Uuid> = Vec::new();
    for row in &candidates {
        let read = |error: sqlx::Error| internal_db_error("read delete candidate", error);
        let id: Uuid = row.try_get("id").map_err(read)?;
        let row_org: Uuid = row.try_get("org_id").map_err(read)?;
        let blob: Option<Vec<u8>> = row.try_get("title_enc").map_err(read)?;
        let decrypted = cryptor
            .decrypt(&mut tx, &row_org.to_string(), blob.as_deref())
            .await
            .map_err(|error| internal_db_error("decrypt candidate title", error))?;
        if decrypted.as_deref() == Some(title) {
            matching.push(id);
        }
    }

    let summary = |deleted_tasks: usize, deleted_assignees: usize| {
        json!({
            "deleted_tasks": deleted_tasks,
            "deleted_assignees": deleted_assignees,
            "title": title,
            "username": username,
        })
    };
    if matching.is_empty() {
        tx.commit()
            .await
            .map_err(|error| internal_db_error("commit empty delete", error))?;
        return Ok(summary(0, 0));
    }

    // RETURNING captures the pre-delete rows so a task.deleted event can be enqueued per assignee.
    let assignee_rows = sqlx::query_as::<_, (Uuid, Uuid, i32)>(
        "DELETE FROM task_assignees WHERE task_id = ANY($1) \
         RETURNING task_id, assignee_id, status_version",
    )
    .bind(&matching[..])
    .fetch_all(tx.conn())
    .await
    .map_err(|error| internal_db_error("delete assignees", error))?;
    let task_rows = sqlx::query_as::<_, (Uuid, Uuid)>(
        "DELETE FROM tasks WHERE id = ANY($1) RETURNING id, sender_id",
    )
    .bind(&matching[..])
    .fetch_all(tx.conn())
    .await
    .map_err(|error| internal_db_error("delete tasks", error))?;
    let sender_by_task: HashMap<Uuid, Uuid> = task_rows.iter().copied().collect();
    for (task_id, assignee_id, status_version) in &assignee_rows {
        // The legacy `sender_by_task[task_id]` raises KeyError (HTTP 500) if the task row vanished.
        let sender_id = *sender_by_task.get(task_id).ok_or_else(|| {
            tracing::error!(task_id = %task_id, "deleted assignee without a deleted task row");
            ApiError::internal()
        })?;
        let occurred_at = database_timestamp(&mut tx).await?;
        let event = task_deleted(TaskDeleted {
            event_id: Uuid::now_v7(),
            org_id: org_uuid,
            occurred_at,
            task_id: *task_id,
            assignee_id: *assignee_id,
            sender_id,
            status_version: status_version + 1,
        });
        enqueue_task_event(&mut tx, *task_id, event).await?;
    }
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit delete by title", error))?;
    tracing::info!(
        title, username = ?username, tasks_count = task_rows.len(),
        assignees_count = assignee_rows.len(), "tasks_deleted_by_title"
    );
    Ok(summary(task_rows.len(), assignee_rows.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn kinds(error: &ApiError) -> Vec<String> {
        error.body("")["error"]["details"]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|field| field["type"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn attribution_request_follows_the_pydantic_model() {
        let (org, user, task) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
        let ok = validate_attribution(&RawBody::Json(json!({
            "orgId": org.to_string(), "userId": user.to_string(), "taskIds": [task.to_string()]
        })))
        .unwrap();
        assert_eq!(
            ok,
            AttributionRequest {
                org_id: org,
                user_id: user,
                task_ids: vec![task]
            }
        );
        let many: Vec<String> = (0..101).map(|n| Uuid::from_u128(n).to_string()).collect();
        let cases = [
            (
                json!({"userId": user.to_string(), "taskIds": [task.to_string()]}),
                vec!["missing"],
            ),
            (
                json!({"orgId": "x", "userId": user.to_string(), "taskIds": [task.to_string()]}),
                vec!["uuid_parsing"],
            ),
            (
                json!({"orgId": 5, "userId": user.to_string(), "taskIds": [task.to_string()]}),
                vec!["uuid_type"],
            ),
            (
                json!({"orgId": org.to_string(), "userId": user.to_string(), "taskIds": []}),
                vec!["too_short"],
            ),
            (
                json!({"orgId": org.to_string(), "userId": user.to_string(), "taskIds": many}),
                vec!["too_long"],
            ),
            (
                json!({"orgId": org.to_string(), "userId": user.to_string(), "taskIds": ["x"]}),
                vec!["uuid_parsing"],
            ),
            (
                json!({"orgId": org.to_string(), "userId": user.to_string(), "taskIds": "x"}),
                vec!["list_type"],
            ),
            (
                json!({"orgId": org.to_string(), "userId": user.to_string(), "taskIds": [task.to_string()], "extra": 1}),
                vec!["extra_forbidden"],
            ),
        ];
        for (body, expected) in cases {
            let error = validate_attribution(&RawBody::Json(body.clone())).unwrap_err();
            assert_eq!(error.status(), 422, "{body}");
            assert_eq!(kinds(&error), expected, "{body}");
        }
    }

    #[test]
    fn the_internal_token_fails_closed() {
        let mut headers = HeaderMap::new();
        headers.insert("x-internal-token", HeaderValue::from_static("secret"));
        assert!(token_matches(&headers, "secret"));
        assert!(!token_matches(&headers, "other"));
        assert!(
            !token_matches(&headers, ""),
            "an unset secret accepts nobody"
        );
        assert!(!token_matches(&HeaderMap::new(), "secret"));
        headers.insert("x-internal-token", HeaderValue::from_static(""));
        assert!(!token_matches(&headers, "secret"));
    }
}
