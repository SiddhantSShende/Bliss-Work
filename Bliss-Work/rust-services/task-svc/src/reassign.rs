//! Reassignment: the Rust port of `services/task-svc/app/routes/reassign.py`.
//!
//! * `POST /api/v1/tasks/{task_id}/reassign` reopens a finished task for the people it was last
//!   with. COMPLETED rows always win (only they come back); otherwise the whole task comes back
//!   only when every row shares one of LEFT / IGNORED. Anyone still active makes the task "open"
//!   (409), MISSED is never reopened, and a task past its deadline is refused.
//! * `POST /api/v1/tasks/{task_id}/assignees/{assignee_id}/reassign` hands one member's row back
//!   (COMPLETED / LEFT / IGNORED) whatever the rest of the task is doing.
//!
//! Per reopened row: status SENT, `status_version + 1`, `assigned_at = now()`, acknowledgement and
//! completion stamps cleared; the whole-task route also bumps `reassign_count` / `reassigned_at`
//! (the single-member route does not, exactly as the legacy SQL). `ignored_at` / `left_at` stay as
//! history (analytics read the CURRENT status), and an ignored row is un-dismissed
//! (`sender_dismissed = false`) so the reopened assignment is visible to the allocator again. The
//! allocator's review columns are left alone. The event is `task.assigned` (downstream already handles a repeat). Project
//! channel membership is synced AFTER commit and a failure there only sets
//! `projectChannelSyncFailed` in the response.
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use bliss_auth::authenticate::Principal;
use bliss_db::{Db, Tenant, Tx};
use bliss_error::ApiError;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::app::{
    AppState, TaskCryptor, authenticated, database_timestamp, enqueue_task_event,
    internal_db_error, parse_org, parse_user,
};
use crate::comments::bearer;
use crate::events::{TaskAssigned, dedupe_in_order, task_assigned};
use crate::messaging::MessagingClient;
use crate::task_context::{TaskContext, task_context};

const ACTIVE: [&str; 2] = ["SENT", "ACKNOWLEDGED"];
/// A whole task sharing one of these outcomes (and nobody active) is handed back in full.
const WHOLE_TASK_REOPENABLE: [&str; 2] = ["LEFT", "IGNORED"];
/// One member can be reassigned on their own from these outcomes. MISSED is the deadline sweeper's
/// outcome and is deliberately not reopened.
const MEMBER_REOPENABLE: [&str; 3] = ["COMPLETED", "LEFT", "IGNORED"];

pub async fn reassign_task(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "POST", None)
            .await,
    )?;
    reassign_whole_task(
        &state.db,
        &state.cryptor,
        &state.messaging,
        &principal,
        &task_id,
    )
    .await
    .map(Json)
}

pub async fn reassign_member(
    State(state): State<AppState>,
    Path((task_id, assignee_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "POST", None)
            .await,
    )?;
    reassign_one_member(
        &state.db,
        &state.cryptor,
        &state.messaging,
        &principal,
        &task_id,
        &assignee_id,
    )
    .await
    .map(Json)
}

/// Which single status a whole-task reassign reopens, given that nobody is active.
/// `None` means there is nothing to reassign (no rows, a MISSED/mixed LEFT+IGNORED task, ...).
pub(crate) fn whole_task_reopen_status(statuses: &[String]) -> Option<&'static str> {
    if statuses.iter().any(|status| status == "COMPLETED") {
        return Some("COMPLETED");
    }
    let first = statuses.first()?;
    if statuses.iter().all(|status| status == first) {
        return WHOLE_TASK_REOPENABLE
            .iter()
            .copied()
            .find(|candidate| *candidate == first);
    }
    None
}

pub async fn reassign_whole_task(
    db: &Db,
    cryptor: &TaskCryptor,
    messaging: &MessagingClient,
    principal: &Principal,
    task_id: &str,
) -> Result<Value, ApiError> {
    let org = parse_org(&principal.org_id)?;
    let me = parse_user(&principal.user_id)?;
    let (org_id, me_id) = (org.as_uuid(), me.as_uuid());
    // An unparsable id is a 404 here (the legacy route checks it before touching the database).
    let task_uuid = Uuid::parse_str(task_id).map_err(|_| ApiError::new(404, "task not found"))?;
    let mut tx = db
        .begin(Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin reassign", error))?;
    let task = task_context(&mut tx, org_id, task_uuid).await?;
    // The allocator's call, same as withdrawing a participant.
    if task.sender_id != me_id {
        return Err(ApiError::new(403, "only the allocator can reassign a task"));
    }

    // Locked so two clicks (or two devices) serialise: the second finds the rows already SENT.
    let rows = sqlx::query_as::<_, (Uuid, String)>(
        "SELECT assignee_id, status::text AS status FROM task_assignees \
         WHERE org_id = $1 AND task_id = $2 FOR UPDATE",
    )
    .bind(org_id)
    .bind(task_uuid)
    .fetch_all(tx.conn())
    .await
    .map_err(|error| internal_db_error("lock task assignees", error))?;
    if rows
        .iter()
        .any(|(_, status)| ACTIVE.contains(&status.as_str()))
    {
        return Err(ApiError::new(409, "task is not completed"));
    }
    let statuses: Vec<String> = rows.into_iter().map(|(_, status)| status).collect();
    let Some(reopen_status) = whole_task_reopen_status(&statuses) else {
        return Err(ApiError::new(409, "task has nothing to reassign"));
    };
    // Reopened work would already be late and the deadline sweeper has run.
    if task.past_deadline {
        return Err(ApiError::new(
            409,
            "cannot reassign after the task's deadline",
        ));
    }

    let mut reopened = sqlx::query_as::<_, (Uuid, i32)>(
        "UPDATE task_assignees \
         SET status = 'SENT', status_version = status_version + 1, \
             assigned_at = now(), acknowledged_at = NULL, completed_at = NULL, \
             sender_dismissed = false, \
             reassign_count = reassign_count + 1, reassigned_at = now() \
         WHERE org_id = $1 AND task_id = $2 AND status::text = $3 \
         RETURNING assignee_id, status_version",
    )
    .bind(org_id)
    .bind(task_uuid)
    .bind(reopen_status)
    .fetch_all(tx.conn())
    .await
    .map_err(|error| internal_db_error("reopen assignments", error))?;
    // Deterministic event order, whatever order PostgreSQL updated in.
    reopened.sort_by_key(|(assignee_id, _)| assignee_id.to_string());

    let sender_id = task.sender_id;
    let member_ids = dedupe_in_order(
        std::iter::once(sender_id.to_string()).chain(
            reopened
                .iter()
                .map(|(assignee_id, _)| assignee_id.to_string()),
        ),
    );
    enqueue_reassigned_events(
        &mut tx,
        cryptor,
        principal,
        org_id,
        task_uuid,
        &task,
        &reopened,
        &member_ids,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit reassign", error))?;

    let reassigned: Vec<Uuid> = reopened
        .iter()
        .map(|(assignee_id, _)| *assignee_id)
        .collect();
    let sync_failed = match task.project_channel_id {
        Some(channel_id) if !reassigned.is_empty() => messaging
            .sync_channel_members(org_id, channel_id, me_id, &reassigned)
            .await
            .map_err(|error| {
                tracing::warn!(
                    task_id = %task_uuid, channel_id = %channel_id, status = error.status(),
                    "task_reassign_project_channel_sync_failed"
                );
            })
            .is_err(),
        _ => false,
    };
    let mut response = Map::new();
    response.insert("taskId".into(), json!(task_id));
    response.insert(
        "reassignedUserIds".into(),
        json!(reassigned.iter().map(Uuid::to_string).collect::<Vec<_>>()),
    );
    if sync_failed {
        response.insert("projectChannelSyncFailed".into(), json!(true));
    }
    Ok(Value::Object(response))
}

pub async fn reassign_one_member(
    db: &Db,
    cryptor: &TaskCryptor,
    messaging: &MessagingClient,
    principal: &Principal,
    task_id: &str,
    assignee_id: &str,
) -> Result<Value, ApiError> {
    let org = parse_org(&principal.org_id)?;
    let me = parse_user(&principal.user_id)?;
    let (org_id, me_id) = (org.as_uuid(), me.as_uuid());
    let not_found = || ApiError::new(404, "task not found");
    let task_uuid = Uuid::parse_str(task_id).map_err(|_| not_found())?;
    let assignee_uuid = Uuid::parse_str(assignee_id).map_err(|_| not_found())?;
    let mut tx = db
        .begin(Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin member reassign", error))?;
    let task = task_context(&mut tx, org_id, task_uuid).await?;
    if task.sender_id != me_id {
        return Err(ApiError::new(403, "only the allocator can reassign a task"));
    }

    // Locked so two clicks serialise on this one row.
    let status = sqlx::query_scalar::<_, String>(
        "SELECT status::text FROM task_assignees \
         WHERE org_id = $1 AND task_id = $2 AND assignee_id = $3 FOR UPDATE",
    )
    .bind(org_id)
    .bind(task_uuid)
    .bind(assignee_uuid)
    .fetch_optional(tx.conn())
    .await
    .map_err(|error| internal_db_error("lock member assignment", error))?
    .ok_or_else(|| ApiError::new(404, "assignee not found on this task"))?;
    if !MEMBER_REOPENABLE.contains(&status.as_str()) {
        return Err(ApiError::new(409, "member has nothing to reassign"));
    }
    if task.past_deadline {
        return Err(ApiError::new(
            409,
            "cannot reassign after the task's deadline",
        ));
    }

    let reopened = sqlx::query_as::<_, (Uuid, i32)>(
        "UPDATE task_assignees \
         SET status = 'SENT', status_version = status_version + 1, \
             assigned_at = now(), acknowledged_at = NULL, completed_at = NULL, \
             sender_dismissed = false \
         WHERE org_id = $1 AND task_id = $2 AND assignee_id = $3 \
         RETURNING assignee_id, status_version",
    )
    .bind(org_id)
    .bind(task_uuid)
    .bind(assignee_uuid)
    .fetch_one(tx.conn())
    .await
    .map_err(|error| internal_db_error("reopen member assignment", error))?;

    // Everyone on the task, in the database's own order (the legacy query has no ORDER BY).
    let all_assignees = sqlx::query_scalar::<_, Uuid>(
        "SELECT assignee_id FROM task_assignees WHERE org_id = $1 AND task_id = $2",
    )
    .bind(org_id)
    .bind(task_uuid)
    .fetch_all(tx.conn())
    .await
    .map_err(|error| internal_db_error("list task assignees", error))?;
    let member_ids = dedupe_in_order(
        std::iter::once(task.sender_id.to_string())
            .chain(all_assignees.iter().map(Uuid::to_string)),
    );
    enqueue_reassigned_events(
        &mut tx,
        cryptor,
        principal,
        org_id,
        task_uuid,
        &task,
        std::slice::from_ref(&reopened),
        &member_ids,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit member reassign", error))?;

    let sync_failed = match task.project_channel_id {
        Some(channel_id) => messaging
            .sync_channel_members(org_id, channel_id, me_id, &[reopened.0])
            .await
            .map_err(|error| {
                tracing::warn!(
                    task_id = %task_uuid, assignee_id = %assignee_uuid, channel_id = %channel_id,
                    status = error.status(), "task_reassign_member_project_channel_sync_failed"
                );
            })
            .is_err(),
        None => false,
    };
    let mut response = Map::new();
    response.insert("taskId".into(), json!(task_id));
    response.insert("assigneeId".into(), json!(reopened.0.to_string()));
    if sync_failed {
        response.insert("projectChannelSyncFailed".into(), json!(true));
    }
    Ok(Value::Object(response))
}

/// One `task.assigned` per reopened row (title and description decrypted into the payload, as the
/// legacy handlers do), all in the caller's transaction.
#[allow(clippy::too_many_arguments)]
async fn enqueue_reassigned_events(
    tx: &mut Tx,
    cryptor: &TaskCryptor,
    principal: &Principal,
    org_id: Uuid,
    task_id: Uuid,
    task: &TaskContext,
    reopened: &[(Uuid, i32)],
    member_ids: &[String],
) -> Result<(), ApiError> {
    let sender_username = sqlx::query_scalar::<_, String>(
        "SELECT username FROM user_projection WHERE user_id = $1 AND org_id = $2",
    )
    .bind(task.sender_id)
    .bind(org_id)
    .fetch_optional(tx.conn())
    .await
    .map_err(|error| internal_db_error("resolve sender username", error))?
    .filter(|username| !username.is_empty())
    .unwrap_or_else(|| principal.username.clone());
    let org_text = org_id.to_string();
    let title = cryptor
        .decrypt(&mut *tx, &org_text, task.title_enc.as_deref())
        .await
        .map_err(|error| internal_db_error("decrypt task title", error))?
        .unwrap_or_default();
    let description = cryptor
        .decrypt(&mut *tx, &org_text, task.description_enc.as_deref())
        .await
        .map_err(|error| internal_db_error("decrypt task description", error))?
        .unwrap_or_default();
    for (assignee_id, status_version) in reopened {
        let occurred_at = database_timestamp(tx).await?;
        let event = task_assigned(TaskAssigned {
            event_id: Uuid::now_v7(),
            org_id,
            occurred_at,
            task_id,
            assignee_id: *assignee_id,
            sender_id: task.sender_id,
            status_version: *status_version,
            sender_username: &sender_username,
            title: &title,
            description: &description,
            members: member_ids,
            channel: None,
        });
        enqueue_task_event(tx, task_id, event).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn statuses(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn completed_always_wins_and_other_outcomes_must_be_unanimous() {
        let cases: [(&[&str], Option<&str>); 9] = [
            (&["COMPLETED"], Some("COMPLETED")),
            (&["COMPLETED", "LEFT", "MISSED"], Some("COMPLETED")),
            (&["LEFT", "LEFT"], Some("LEFT")),
            (&["IGNORED"], Some("IGNORED")),
            (&["LEFT", "IGNORED"], None),
            (&["MISSED"], None),
            (&["MISSED", "MISSED"], None),
            (&["LEFT", "MISSED"], None),
            (&[], None),
        ];
        for (input, expected) in cases {
            assert_eq!(
                whole_task_reopen_status(&statuses(input)),
                expected,
                "{input:?}"
            );
        }
    }
}
