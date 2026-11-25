#![allow(clippy::result_large_err)]

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use bliss_auth::authenticate::{AuthFailure, Authenticator, Principal};
use bliss_auth::jwks::HttpJwksFetcher;
use bliss_crypto::pg::PgDekStore;
use bliss_crypto::{Cryptor, DevKekProvider};
use bliss_db::system::SystemPurpose;
use bliss_db::{Db, OrgId, Tenant, Tx, UserId};
use bliss_error::ApiError;
use bliss_redis::Redis;
use metrics_exporter_prometheus::PrometheusHandle;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::Row;
use uuid::Uuid;

use crate::deadline_rules::TimeZoneResolver;
use crate::messaging::MessagingClient;
use crate::middleware::RateLimiter;
use crate::{
    analytics, availability, comments, create, export, internal, participants, projects, reads,
    reassign, reviews, schedules,
};

pub type AuthFlow = Authenticator<HttpJwksFetcher, Redis>;
pub type AuthResult = Result<Principal, AuthFailure>;

tokio::task_local! {
    /// The bearer verification the principal middleware already performed for THIS request:
    /// `(authorization header, method, result)`.
    pub(crate) static VERIFIED: (Option<String>, String, AuthResult);
}

/// The authenticator as handlers see it: `verify_bearer` returns the result the principal middleware
/// already computed for the same header and method (legacy `require_principal` reuses
/// `request.state.principal`), and only verifies again when called outside a request or with other
/// inputs. Everything else (`guard`, ...) is the underlying [`AuthFlow`] through `Deref`.
pub struct CachedAuth {
    pub inner: Arc<AuthFlow>,
}

impl CachedAuth {
    pub fn new(inner: Arc<AuthFlow>) -> Self {
        Self { inner }
    }

    pub async fn verify_bearer(
        &self,
        authorization: Option<&str>,
        method: &str,
        request_id: Option<&str>,
    ) -> AuthResult {
        let cached = VERIFIED
            .try_with(|(header, verified_method, result)| {
                (header.as_deref() == authorization && verified_method == method)
                    .then(|| result.clone())
            })
            .ok()
            .flatten();
        match cached {
            Some(result) => result,
            None => {
                self.inner
                    .verify_bearer(authorization, method, request_id)
                    .await
            }
        }
    }
}

impl std::ops::Deref for CachedAuth {
    type Target = AuthFlow;
    fn deref(&self) -> &AuthFlow {
        &self.inner
    }
}

pub type TaskCryptor = Cryptor<DevKekProvider, PgDekStore>;

#[derive(Clone)]
pub struct AppState {
    pub db: Db,
    pub auth: Arc<CachedAuth>,
    pub cryptor: Arc<TaskCryptor>,
    pub messaging: Arc<MessagingClient>,
    pub internal_token: Arc<str>,
    pub image_tag: Arc<str>,
    pub metrics: PrometheusHandle,
    pub web_origin: Arc<str>,
    pub production: bool,
    pub trusted_proxy_hops: usize,
    pub rate_limiter: Arc<RateLimiter>,
    /// IANA time-zone resolution (owner decision D-T1): `UnconfiguredResolver` until it is decided.
    pub zones: Arc<dyn TimeZoneResolver>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskAction {
    Acknowledge,
    Complete,
    Ignore,
    Leave,
}

impl TaskAction {
    fn target_status(self) -> &'static str {
        match self {
            Self::Acknowledge => "ACKNOWLEDGED",
            Self::Complete => "COMPLETED",
            Self::Ignore => "IGNORED",
            Self::Leave => "LEFT",
        }
    }

    fn verb(self) -> &'static str {
        match self {
            Self::Acknowledge => "acknowledge",
            Self::Complete => "complete",
            Self::Ignore => "ignore",
            Self::Leave => "leave",
        }
    }

    fn event_type(self) -> &'static str {
        match self {
            Self::Acknowledge => "task.acknowledged",
            Self::Complete => "task.completed",
            Self::Ignore => "task.ignored",
            Self::Leave => "task.left",
        }
    }

    fn update_sql(self) -> &'static str {
        match self {
            Self::Acknowledge => {
                "UPDATE task_assignees \
                 SET status = 'ACKNOWLEDGED', status_version = status_version + 1, acknowledged_at = now() \
                 WHERE org_id = $1 AND task_id = $2 AND assignee_id = $3 AND status = 'SENT' \
                 AND NOT EXISTS (SELECT 1 FROM tasks dl WHERE dl.id = task_assignees.task_id \
                                 AND dl.org_id = $1 AND dl.deadline_at <= now()) \
                 RETURNING status::text AS status, status_version"
            }
            Self::Complete => {
                "UPDATE task_assignees \
                 SET status = 'COMPLETED', status_version = status_version + 1, completed_at = now() \
                 WHERE org_id = $1 AND task_id = $2 AND assignee_id = $3 AND status = 'ACKNOWLEDGED' \
                 AND NOT EXISTS (SELECT 1 FROM tasks dl WHERE dl.id = task_assignees.task_id \
                                 AND dl.org_id = $1 AND dl.deadline_at <= now()) \
                 RETURNING status::text AS status, status_version"
            }
            Self::Ignore => {
                "UPDATE task_assignees \
                 SET status = 'IGNORED', status_version = status_version + 1, \
                     sender_dismissed = true, ignored_at = now() \
                 WHERE org_id = $1 AND task_id = $2 AND assignee_id = $3 AND status = 'SENT' \
                 AND NOT EXISTS (SELECT 1 FROM tasks dl WHERE dl.id = task_assignees.task_id \
                                 AND dl.org_id = $1 AND dl.deadline_at <= now()) \
                 RETURNING status::text AS status, status_version"
            }
            Self::Leave => {
                "UPDATE task_assignees \
                 SET status = 'LEFT', status_version = status_version + 1, left_at = now() \
                 WHERE org_id = $1 AND task_id = $2 AND assignee_id = $3 AND status = 'ACKNOWLEDGED' \
                 AND NOT EXISTS (SELECT 1 FROM tasks dl WHERE dl.id = task_assignees.task_id \
                                 AND dl.org_id = $1 AND dl.deadline_at <= now()) \
                 RETURNING status::text AS status, status_version"
            }
        }
    }

    fn is_idempotent(self, status: &str) -> bool {
        status == self.target_status()
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransitionResponse {
    pub status: String,
    pub status_version: i32,
}

struct AssignmentState {
    status: String,
    status_version: i32,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .route("/metrics", get(metrics))
        .route(
            "/api/v1/projects",
            get(projects::list_projects).post(projects::create_project),
        )
        .route("/api/v1/projects/by-name", get(projects::project_by_name))
        .route(
            "/api/v1/projects/{project_id}",
            get(projects::project_detail),
        )
        .route(
            "/api/v1/projects/{project_id}/complete",
            post(projects::complete_project),
        )
        .route(
            "/api/v1/projects/{project_id}/channels",
            post(projects::link_project_channel),
        )
        .route("/api/v1/tasks", post(create::create_task))
        .route("/api/v1/tasks/inbox", get(reads::inbox))
        .route("/api/v1/tasks/sticky", get(reads::sticky))
        .route("/api/v1/tasks/assigned", get(reads::assigned))
        .route("/api/v1/tasks/sent", get(reads::sent))
        .route("/api/v1/tasks/{task_id}/detail", get(reads::task_detail))
        .route(
            "/api/v1/tasks/{task_id}/assignees/me/acknowledge",
            post(acknowledge),
        )
        .route(
            "/api/v1/tasks/{task_id}/assignees/me/complete",
            post(complete),
        )
        .route("/api/v1/tasks/{task_id}/assignees/me/ignore", post(ignore))
        .route("/api/v1/tasks/{task_id}/assignees/me/leave", post(leave))
        .route(
            "/api/v1/tasks/{task_id}/comments",
            get(comments::list_comments).post(comments::create_comment),
        )
        .route(
            "/api/v1/tasks/{task_id}/comments/{comment_id}/replies",
            get(comments::list_replies).post(comments::create_reply),
        )
        .route(
            "/api/v1/tasks/{task_id}/assignees/{assignee_id}/review",
            post(reviews::review_assignment),
        )
        .route("/api/v1/tasks/export", get(export::export_tasks))
        .route(
            "/api/v1/tasks/analytics/overview",
            get(analytics::workspace_overview),
        )
        .route(
            "/api/v1/tasks/{task_id}/analytics",
            get(analytics::task_analytics),
        )
        .route(
            "/api/v1/tasks/channels/{channel_id}/analytics",
            get(analytics::channel_analytics),
        )
        .route(
            "/api/v1/tasks/projects/{project_id}/analytics",
            get(analytics::project_analytics),
        )
        .route(
            "/api/v1/tasks/availability",
            get(availability::get_availability),
        )
        .route(
            "/api/v1/tasks/availability/hidden",
            post(availability::hide_user_route),
        )
        .route(
            "/api/v1/tasks/availability/hidden/{user_id}",
            delete(availability::unhide_user_route),
        )
        .route(
            "/api/v1/tasks/schedules",
            get(schedules::list_schedules_route),
        )
        .route(
            "/api/v1/tasks/schedules/{schedule_id}",
            delete(schedules::cancel_schedule_route).patch(schedules::update_schedule_route),
        )
        .route(
            "/api/v1/tasks/{task_id}/assignees",
            post(participants::add_participants_route),
        )
        .route(
            "/api/v1/tasks/{task_id}/assignees/{assignee_id}",
            delete(participants::withdraw_participant_route),
        )
        .route(
            "/api/v1/internal/tasks/attribution",
            post(internal::attribution_route),
        )
        .route(
            "/api/v1/internal/tasks/by-title/{title}",
            delete(internal::delete_by_title_route),
        )
        .route(
            "/api/v1/tasks/{task_id}/reassign",
            post(reassign::reassign_task),
        )
        .route(
            "/api/v1/tasks/{task_id}/assignees/{assignee_id}/reassign",
            post(reassign::reassign_member),
        )
        .with_state(state)
}

async fn healthz(State(state): State<AppState>) -> Json<Value> {
    Json(json!({"status":"ok","version":state.image_tag.as_ref()}))
}

async fn readyz(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    // Legacy: `asyncio.wait_for(SELECT 1, 3.0)`; any failure or timeout is 503 `database unavailable`.
    let check = async {
        let mut tx = state
            .db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(|_| ApiError::new(503, "database unavailable"))?;
        sqlx::query("SELECT 1")
            .execute(tx.conn())
            .await
            .map_err(|_| ApiError::new(503, "database unavailable"))?;
        tx.commit()
            .await
            .map_err(|_| ApiError::new(503, "database unavailable"))?;
        Ok::<(), ApiError>(())
    };
    tokio::time::timeout(std::time::Duration::from_secs(3), check)
        .await
        .map_err(|_| ApiError::new(503, "database unavailable"))??;
    Ok(Json(json!({"status":"ready"})))
}

async fn metrics(
    State(state): State<AppState>,
) -> ([(axum::http::header::HeaderName, &'static str); 1], String) {
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "text/plain; version=0.0.4",
        )],
        state.metrics.render(),
    )
}

pub(crate) fn authenticated(result: AuthResult) -> Result<Principal, ApiError> {
    result.map_err(|error| ApiError::new(error.status, &error.detail))
}

pub(crate) fn parse_org(value: &str) -> Result<OrgId, ApiError> {
    OrgId::parse(value).map_err(|_| ApiError::new(401, "missing claims"))
}

pub(crate) fn parse_user(value: &str) -> Result<UserId, ApiError> {
    UserId::parse(value).map_err(|_| ApiError::new(401, "missing claims"))
}

async fn acknowledge(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<TransitionResponse>, ApiError> {
    transition(state, task_id, headers, TaskAction::Acknowledge).await
}

async fn complete(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<TransitionResponse>, ApiError> {
    transition(state, task_id, headers, TaskAction::Complete).await
}

async fn ignore(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<TransitionResponse>, ApiError> {
    transition(state, task_id, headers, TaskAction::Ignore).await
}

async fn leave(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<TransitionResponse>, ApiError> {
    transition(state, task_id, headers, TaskAction::Leave).await
}

async fn transition(
    state: AppState,
    task_id: String,
    headers: HeaderMap,
    action: TaskAction,
) -> Result<Json<TransitionResponse>, ApiError> {
    let authorization = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok());
    let principal = authenticated(state.auth.verify_bearer(authorization, "POST", None).await)?;
    let task_id = Uuid::parse_str(&task_id).map_err(|error| {
        tracing::error!(error = %error, "invalid task ID in transition route");
        ApiError::internal()
    })?;
    let response = apply_task_transition(&state.db, &principal, task_id, action).await?;
    Ok(Json(response))
}

pub async fn apply_task_transition(
    db: &Db,
    principal: &Principal,
    task_id: Uuid,
    action: TaskAction,
) -> Result<TransitionResponse, ApiError> {
    let org = parse_org(&principal.org_id)?;
    let me = parse_user(&principal.user_id)?;
    let mut tx = db
        .begin(Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin task transition", error))?;
    let org_id = org.as_uuid();
    let current = current_assignment(&mut tx, org_id, task_id, me.as_uuid()).await?;
    let Some(_) = current else {
        return Err(ApiError::new(404, "assignment not found"));
    };

    let updated = sqlx::query_as::<_, (String, i32)>(action.update_sql())
        .bind(org_id)
        .bind(task_id)
        .bind(me.as_uuid())
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| internal_db_error("update task assignment", error))?;

    if let Some((status, status_version)) = updated {
        let sender_id = sqlx::query_scalar::<_, Uuid>(
            "SELECT sender_id FROM tasks WHERE id = $1 AND org_id = $2",
        )
        .bind(task_id)
        .bind(org_id)
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| internal_db_error("resolve task sender", error))?
        .unwrap_or(me.as_uuid());
        let username = sqlx::query_scalar::<_, String>(
            "SELECT username FROM user_projection WHERE user_id = $1 AND org_id = $2",
        )
        .bind(me.as_uuid())
        .bind(org_id)
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| internal_db_error("resolve assignee username", error))?
        .filter(|name: &String| !name.is_empty())
        .unwrap_or_else(|| principal.username.clone());
        let occurred_at = database_timestamp(&mut tx).await?;
        let payload = transition_event(TransitionEvent {
            event_id: Uuid::now_v7(),
            org_id,
            task_id,
            assignee_id: me.as_uuid(),
            sender_id,
            status_version,
            username: &username,
            event_type: action.event_type(),
            occurred_at,
        });
        enqueue_task_event(&mut tx, task_id, payload).await?;
        tx.commit()
            .await
            .map_err(|error| internal_db_error("commit task transition", error))?;
        return Ok(TransitionResponse {
            status,
            status_version,
        });
    }

    let latest = current_assignment(&mut tx, org_id, task_id, me.as_uuid()).await?;
    if latest
        .as_ref()
        .is_some_and(|assignment| matches!(assignment.status.as_str(), "SENT" | "ACKNOWLEDGED"))
        && expire_task_if_due(&mut tx, org_id, task_id).await?
    {
        tx.commit()
            .await
            .map_err(|error| internal_db_error("commit missed task transition", error))?;
        return Err(ApiError::new(409, "the task's deadline has passed"));
    }

    tx.rollback()
        .await
        .map_err(|error| internal_db_error("rollback rejected task transition", error))?;
    let Some(latest) = latest else {
        return Err(ApiError::new(404, "assignment not found"));
    };
    if action.is_idempotent(&latest.status) {
        return Ok(TransitionResponse {
            status: latest.status,
            status_version: latest.status_version,
        });
    }
    Err(ApiError::new(
        409,
        format!("cannot {} from {}", action.verb(), latest.status),
    ))
}

async fn current_assignment(
    tx: &mut Tx,
    org_id: Uuid,
    task_id: Uuid,
    assignee_id: Uuid,
) -> Result<Option<AssignmentState>, ApiError> {
    let row = sqlx::query_as::<_, (String, i32)>(
        "SELECT status::text AS status, status_version FROM task_assignees \
         WHERE org_id = $1 AND task_id = $2 AND assignee_id = $3",
    )
    .bind(org_id)
    .bind(task_id)
    .bind(assignee_id)
    .fetch_optional(tx.conn())
    .await
    .map_err(|error| internal_db_error("load task assignment", error))?;
    Ok(row.map(|(status, status_version)| AssignmentState {
        status,
        status_version,
    }))
}

async fn expire_task_if_due(tx: &mut Tx, org_id: Uuid, task_id: Uuid) -> Result<bool, ApiError> {
    let task = sqlx::query(
        "SELECT sender_id, deadline_at IS NOT NULL AND deadline_at <= now() AS due \
         FROM tasks WHERE id = $1 AND org_id = $2 FOR UPDATE",
    )
    .bind(task_id)
    .bind(org_id)
    .fetch_optional(tx.conn())
    .await
    .map_err(|error| internal_db_error("check task deadline", error))?;
    let Some(task) = task else {
        return Ok(false);
    };
    let due: bool = task
        .try_get("due")
        .map_err(|error| internal_db_error("read task deadline", error))?;
    if !due {
        return Ok(false);
    }
    let sender_id: Uuid = task
        .try_get("sender_id")
        .map_err(|error| internal_db_error("read task sender", error))?;

    let missed = sqlx::query_as::<_, (Uuid, i32)>(
        "UPDATE task_assignees \
         SET status = 'MISSED', status_version = status_version + 1, missed_at = now() \
         WHERE org_id = $1 AND task_id = $2 AND status IN ('SENT', 'ACKNOWLEDGED') \
         RETURNING assignee_id, status_version",
    )
    .bind(org_id)
    .bind(task_id)
    .fetch_all(tx.conn())
    .await
    .map_err(|error| internal_db_error("mark deadline assignments missed", error))?;

    let assignee_ids: Vec<Uuid> = missed.iter().map(|(assignee_id, _)| *assignee_id).collect();
    let usernames = if assignee_ids.is_empty() {
        Vec::new()
    } else {
        sqlx::query(
            "SELECT user_id, username FROM user_projection \
             WHERE org_id = $1 AND user_id = ANY($2)",
        )
        .bind(org_id)
        .bind(&assignee_ids)
        .fetch_all(tx.conn())
        .await
        .map_err(|error| internal_db_error("resolve missed assignee usernames", error))?
    };
    let usernames: std::collections::HashMap<Uuid, String> = usernames
        .into_iter()
        .map(|row| {
            Ok((
                row.try_get("user_id")
                    .map_err(|error| internal_db_error("read missed assignee ID", error))?,
                row.try_get("username")
                    .map_err(|error| internal_db_error("read missed assignee username", error))?,
            ))
        })
        .collect::<Result<_, ApiError>>()?;

    for (assignee_id, status_version) in missed {
        let occurred_at = database_timestamp(tx).await?;
        let payload = transition_event(TransitionEvent {
            event_id: Uuid::now_v7(),
            org_id,
            task_id,
            assignee_id,
            sender_id,
            status_version,
            username: usernames.get(&assignee_id).map_or("", String::as_str),
            event_type: "task.missed",
            occurred_at,
        });
        enqueue_task_event(tx, task_id, payload).await?;
    }
    sqlx::query(
        "UPDATE tasks SET deadline_swept_at = COALESCE(deadline_swept_at, now()) \
         WHERE id = $1 AND org_id = $2",
    )
    .bind(task_id)
    .bind(org_id)
    .execute(tx.conn())
    .await
    .map_err(|error| internal_db_error("mark task deadline swept", error))?;
    Ok(true)
}

pub(crate) async fn database_timestamp(tx: &mut Tx) -> Result<String, ApiError> {
    sqlx::query_scalar(
        r#"SELECT to_char(clock_timestamp() AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"')"#,
    )
    .fetch_one(tx.conn())
    .await
    .map_err(|error| internal_db_error("read event timestamp", error))
}

struct TransitionEvent<'a> {
    event_id: Uuid,
    org_id: Uuid,
    task_id: Uuid,
    assignee_id: Uuid,
    sender_id: Uuid,
    status_version: i32,
    username: &'a str,
    event_type: &'a str,
    occurred_at: String,
}

fn transition_event(event: TransitionEvent<'_>) -> Value {
    json!({
        "eventId": event.event_id.to_string(),
        "orgId": event.org_id.to_string(),
        "occurredAt": event.occurred_at,
        "type": event.event_type,
        "taskId": event.task_id.to_string(),
        "assigneeId": event.assignee_id.to_string(),
        "senderId": event.sender_id.to_string(),
        "statusVersion": event.status_version,
        "assigneeUsername": event.username,
    })
}

pub(crate) async fn enqueue_task_event(
    tx: &mut Tx,
    task_id: Uuid,
    payload: Value,
) -> Result<(), ApiError> {
    let payload = serde_json::to_string(&payload)
        .map_err(|error| internal_db_error("encode task event", error))?;
    sqlx::query(
        "INSERT INTO outbox (id, topic, kafka_key, payload) \
         VALUES ($1, 'task.events.v1', $2, CAST($3 AS jsonb))",
    )
    .bind(Uuid::now_v7())
    .bind(task_id.to_string())
    .bind(payload)
    .execute(tx.conn())
    .await
    .map_err(|error| internal_db_error("enqueue task event", error))?;
    Ok(())
}

pub(crate) fn internal_db_error(context: &'static str, error: impl std::fmt::Display) -> ApiError {
    tracing::error!(context, error = %error, "task-svc database operation failed");
    ApiError::internal()
}

#[cfg(test)]
mod tests {
    use super::{TaskAction, TransitionEvent, transition_event};
    use serde_json::json;
    use uuid::Uuid;

    #[test]
    fn task_actions_only_treat_their_target_state_as_idempotent() {
        let cases = [
            (TaskAction::Acknowledge, "ACKNOWLEDGED", "task.acknowledged"),
            (TaskAction::Complete, "COMPLETED", "task.completed"),
            (TaskAction::Ignore, "IGNORED", "task.ignored"),
            (TaskAction::Leave, "LEFT", "task.left"),
        ];
        for (action, target, event_type) in cases {
            assert!(!action.is_idempotent("SENT"));
            assert!(action.is_idempotent(target));
            assert_eq!(action.event_type(), event_type);
        }
    }

    #[test]
    fn lifecycle_event_keeps_legacy_envelope_and_field_names() {
        let event_id = Uuid::nil();
        let org_id = Uuid::from_u128(0x11111111111141118111111111111111);
        let task_id = Uuid::from_u128(0x22222222222242228222222222222222);
        let assignee_id = Uuid::from_u128(0x33333333333343338333333333333333);
        let sender_id = Uuid::from_u128(0x44444444444444448444444444444444);
        let event = transition_event(TransitionEvent {
            event_id,
            org_id,
            task_id,
            assignee_id,
            sender_id,
            status_version: 3,
            username: "Ada",
            event_type: "task.completed",
            occurred_at: "2026-01-02T03:04:05.006Z".to_owned(),
        });
        assert_eq!(
            event,
            json!({
                "eventId": event_id.to_string(),
                "orgId": org_id.to_string(),
                "occurredAt": "2026-01-02T03:04:05.006Z",
                "type": "task.completed",
                "taskId": task_id.to_string(),
                "assigneeId": assignee_id.to_string(),
                "senderId": sender_id.to_string(),
                "statusVersion": 3,
                "assigneeUsername": "Ada",
            })
        );
    }
}
