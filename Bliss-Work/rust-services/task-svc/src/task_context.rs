//! `_task_context` from `services/task-svc/app/routes/participants.py`: the task facts several
//! workflows (reassign, participant add/remove, ...) load first.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use bliss_error::ApiError;
use sqlx::Row;
use uuid::Uuid;

use crate::app::internal_db_error;

pub(crate) struct TaskContext {
    pub sender_id: Uuid,
    pub title_enc: Option<Vec<u8>>,
    pub description_enc: Option<Vec<u8>>,
    /// `COALESCE(deadline_at <= now(), false)`.
    pub past_deadline: bool,
    #[allow(
        dead_code,
        reason = "selected with the row for parity with the Go struct; not read by any Rust path yet"
    )]
    pub project_id: Option<Uuid>,
    pub project_channel_id: Option<Uuid>,
}

/// The task in this org, or 404 `task not found` (also for another org's task: RLS and the
/// explicit `org_id` filter agree).
pub(crate) async fn task_context(
    tx: &mut Tx,
    org_id: Uuid,
    task_id: Uuid,
) -> Result<TaskContext, ApiError> {
    let row = sqlx::query(
        "SELECT t.sender_id, t.title_enc, t.description_enc, \
                COALESCE(t.deadline_at <= now(), false) AS past_deadline, \
                t.project_id, p.channel_id AS project_channel_id \
         FROM tasks t LEFT JOIN projects p ON p.id = t.project_id AND p.org_id = t.org_id \
         WHERE t.id = $1 AND t.org_id = $2",
    )
    .bind(task_id)
    .bind(org_id)
    .fetch_optional(tx.conn())
    .await
    .map_err(|error| internal_db_error("load task context", error))?
    .ok_or_else(|| ApiError::new(404, "task not found"))?;
    let read = |error: sqlx::Error| internal_db_error("read task context", error);
    Ok(TaskContext {
        sender_id: row.try_get("sender_id").map_err(read)?,
        title_enc: row.try_get("title_enc").map_err(read)?,
        description_enc: row.try_get("description_enc").map_err(read)?,
        past_deadline: row.try_get("past_deadline").map_err(read)?,
        project_id: row.try_get("project_id").map_err(read)?,
        project_channel_id: row.try_get("project_channel_id").map_err(read)?,
    })
}
