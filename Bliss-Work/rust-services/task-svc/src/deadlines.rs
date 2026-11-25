//! Task deadlines, the sweeper half of `services/task-svc/app/deadlines.py`.
//!
//! An assignment still SENT or ACKNOWLEDGED whose task deadline has passed moves to MISSED and a
//! `task.missed` event is queued. COMPLETED, IGNORED, LEFT (and already MISSED) rows are terminal
//! for that person and are never touched; the guard is in the UPDATE itself so it holds under any
//! race. A recurring occurrence is its own `tasks` row, so a miss never touches the schedule.
//!
//! The sweeper claims tasks with `FOR UPDATE SKIP LOCKED`, so any number of replicas split the work
//! without double-processing, and a crash mid-batch rolls back whole (status change and outbox rows
//! commit together). The clock is the database's `now()`. A claimed task is marked swept even if
//! nobody was left to miss, which retires it from the sweeper's index. Organizations the authz guard
//! reports as suspended are skipped until they renew.
//!
//! NOT PORTED HERE: `resolve_deadline` / `DeadlineRule` arithmetic (IANA time zones and DST), which
//! needs a time-zone library the workspace does not have; see decision packet D-T1.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::sync::Arc;
use std::time::Duration;

use bliss_db::system::SystemPurpose;
use bliss_db::{Db, Tx};
use bliss_error::ApiError;
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::app::{AuthFlow, database_timestamp, enqueue_task_event, internal_db_error};

pub const POLL_INTERVAL: Duration = Duration::from_secs(2);
/// Tasks claimed per transaction: bounds one transaction's write volume (a task can carry hundreds
/// of assignees), not the number of rows touched.
pub const SWEEP_BATCH: i64 = 50;
/// Batches per poll, so a backlog (the service was down over a deadline) drains promptly without
/// monopolising the loop.
pub const MAX_BATCHES_PER_POLL: usize = 20;

/// Move every still-open assignment of `task_ids` to MISSED and queue the `task.missed` events.
/// Does NOT commit: the status change and its outbox rows must land in the caller's transaction.
/// The caller decides WHICH tasks are past their deadline; the status guard makes a repeat harmless.
pub async fn miss_assignments(tx: &mut Tx, task_ids: &[Uuid]) -> Result<usize, ApiError> {
    if task_ids.is_empty() {
        return Ok(0);
    }
    let missed = sqlx::query_as::<_, (Uuid, Uuid, Uuid, i32, Uuid)>(
        "UPDATE task_assignees ta \
         SET status = 'MISSED', status_version = ta.status_version + 1, missed_at = now() \
         FROM tasks t \
         WHERE t.id = ta.task_id AND ta.task_id = ANY($1) \
               AND ta.status IN ('SENT', 'ACKNOWLEDGED') \
         RETURNING ta.task_id, ta.org_id, ta.assignee_id, ta.status_version, t.sender_id",
    )
    .bind(task_ids)
    .fetch_all(tx.conn())
    .await
    .map_err(|error| internal_db_error("mark assignments missed", error))?;
    if missed.is_empty() {
        return Ok(0);
    }

    let mut assignee_ids: Vec<Uuid> = missed.iter().map(|row| row.2).collect();
    assignee_ids.sort();
    assignee_ids.dedup();
    let usernames: std::collections::HashMap<(Uuid, Uuid), String> =
        sqlx::query_as::<_, (Uuid, Uuid, String)>(
            "SELECT org_id, user_id, username FROM user_projection WHERE user_id = ANY($1)",
        )
        .bind(&assignee_ids[..])
        .fetch_all(tx.conn())
        .await
        .map_err(|error| internal_db_error("resolve missed assignee usernames", error))?
        .into_iter()
        .map(|(org, user, name)| ((org, user), name))
        .collect();

    for (task_id, org_id, assignee_id, status_version, sender_id) in &missed {
        let occurred_at = database_timestamp(tx).await?;
        let event = missed_event(MissedEvent {
            event_id: Uuid::now_v7(),
            org_id: *org_id,
            occurred_at,
            task_id: *task_id,
            assignee_id: *assignee_id,
            sender_id: *sender_id,
            status_version: *status_version,
            assignee_username: usernames
                .get(&(*org_id, *assignee_id))
                .map_or("", String::as_str),
        });
        enqueue_task_event(tx, *task_id, event).await?;
    }
    Ok(missed.len())
}

/// Claim up to `limit` tasks whose deadline has passed and miss their open assignments. Returns how
/// many TASKS it claimed (0 = nothing was due).
pub async fn sweep_due_deadlines(
    db: &Db,
    suspended: &[Uuid],
    limit: i64,
) -> Result<usize, ApiError> {
    // Cross-org background worker, like the schedule worker and outbox poller.
    let mut tx = db
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .map_err(|error| internal_db_error("begin deadline sweep", error))?;
    let due = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM tasks \
         WHERE deadline_at IS NOT NULL AND deadline_swept_at IS NULL AND deadline_at <= now() \
           AND org_id <> ALL(CAST($1 AS uuid[])) \
         ORDER BY deadline_at, id LIMIT $2 FOR UPDATE SKIP LOCKED",
    )
    .bind(suspended)
    .bind(limit)
    .fetch_all(tx.conn())
    .await
    .map_err(|error| internal_db_error("claim due deadlines", error))?;
    if due.is_empty() {
        tx.rollback()
            .await
            .map_err(|error| internal_db_error("end empty deadline sweep", error))?;
        return Ok(0);
    }
    let missed = miss_assignments(&mut tx, &due).await?;
    sqlx::query("UPDATE tasks SET deadline_swept_at = now() WHERE id = ANY($1)")
        .bind(&due[..])
        .execute(tx.conn())
        .await
        .map_err(|error| internal_db_error("mark deadlines swept", error))?;
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit deadline sweep", error))?;
    if missed > 0 {
        tracing::info!(
            tasks = due.len(),
            assignments = missed,
            "task_deadlines_missed"
        );
    }
    Ok(due.len())
}

/// Organizations flagged suspended in Redis (fails open to none). The legacy service hands the
/// strings straight to `CAST(... AS uuid[])`; an unparsable entry would fail the whole sweep there,
/// here it is skipped with a warning (documented deviation).
pub(crate) fn parse_suspended(raw: Vec<String>) -> Vec<Uuid> {
    raw.into_iter()
        .filter_map(|value| match Uuid::parse_str(&value) {
            Ok(id) => Some(id),
            Err(_) => {
                tracing::warn!("ignoring a suspended-org flag that is not a UUID");
                None
            }
        })
        .collect()
}

/// Sweep batches until idle (or `MAX_BATCHES_PER_POLL`). A failed batch persisted nothing (one
/// transaction), so it is logged and the next poll retries.
pub async fn sweep_until_idle(db: &Db, auth: &AuthFlow) -> usize {
    let mut total = 0;
    for _ in 0..MAX_BATCHES_PER_POLL {
        let suspended = parse_suspended(auth.guard.suspended_orgs().await);
        match sweep_due_deadlines(db, &suspended, SWEEP_BATCH).await {
            Ok(0) => break,
            Ok(claimed) => total += claimed,
            Err(error) => {
                tracing::error!(status = error.status(), "task_deadline_sweep_failed");
                break;
            }
        }
    }
    total
}

/// The deadline worker: sweep, then wait `POLL_INTERVAL` or until shutdown.
pub fn spawn_worker(
    db: Db,
    auth: Arc<AuthFlow>,
    mut shutdown: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        while !*shutdown.borrow() {
            sweep_until_idle(&db, &auth).await;
            tokio::select! {
                () = tokio::time::sleep(POLL_INTERVAL) => {}
                changed = shutdown.changed() => {
                    if changed.is_err() {
                        break;
                    }
                }
            }
        }
    })
}

struct MissedEvent<'a> {
    event_id: Uuid,
    org_id: Uuid,
    occurred_at: String,
    task_id: Uuid,
    assignee_id: Uuid,
    sender_id: Uuid,
    status_version: i32,
    assignee_username: &'a str,
}

/// `events.task_missed`: emitted by task-svc itself, never a client action; routed to
/// `[senderId, assigneeId]` like the other outcomes.
fn missed_event(event: MissedEvent<'_>) -> Value {
    json!({
        "eventId": event.event_id.to_string(),
        "orgId": event.org_id.to_string(),
        "occurredAt": event.occurred_at,
        "type": "task.missed",
        "taskId": event.task_id.to_string(),
        "assigneeId": event.assignee_id.to_string(),
        "senderId": event.sender_id.to_string(),
        "statusVersion": event.status_version,
        "assigneeUsername": event.assignee_username,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missed_event_matches_the_legacy_envelope() {
        let id = |n: u128| Uuid::from_u128(n);
        let event = missed_event(MissedEvent {
            event_id: Uuid::nil(),
            org_id: id(1),
            occurred_at: "2026-01-02T03:04:05.006Z".to_owned(),
            task_id: id(2),
            assignee_id: id(3),
            sender_id: id(4),
            status_version: 5,
            assignee_username: "",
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
                "assigneeId",
                "senderId",
                "statusVersion",
                "assigneeUsername"
            ]
        );
        assert_eq!(event["type"], "task.missed");
        assert_eq!(
            event["assigneeUsername"], "",
            "an unknown user is the empty string"
        );
    }

    #[test]
    fn suspended_flags_that_are_not_uuids_are_skipped() {
        let good = Uuid::from_u128(9);
        let parsed = parse_suspended(vec![good.to_string(), "garbage".to_owned()]);
        assert_eq!(parsed, vec![good]);
    }
}
