//! Project reads and writes, ported from `services/task-svc/app/routes/projects_read.py`,
//! `projects_write.py` and `projects.py` (`normalize_project_name`, `project_name_hash`).
//!
//! Routes: `GET /projects`, `GET /projects/by-name`, `GET /projects/{id}`, `POST /projects` (standalone
//! creation, 201), `POST /projects/{id}/complete`, `POST /projects/{id}/channels`.
//!
//! This REPLACES the earlier simplified `GET/POST /projects` (no visibility rule, a nullable `channelId`, no
//! `channelIds`, no paging; create took a name only and answered 200), which did not match the legacy contract.
//!
//! Behaviour preserved:
//! * READS are gated by `_AUTHORIZED_PROJECT`: the caller created the project, OR sent/received a task in it,
//!   OR sent/is an assignee of one of its schedules; and the project must have a channel. COMPLETE and LINK
//!   are NOT gated that way (an org admin completing a project they do not work in is the case the gate would
//!   wrongly exclude): they need the creator or the `org_admin` role (403 otherwise).
//! * `canComplete` = creator or `org_admin`. `channelIds` come from `project_channels` ordered by `created_at`
//!   (the list route falls back to `[channelId]` for a project with no rows).
//! * Names are normalized (strip + collapse whitespace, Python `\s` semantics including U+001C..U+001F) before
//!   the blind-index hash, so lookups are case-sensitive on the normalized text exactly as legacy.
//! * COMPLETE locks the row, requires >= 1 task, and every task to be COMPLETED (a task whose every assignee
//!   left or ignored it is ABANDONED, not done): 409 "project has no tasks" / "project has tasks that are not
//!   completed" / "project is already completed". Channel ids are read BEFORE commit (the org GUC is
//!   transaction-scoped).
//! * LINK needs the caller to be a member of a >= 2-member channel in this org, verified by messaging-svc.
//! * Standalone CREATE validates every channel first (400 naming the first ineligible one), links all of them,
//!   uses the first as `channelId`, and on a name collision answers with the project that already won (still
//!   201), as legacy does after catching `uq_projects_org_name_hash`. That unique INDEX cannot be named in
//!   `ON CONFLICT ON CONSTRAINT`, so the column list is used; the loser of a race gets the same outcome without
//!   aborting the transaction.
//! * An unparsable project id is a 404 "project not found" on every route; an unparsable channel id on create
//!   is an unhandled `ValueError` in legacy (500).
//!
//! NOT here: task creation's `resolve_or_create_project` and `link_channels_to_project` (they belong to
//! `POST /tasks`, which carries the D-T1 timezone-dependent scheduling and is ported separately).
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Request, StatusCode};
use bliss_db::{Tenant, Tx};
use bliss_error::{ApiError, FieldError, Loc};
use serde::Serialize;
use serde_json::{Map, Value, json};
use sqlx::Row;
use uuid::Uuid;

use crate::app::{AppState, TaskCryptor, authenticated, internal_db_error, parse_org, parse_user};
use crate::comments::{RawBody, bearer, last_param, limit_value, read_body};
use crate::validate::{body_object, body_string, body_string_list, validation_error};

const DEFAULT_LIMIT: i64 = 50;
const MAX_LIMIT: i64 = 100;
const MAX_CHANNELS_PER_TASK: usize = 20;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectDto {
    pub id: String,
    pub name: String,
    pub channel_id: String,
    pub channel_ids: Vec<String>,
    pub status: String,
    pub can_complete: bool,
}

// ---------------------------------------------------------------------------------------------
// Name normalization
// ---------------------------------------------------------------------------------------------

/// Python `str.isspace()` / `re` `\s` in Unicode mode: Unicode White_Space plus U+001C..U+001F.
fn is_py_space(ch: char) -> bool {
    ch.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&ch)
}

/// Python `str.strip()`: trims `is_py_space` characters (Rust `trim` misses U+001C..U+001F).
pub(crate) fn py_strip(text: &str) -> &str {
    text.trim_matches(is_py_space)
}

/// `re.sub(r"\s+", " ", name.strip())`.
pub fn normalize_project_name(name: &str) -> String {
    name.split(is_py_space)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

// ---------------------------------------------------------------------------------------------
// Shared pieces
// ---------------------------------------------------------------------------------------------

/// `_AUTHORIZED_PROJECT` with the caller bound at `$me` (a placeholder such as `$2`).
pub(crate) fn authorized_project(me: &str) -> String {
    format!(
        "(p.created_by = {me} \
          OR EXISTS (SELECT 1 FROM tasks t \
                      WHERE t.org_id = p.org_id AND t.project_id = p.id \
                        AND (t.sender_id = {me} OR EXISTS (SELECT 1 FROM task_assignees ta \
                              WHERE ta.org_id = t.org_id AND ta.task_id = t.id AND ta.assignee_id = {me}))) \
          OR EXISTS (SELECT 1 FROM task_schedules s \
                      WHERE s.org_id = p.org_id AND s.project_id = p.id \
                        AND (s.sender_id = {me} OR {me} = ANY(s.assignee_ids))))"
    )
}

fn can_complete(created_by: Uuid, me: Uuid, roles: &[String]) -> bool {
    created_by == me || roles.iter().any(|role| role == "org_admin")
}

fn project_not_found() -> ApiError {
    ApiError::new(404, "project not found")
}

/// `str(uuid.UUID(value))`, or the legacy 404.
fn canonical_project_id(value: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(value).map_err(|_| project_not_found())
}

async fn channel_ids(tx: &mut Tx, org: Uuid, project: Uuid) -> Result<Vec<String>, ApiError> {
    let rows: Vec<Uuid> = sqlx::query_scalar(
        "SELECT channel_id FROM project_channels WHERE org_id = $1 AND project_id = $2 ORDER BY created_at",
    )
    .bind(org)
    .bind(project)
    .fetch_all(tx.conn())
    .await
    .map_err(|error| internal_db_error("read project channels", error))?;
    Ok(rows.into_iter().map(|id| id.to_string()).collect())
}

async fn decrypt_name(
    cryptor: &TaskCryptor,
    tx: &mut Tx,
    org: Uuid,
    blob: Option<Vec<u8>>,
) -> Result<String, ApiError> {
    Ok(cryptor
        .decrypt(tx, &org.to_string(), blob.as_deref())
        .await
        .map_err(|error| internal_db_error("decrypt project name", error))?
        .unwrap_or_default())
}

struct ProjectRow {
    id: Uuid,
    name_enc: Option<Vec<u8>>,
    channel_id: Uuid,
    created_by: Uuid,
    status: String,
}

fn project_row(row: &sqlx::postgres::PgRow) -> Result<ProjectRow, ApiError> {
    let read = |error: sqlx::Error| internal_db_error("read project row", error);
    // Every query here filters `channel_id IS NOT NULL`, so a NULL cannot reach this point.
    Ok(ProjectRow {
        id: row.try_get("id").map_err(read)?,
        name_enc: row.try_get("name_enc").map_err(read)?,
        channel_id: row.try_get("channel_id").map_err(read)?,
        created_by: row.try_get("created_by").map_err(read)?,
        status: row.try_get("status").map_err(read)?,
    })
}

const PROJECT_COLUMNS: &str =
    "p.id, p.name_enc, p.channel_id, p.created_by, CAST(p.status AS text) AS status";

async fn project_dto(
    state: &AppState,
    tx: &mut Tx,
    org: Uuid,
    row: ProjectRow,
    me: Uuid,
    roles: &[String],
) -> Result<ProjectDto, ApiError> {
    let name = decrypt_name(&state.cryptor, tx, org, row.name_enc.clone()).await?;
    Ok(ProjectDto {
        id: row.id.to_string(),
        name,
        channel_id: row.channel_id.to_string(),
        channel_ids: channel_ids(tx, org, row.id).await?,
        status: row.status.clone(),
        can_complete: can_complete(row.created_by, me, roles),
    })
}

fn offset_value(params: &[(String, String)]) -> Result<i64, FieldError> {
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

// ---------------------------------------------------------------------------------------------
// Reads
// ---------------------------------------------------------------------------------------------

pub async fn list_projects(
    State(state): State<AppState>,
    Query(params): Query<Vec<(String, String)>>,
    headers: HeaderMap,
) -> Result<Json<Vec<ProjectDto>>, ApiError> {
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "GET", None)
            .await,
    )?;
    let limit = limit_value(&params, DEFAULT_LIMIT, MAX_LIMIT);
    let offset = offset_value(&params);
    let (limit, offset) = match (limit, offset) {
        (Ok(limit), Ok(offset)) => (limit, offset),
        (limit, offset) => {
            return Err(validation_error(
                [limit.err(), offset.err()].into_iter().flatten().collect(),
            ));
        }
    };
    let org = parse_org(&principal.org_id)?;
    let me = parse_user(&principal.user_id)?;
    let sql = format!(
        "SELECT {PROJECT_COLUMNS} FROM projects p \
          WHERE p.org_id = $1 AND p.channel_id IS NOT NULL AND {} \
          ORDER BY p.created_at DESC, p.id DESC LIMIT $3 OFFSET $4",
        authorized_project("$2")
    );
    let mut tx = state
        .db
        .begin(Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin project list", error))?;
    let rows = sqlx::query(&sql)
        .bind(org.as_uuid())
        .bind(me.as_uuid())
        .bind(limit)
        .bind(offset)
        .fetch_all(tx.conn())
        .await
        .map_err(|error| internal_db_error("list projects", error))?;
    let projects = rows
        .iter()
        .map(project_row)
        .collect::<Result<Vec<_>, _>>()?;
    let ids: Vec<Uuid> = projects.iter().map(|project| project.id).collect();
    let channel_rows = sqlx::query(
        "SELECT project_id, channel_id FROM project_channels \
          WHERE org_id = $1 AND project_id = ANY($2) ORDER BY created_at",
    )
    .bind(org.as_uuid())
    .bind(&ids[..])
    .fetch_all(tx.conn())
    .await
    .map_err(|error| internal_db_error("list project channels", error))?;
    let mut by_project: std::collections::HashMap<Uuid, Vec<String>> =
        std::collections::HashMap::new();
    for row in &channel_rows {
        let project: Uuid = row
            .try_get("project_id")
            .map_err(|error| internal_db_error("read project channel", error))?;
        let channel: Uuid = row
            .try_get("channel_id")
            .map_err(|error| internal_db_error("read project channel", error))?;
        by_project
            .entry(project)
            .or_default()
            .push(channel.to_string());
    }
    let mut out = Vec::with_capacity(projects.len());
    for project in projects {
        let name = decrypt_name(
            &state.cryptor,
            &mut tx,
            org.as_uuid(),
            project.name_enc.clone(),
        )
        .await?;
        out.push(ProjectDto {
            id: project.id.to_string(),
            name,
            channel_id: project.channel_id.to_string(),
            channel_ids: by_project
                .remove(&project.id)
                .unwrap_or_else(|| vec![project.channel_id.to_string()]),
            status: project.status.clone(),
            can_complete: can_complete(project.created_by, me.as_uuid(), &principal.roles),
        });
    }
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit project list", error))?;
    Ok(Json(out))
}

pub async fn project_by_name(
    State(state): State<AppState>,
    Query(params): Query<Vec<(String, String)>>,
    headers: HeaderMap,
) -> Result<Json<ProjectDto>, ApiError> {
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "GET", None)
            .await,
    )?;
    let loc = || vec![Loc::from("query"), Loc::from("name")];
    let Some(raw) = last_param(&params, "name") else {
        return Err(validation_error(vec![FieldError::new(
            "missing",
            loc(),
            "Field required",
            Value::Null,
        )]));
    };
    let length = raw.chars().count();
    if length < 1 {
        let mut ctx = Map::new();
        ctx.insert("min_length".to_owned(), json!(1));
        return Err(validation_error(vec![
            FieldError::new(
                "string_too_short",
                loc(),
                "String should have at least 1 character",
                json!(raw),
            )
            .with_ctx(ctx),
        ]));
    }
    if length > 200 {
        let mut ctx = Map::new();
        ctx.insert("max_length".to_owned(), json!(200));
        return Err(validation_error(vec![
            FieldError::new(
                "string_too_long",
                loc(),
                "String should have at most 200 characters",
                json!(raw),
            )
            .with_ctx(ctx),
        ]));
    }
    let normalized = normalize_project_name(raw);
    if normalized.is_empty() {
        return Err(project_not_found());
    }
    let org = parse_org(&principal.org_id)?;
    let me = parse_user(&principal.user_id)?;
    let hash = state.cryptor.blind_index(&normalized);
    let sql = format!(
        "SELECT {PROJECT_COLUMNS} FROM projects p \
          WHERE p.org_id = $1 AND p.name_hash = $2 AND p.channel_id IS NOT NULL AND {}",
        authorized_project("$3")
    );
    let mut tx = state
        .db
        .begin(Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin project lookup", error))?;
    let row = sqlx::query(&sql)
        .bind(org.as_uuid())
        .bind(hash.as_slice())
        .bind(me.as_uuid())
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| internal_db_error("project by name", error))?
        .ok_or_else(project_not_found)?;
    let dto = project_dto(
        &state,
        &mut tx,
        org.as_uuid(),
        project_row(&row)?,
        me.as_uuid(),
        &principal.roles,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit project lookup", error))?;
    Ok(Json(dto))
}

pub async fn project_detail(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<ProjectDto>, ApiError> {
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "GET", None)
            .await,
    )?;
    let project = canonical_project_id(&project_id)?;
    let org = parse_org(&principal.org_id)?;
    let me = parse_user(&principal.user_id)?;
    let sql = format!(
        "SELECT {PROJECT_COLUMNS} FROM projects p \
          WHERE p.id = $1 AND p.org_id = $2 AND p.channel_id IS NOT NULL AND {}",
        authorized_project("$3")
    );
    let mut tx = state
        .db
        .begin(Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin project detail", error))?;
    let row = sqlx::query(&sql)
        .bind(project)
        .bind(org.as_uuid())
        .bind(me.as_uuid())
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| internal_db_error("project detail", error))?
        .ok_or_else(project_not_found)?;
    let dto = project_dto(
        &state,
        &mut tx,
        org.as_uuid(),
        project_row(&row)?,
        me.as_uuid(),
        &principal.roles,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit project detail", error))?;
    Ok(Json(dto))
}

// ---------------------------------------------------------------------------------------------
// Writes
// ---------------------------------------------------------------------------------------------

pub async fn complete_project(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<ProjectDto>, ApiError> {
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "POST", None)
            .await,
    )?;
    let project_uuid = canonical_project_id(&project_id)?;
    let org = parse_org(&principal.org_id)?;
    let me = parse_user(&principal.user_id)?;
    let mut tx = state
        .db
        .begin(Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin project complete", error))?;
    // Locked so a double-click (or two devices) cannot both pass the completion check and race the UPDATE.
    let row = sqlx::query(
        "SELECT id, name_enc, channel_id, created_by, CAST(status AS text) AS status FROM projects p \
          WHERE id = $1 AND org_id = $2 AND channel_id IS NOT NULL FOR UPDATE",
    )
    .bind(project_uuid)
    .bind(org.as_uuid())
    .fetch_optional(tx.conn())
    .await
    .map_err(|error| internal_db_error("lock project", error))?
    .ok_or_else(project_not_found)?;
    let project = project_row(&row)?;
    if !can_complete(project.created_by, me.as_uuid(), &principal.roles) {
        return Err(ApiError::new(
            403,
            "only the project owner or an org admin can complete this project",
        ));
    }
    if project.status == "COMPLETED" {
        return Err(ApiError::new(409, "project is already completed"));
    }
    // The per-task lifecycle rule project analytics uses (`lifecycle::classify`), collapsed to the counts this
    // route needs. A task is closed when it is COMPLETED or IGNORED (nobody remains and every row was an
    // Ignore); one somebody Left (nobody remains) or still in progress keeps the project open.
    let counts = sqlx::query(&format!(
        "SELECT COUNT(*) AS total, \
                COUNT(*) FILTER (WHERE remaining = 0 AND left_count > 0) AS abandoned, \
                COUNT(*) FILTER (WHERE remaining > 0 AND remaining_incomplete > 0) AS incomplete \
           FROM (SELECT t.id, {} \
                   FROM tasks t JOIN task_assignees ta ON ta.task_id = t.id AND ta.org_id = t.org_id \
                  WHERE t.org_id = $1 AND t.project_id = $2 GROUP BY t.id) per_task",
        crate::lifecycle::PER_TASK_COUNTS_SQL
    ))
    .bind(org.as_uuid())
    .bind(project_uuid)
    .fetch_one(tx.conn())
    .await
    .map_err(|error| internal_db_error("count project tasks", error))?;
    let read = |error: sqlx::Error| internal_db_error("read project counts", error);
    let total: i64 = counts.try_get("total").map_err(read)?;
    let abandoned: i64 = counts.try_get("abandoned").map_err(read)?;
    let incomplete: i64 = counts.try_get("incomplete").map_err(read)?;
    if total == 0 {
        return Err(ApiError::new(409, "project has no tasks"));
    }
    if abandoned > 0 || incomplete > 0 {
        return Err(ApiError::new(
            409,
            "project has tasks that are not completed",
        ));
    }
    let name = decrypt_name(
        &state.cryptor,
        &mut tx,
        org.as_uuid(),
        project.name_enc.clone(),
    )
    .await?;
    let updated: Option<String> = sqlx::query_scalar(
        "UPDATE projects SET status = 'COMPLETED', completed_at = now(), completed_by = $3 \
          WHERE id = $1 AND org_id = $2 AND status = 'ACTIVE' RETURNING CAST(status AS text)",
    )
    .bind(project_uuid)
    .bind(org.as_uuid())
    .bind(me.as_uuid())
    .fetch_optional(tx.conn())
    .await
    .map_err(|error| internal_db_error("complete project", error))?;
    // Lost the race to another request between the check above and here.
    let status = updated.ok_or_else(|| ApiError::new(409, "project is already completed"))?;
    // Read the channel ids BEFORE commit: the org GUC is transaction-scoped.
    let channels = channel_ids(&mut tx, org.as_uuid(), project_uuid).await?;
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit project complete", error))?;
    Ok(Json(ProjectDto {
        id: project_uuid.to_string(),
        name,
        channel_id: project.channel_id.to_string(),
        channel_ids: channels,
        status,
        can_complete: true,
    }))
}

pub async fn link_project_channel(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    request: Request<Body>,
) -> Result<Json<ProjectDto>, ApiError> {
    let (headers, raw) = read_body(request).await?;
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "POST", None)
            .await,
    )?;
    let channel_text = validate_link_body(&raw)?;
    // Either id failing to parse is the same 404 in legacy.
    let project_uuid = canonical_project_id(&project_id)?;
    let channel_uuid = Uuid::parse_str(&channel_text).map_err(|_| project_not_found())?;
    let org = parse_org(&principal.org_id)?;
    let me = parse_user(&principal.user_id)?;
    let mut tx = state
        .db
        .begin(Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin project link", error))?;
    let row = sqlx::query(
        "SELECT id, name_enc, channel_id, created_by, CAST(status AS text) AS status FROM projects p \
          WHERE id = $1 AND org_id = $2 AND channel_id IS NOT NULL",
    )
    .bind(project_uuid)
    .bind(org.as_uuid())
    .fetch_optional(tx.conn())
    .await
    .map_err(|error| internal_db_error("read project", error))?
    .ok_or_else(project_not_found)?;
    let project = project_row(&row)?;
    if !can_complete(project.created_by, me.as_uuid(), &principal.roles) {
        return Err(ApiError::new(
            403,
            "only the project owner or an org admin can change its channels",
        ));
    }
    let members = state
        .messaging
        .fetch_channel_members(channel_uuid, org.as_uuid(), me.as_uuid())
        .await?;
    if members.len() < 2 {
        return Err(ApiError::new(
            400,
            "a channel needs at least 2 members to be added to a project",
        ));
    }
    sqlx::query(
        "INSERT INTO project_channels (project_id, org_id, channel_id) VALUES ($1, $2, $3) \
         ON CONFLICT DO NOTHING",
    )
    .bind(project_uuid)
    .bind(org.as_uuid())
    .bind(channel_uuid)
    .execute(tx.conn())
    .await
    .map_err(|error| internal_db_error("link project channel", error))?;
    let name = decrypt_name(
        &state.cryptor,
        &mut tx,
        org.as_uuid(),
        project.name_enc.clone(),
    )
    .await?;
    let channels = channel_ids(&mut tx, org.as_uuid(), project_uuid).await?;
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit project link", error))?;
    Ok(Json(ProjectDto {
        id: project_uuid.to_string(),
        name,
        channel_id: project.channel_id.to_string(),
        channel_ids: channels,
        status: project.status.clone(),
        can_complete: can_complete(project.created_by, me.as_uuid(), &principal.roles),
    }))
}

/// `LinkProjectChannelRequest`: `channelId: str = Field(min_length=1, max_length=64)`.
fn validate_link_body(raw: &RawBody) -> Result<String, ApiError> {
    let map = body_object(raw).map_err(|error| validation_error(vec![error]))?;
    body_string(map, "channelId", 1, 64).map_err(|error| validation_error(vec![error]))
}

/// `CreateProjectRequest`: `name` 1..200 characters whose trimmed form must not be empty, and `channelIds`
/// a required, non-empty list of at most 20 strings. Every failing field is reported together.
fn validate_create_body(raw: &RawBody) -> Result<(String, Vec<String>), ApiError> {
    let map = body_object(raw).map_err(|error| validation_error(vec![error]))?;
    let mut errors = Vec::new();
    let name = match body_string(map, "name", 1, 200) {
        Ok(name) if py_strip(&name).is_empty() => {
            let mut ctx = Map::new();
            ctx.insert(
                "error".to_owned(),
                json!("name must not be empty or whitespace-only"),
            );
            errors.push(
                FieldError::new(
                    "value_error",
                    vec![Loc::from("body"), Loc::from("name")],
                    "Value error, name must not be empty or whitespace-only",
                    json!(name),
                )
                .with_ctx(ctx),
            );
            None
        }
        Ok(name) => Some(py_strip(&name).to_owned()),
        Err(error) => {
            errors.push(error);
            None
        }
    };
    let channels = if map.contains_key("channelIds") {
        match body_string_list(map, "channelIds", MAX_CHANNELS_PER_TASK) {
            Ok(list) if list.is_empty() => {
                let mut ctx = Map::new();
                ctx.insert("field_type".to_owned(), json!("List"));
                ctx.insert("min_length".to_owned(), json!(1));
                ctx.insert("actual_length".to_owned(), json!(0));
                errors.push(
                    FieldError::new(
                        "too_short",
                        vec![Loc::from("body"), Loc::from("channelIds")],
                        "List should have at least 1 item after validation, not 0",
                        json!([]),
                    )
                    .with_ctx(ctx),
                );
                None
            }
            Ok(list) => Some(list),
            Err(found) => {
                errors.extend(found);
                None
            }
        }
    } else {
        errors.push(FieldError::new(
            "missing",
            vec![Loc::from("body"), Loc::from("channelIds")],
            "Field required",
            Value::Object(map.clone()),
        ));
        None
    };
    match (name, channels) {
        (Some(name), Some(channels)) if errors.is_empty() => Ok((name, channels)),
        _ => Err(validation_error(errors)),
    }
}

/// Standalone project creation. Always 201, including when the name already existed.
pub async fn create_project(
    State(state): State<AppState>,
    request: Request<Body>,
) -> Result<(StatusCode, Json<ProjectDto>), ApiError> {
    let (headers, raw) = read_body(request).await?;
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "POST", None)
            .await,
    )?;
    let (raw_name, requested) = validate_create_body(&raw)?;
    let org = parse_org(&principal.org_id)?;
    let me = parse_user(&principal.user_id)?;

    // `list(dict.fromkeys(str(uuid.UUID(c)) ...))`: an unparsable id is an unhandled ValueError (500).
    let mut channels: Vec<Uuid> = Vec::new();
    for value in &requested {
        let id = crate::comments::parse_uuid(value)?;
        if !channels.contains(&id) {
            channels.push(id);
        }
    }
    for channel in &channels {
        let members = state
            .messaging
            .fetch_channel_members(*channel, org.as_uuid(), me.as_uuid())
            .await?;
        if members.len() < 2 {
            return Err(ApiError::new(
                400,
                format!("channel {channel} needs at least 2 members to be part of a project"),
            ));
        }
    }

    let name = normalize_project_name(&raw_name);
    if name.is_empty() {
        return Err(ApiError::new(400, "project name must not be blank"));
    }
    let hash = state.cryptor.blind_index(&name);
    let project = Uuid::now_v7();
    let mut tx = state
        .db
        .begin(Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin project create", error))?;
    let name_enc = state
        .cryptor
        .encrypt(&mut tx, &org.as_uuid().to_string(), Some(&name))
        .await
        .map_err(|error| internal_db_error("encrypt project name", error))?;
    let inserted: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO projects (id, org_id, name_enc, name_hash, channel_id, created_by) \
         VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (org_id, name_hash) DO NOTHING RETURNING id",
    )
    .bind(project)
    .bind(org.as_uuid())
    .bind(name_enc)
    .bind(hash.as_slice())
    .bind(channels[0])
    .bind(me.as_uuid())
    .fetch_optional(tx.conn())
    .await
    .map_err(|error| internal_db_error("insert project", error))?;
    if inserted.is_none() {
        // The name already exists for this org: a retry of this exact request, or a genuine collision.
        // Either way the project that already won is returned rather than an error.
        let row = sqlx::query(
            "SELECT id, name_enc, channel_id, created_by, CAST(status AS text) AS status FROM projects p \
              WHERE org_id = $1 AND name_hash = $2",
        )
        .bind(org.as_uuid())
        .bind(hash.as_slice())
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| internal_db_error("read existing project", error))?
        .ok_or_else(ApiError::internal)?;
        let existing = project_row(&row)?;
        let existing_name = decrypt_name(
            &state.cryptor,
            &mut tx,
            org.as_uuid(),
            existing.name_enc.clone(),
        )
        .await?;
        let existing_channels = channel_ids(&mut tx, org.as_uuid(), existing.id).await?;
        tx.commit()
            .await
            .map_err(|error| internal_db_error("commit project create", error))?;
        return Ok((
            StatusCode::CREATED,
            Json(ProjectDto {
                id: existing.id.to_string(),
                name: if existing_name.is_empty() {
                    name
                } else {
                    existing_name
                },
                channel_id: existing.channel_id.to_string(),
                channel_ids: existing_channels,
                status: existing.status.clone(),
                can_complete: can_complete(existing.created_by, me.as_uuid(), &principal.roles),
            }),
        ));
    }
    for channel in &channels {
        sqlx::query(
            "INSERT INTO project_channels (project_id, org_id, channel_id) VALUES ($1, $2, $3) \
             ON CONFLICT DO NOTHING",
        )
        .bind(project)
        .bind(org.as_uuid())
        .bind(*channel)
        .execute(tx.conn())
        .await
        .map_err(|error| internal_db_error("link project channel", error))?;
    }
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit project create", error))?;
    Ok((
        StatusCode::CREATED,
        Json(ProjectDto {
            id: project.to_string(),
            name,
            channel_id: channels[0].to_string(),
            channel_ids: channels.iter().map(Uuid::to_string).collect(),
            status: "ACTIVE".to_owned(),
            can_complete: true,
        }),
    ))
}

// ---------------------------------------------------------------------------------------------
// Used by task creation (`POST /tasks`): resolve/create a project by name, and link channels
// ---------------------------------------------------------------------------------------------

/// `projects.ProjectResolution`.
#[derive(Clone, Debug)]
pub(crate) struct ProjectResolution {
    pub project_id: Uuid,
    pub name: String,
    pub channel_id: Uuid,
}

/// `_ensure_project_channel_link`: `project_channels` mirrors `projects.channel_id`; called on both the
/// create and reuse paths so a project resolved before migration 018 still ends up linked.
pub(crate) async fn ensure_project_channel_link(
    tx: &mut Tx,
    org: Uuid,
    project: Uuid,
    channel: Uuid,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO project_channels (project_id, org_id, channel_id) VALUES ($1, $2, $3) \
         ON CONFLICT DO NOTHING",
    )
    .bind(project)
    .bind(org)
    .bind(channel)
    .execute(tx.conn())
    .await
    .map_err(|error| internal_db_error("link project channel", error))?;
    Ok(())
}

/// `resolve_or_create_project`: one org-scoped project and its private channel, atomically.
///
/// The advisory lock is held through the messaging request and the channel-id update. A failed create rolls
/// the project row back with this same transaction; a crash after messaging-svc commits but before this
/// transaction commits can leave only an unreferenced, creator-only locked channel.
pub(crate) async fn resolve_or_create_project(
    state: &AppState,
    org: Uuid,
    creator: Uuid,
    raw_name: &str,
) -> Result<ProjectResolution, ApiError> {
    let name = normalize_project_name(raw_name);
    if name.is_empty() {
        return Err(ApiError::new(400, "project name must not be blank"));
    }
    let hash = state.cryptor.blind_index(&name);
    let mut tx = state
        .db
        .begin(Tenant::new(bliss_db::OrgId::new(org)))
        .await
        .map_err(|error| internal_db_error("begin project resolve", error))?;
    sqlx::query("SET LOCAL lock_timeout = '10s'")
        .execute(tx.conn())
        .await
        .map_err(|error| internal_db_error("set lock timeout", error))?;
    // Checked once without the lock (the common reuse path) and again under it.
    for locked in [false, true] {
        if locked {
            sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1), hashtext($2))")
                .bind(org.to_string())
                .bind(hex(&hash))
                .execute(tx.conn())
                .await
                .map_err(|error| internal_db_error("project advisory lock", error))?;
        }
        let existing = sqlx::query(
            "SELECT id, name_enc, channel_id FROM projects WHERE org_id = $1 AND name_hash = $2",
        )
        .bind(org)
        .bind(hash.as_slice())
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| internal_db_error("read project by hash", error))?;
        if let Some(row) = existing {
            let read = |error: sqlx::Error| internal_db_error("read project row", error);
            let channel: Option<Uuid> = row.try_get("channel_id").map_err(read)?;
            let Some(channel) = channel else {
                return Err(ApiError::new(
                    503,
                    "project channel is not ready; retry task creation",
                ));
            };
            let id: Uuid = row.try_get("id").map_err(read)?;
            let name_enc: Option<Vec<u8>> = row.try_get("name_enc").map_err(read)?;
            let existing_name = decrypt_name(&state.cryptor, &mut tx, org, name_enc).await?;
            ensure_project_channel_link(&mut tx, org, id, channel).await?;
            tx.commit()
                .await
                .map_err(|error| internal_db_error("commit project resolve", error))?;
            return Ok(ProjectResolution {
                project_id: id,
                name: if existing_name.is_empty() {
                    name
                } else {
                    existing_name
                },
                channel_id: channel,
            });
        }
    }
    let project = Uuid::now_v7();
    let name_enc = state
        .cryptor
        .encrypt(&mut tx, &org.to_string(), Some(&name))
        .await
        .map_err(|error| internal_db_error("encrypt project name", error))?;
    sqlx::query(
        "INSERT INTO projects (id, org_id, name_enc, name_hash, channel_id, created_by) \
         VALUES ($1, $2, $3, $4, NULL, $5)",
    )
    .bind(project)
    .bind(org)
    .bind(name_enc)
    .bind(hash.as_slice())
    .bind(creator)
    .execute(tx.conn())
    .await
    .map_err(|error| internal_db_error("insert project", error))?;
    let channel = state
        .messaging
        .create_project_channel(org, creator, &name)
        .await?;
    sqlx::query(
        "UPDATE projects SET channel_id = $1, updated_at = now() WHERE id = $2 AND org_id = $3",
    )
    .bind(channel)
    .bind(project)
    .bind(org)
    .execute(tx.conn())
    .await
    .map_err(|error| internal_db_error("set project channel", error))?;
    ensure_project_channel_link(&mut tx, org, project, channel).await?;
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit project create", error))?;
    Ok(ProjectResolution {
        project_id: project,
        name,
        channel_id: channel,
    })
}

/// `link_channels_to_project`: every channel that went into a NEW project's scope is linked into its
/// `project_channels`. A channel that cannot be resolved (deleted, wrong org, caller not a member) or has
/// fewer than 2 real members is silently skipped rather than failing the task.
pub(crate) async fn link_channels_to_project(
    state: &AppState,
    tx: &mut Tx,
    org: Uuid,
    project: Uuid,
    channels: &[Uuid],
    caller: Uuid,
) -> Result<(), ApiError> {
    for channel in channels {
        let Ok(members) = state
            .messaging
            .fetch_channel_members(*channel, org, caller)
            .await
        else {
            continue;
        };
        if members.len() < 2 {
            continue;
        }
        ensure_project_channel_link(tx, org, project, *channel).await?;
    }
    Ok(())
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(error: &ApiError) -> Vec<Value> {
        match &error.body("")["error"]["details"]["fields"] {
            Value::Array(items) => items.clone(),
            _ => Vec::new(),
        }
    }

    #[test]
    fn names_are_stripped_and_whitespace_collapsed_like_python() {
        assert_eq!(
            normalize_project_name("  Q4   Launch \t\n Plan "),
            "Q4 Launch Plan"
        );
        assert_eq!(
            normalize_project_name("a\u{a0}b\u{1f}c"),
            "a b c",
            "NBSP and U+001F are Python whitespace"
        );
        assert_eq!(normalize_project_name(" \t "), "");
        assert_eq!(
            normalize_project_name("Ünï  Çode"),
            "Ünï Çode",
            "case and accents are kept"
        );
    }

    #[test]
    fn completion_is_for_the_creator_or_an_org_admin() {
        let (creator, other) = (Uuid::now_v7(), Uuid::now_v7());
        assert!(can_complete(creator, creator, &[]));
        assert!(!can_complete(creator, other, &["member".to_owned()]));
        assert!(can_complete(creator, other, &["org_admin".to_owned()]));
    }

    #[test]
    fn the_read_gate_binds_the_caller_everywhere() {
        let sql = authorized_project("$2");
        // Legacy `_AUTHORIZED_PROJECT` names `:me` five times: created_by, t.sender_id, ta.assignee_id, s.sender_id, `= ANY`.
        assert_eq!(sql.matches("$2").count(), 5);
        assert!(sql.contains("task_schedules") && sql.contains("= ANY(s.assignee_ids)"));
    }

    #[test]
    fn create_body_reports_every_failing_field_with_pydantic_shapes() {
        let error = validate_create_body(&RawBody::Json(json!({"name": "  ", "channelIds": []})))
            .unwrap_err();
        assert_eq!(error.status(), 422);
        let found = fields(&error);
        assert_eq!(found[0]["type"], "value_error");
        assert_eq!(found[0]["loc"], json!(["body", "name"]));
        assert_eq!(found[1]["type"], "too_short");
        assert_eq!(found[1]["loc"], json!(["body", "channelIds"]));

        let missing = validate_create_body(&RawBody::Json(json!({"name": "ok"}))).unwrap_err();
        assert_eq!(fields(&missing)[0]["type"], "missing");

        let too_many: Vec<String> = (0..21).map(|n| n.to_string()).collect();
        let long = validate_create_body(&RawBody::Json(
            json!({"name": "ok", "channelIds": too_many}),
        ))
        .unwrap_err();
        assert_eq!(fields(&long)[0]["type"], "too_long");

        let (name, channels) = validate_create_body(&RawBody::Json(
            json!({"name": "  Roadmap  ", "channelIds": ["a", "b"]}),
        ))
        .unwrap();
        assert_eq!(
            (name.as_str(), channels.len()),
            ("Roadmap", 2),
            "the validator stores the trimmed name"
        );
    }

    #[test]
    fn link_body_requires_a_bounded_channel_id() {
        assert!(validate_link_body(&RawBody::Json(json!({"channelId": "c"}))).is_ok());
        for bad in [
            json!({}),
            json!({"channelId": ""}),
            json!({"channelId": "x".repeat(65)}),
            json!({"channelId": 5}),
        ] {
            assert_eq!(
                validate_link_body(&RawBody::Json(bad))
                    .unwrap_err()
                    .status(),
                422
            );
        }
    }

    #[test]
    fn project_json_keeps_the_pydantic_field_order() {
        let dto = ProjectDto {
            id: "i".into(),
            name: "n".into(),
            channel_id: "c".into(),
            channel_ids: vec![],
            status: "ACTIVE".into(),
            can_complete: true,
        };
        let keys: Vec<String> = serde_json::to_value(&dto)
            .unwrap()
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        assert_eq!(
            keys,
            [
                "id",
                "name",
                "channelId",
                "channelIds",
                "status",
                "canComplete"
            ]
        );
    }
}
