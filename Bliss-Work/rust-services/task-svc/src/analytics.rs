//! Task analytics routes, ported from `services/task-svc/app/routes/tasks_analytics.py`:
//!
//! * `GET /api/v1/tasks/{task_id}/analytics`              one task (sender or assignee only, else 404)
//! * `GET /api/v1/tasks/channels/{channel_id}/analytics`  tasks attached to a channel (messaging-svc
//!   membership check, as task creation does)
//! * `GET /api/v1/tasks/projects/{project_id}/analytics`  tasks of a project (`_AUTHORIZED_PROJECT`,
//!   paged `tasks`)
//! * `GET /api/v1/tasks/analytics/overview`               workspace rollup (range, previous-period
//!   deltas, per-project ranking, workload, day buckets)
//!
//! DATE ARITHMETIC IS DONE BY POSTGRESQL (owner decision D-C1: no date-time crate). The overview range
//! (`from`/`to` defaults, swap, 400-day cap, the equal-length previous window, the zero-filled day series
//! and every `(ts AT TIME ZONE 'UTC')::date` bucket) is computed in SQL. The only Rust-side calendar
//! decision is whether a `from`/`to` text is a valid `date.fromisoformat` value, which lives in
//! [`crate::calendar::parse_iso_date`] (an invalid or empty value is treated as ABSENT, as in legacy).
//! "Today" is the database clock's UTC date (legacy: the replica clock; same value unless the clocks
//! differ at midnight).
//!
//! Percentages are f64 computed exactly as Python does (`n / d * 100`); serde_json prints the shortest
//! round-trip text like Python's `repr`. Task titles and project names are decrypted per row.
//!
//! `allTime=true` (overview): `from` is ignored; the range starts at the earliest task the caller may see
//! ([`ALL_TIME_RANGE_SQL`]: same project/member scope as every other query, never a global MIN) and ends at
//! `to` (default today UTC); there is no 400-day cap and no swap. The previous-period baseline is the EMPTY
//! window `[start, start)`, so every KPI delta and project trend is null instead of invented.
//!
//! Project Performance lists every project that (a) has tasks created in the window, or (b) is still ACTIVE
//! (including a not-started project with no tasks), or (c) was COMPLETED inside the window, subject to the
//! same visibility rule the Projects list uses for a non-admin ([`authorized_project`]); it is never
//! truncated. A project included only by (b)/(c) reports its whole-history completed/total and a null trend.
//!
//! Known approximations: an invalid UUID in `channel_id` answers 404 (legacy forwards the raw string to
//! messaging-svc, whose answer is not in this repository); per-project ranking ties are ordered by
//! project id (legacy order is whatever the unordered `GROUP BY` returned); the project-performance tie-break
//! uses `str.casefold()`, which [`casefold`] reproduces for the common cases (full Unicode lower-casing plus
//! `ß`/`ſ`/`ς`/`ﬁ`-style folds), not every special-case mapping; response timestamps are
//! Python `isoformat()` text from PostgreSQL.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use bliss_error::{ApiError, FieldError, Loc};
use serde::Serialize;
use serde_json::json;
use sqlx::Row;
use sqlx::postgres::PgRow;
use uuid::Uuid;

use crate::app::{AppState, authenticated, internal_db_error, parse_org, parse_user};
use crate::calendar;
use crate::lifecycle::{PER_TASK_COUNTS_SQL, Tally, classify};
use crate::comments::{bearer, last_param, limit_value, parse_uuid, python_iso, timestamp_text};
use crate::projects::authorized_project;
use crate::reads::offset_value;

const DEFAULT_TASKS_LIMIT: i64 = 20;
const MAX_TASKS_LIMIT: i64 = 100;
const OVERVIEW_WORKLOAD_LIMIT: i64 = 20;

// ---------------------------------------------------------------------------------------------
// DTOs (field order = the pydantic models in schemas.py)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Default, Serialize, PartialEq)]
pub struct StatusBreakdown {
    pub sent: i64,
    pub acknowledged: i64,
    pub completed: i64,
    pub ignored: i64,
    pub left: i64,
    pub missed: i64,
}

impl StatusBreakdown {
    /// `setattr(breakdown, status.lower(), n)`.
    fn set(&mut self, status: &str, n: i64) {
        match status {
            "SENT" => self.sent = n,
            "ACKNOWLEDGED" => self.acknowledged = n,
            "COMPLETED" => self.completed = n,
            "IGNORED" => self.ignored = n,
            "LEFT" => self.left = n,
            "MISSED" => self.missed = n,
            _ => {}
        }
    }

    fn add(&mut self, status: &str) {
        let current = match status {
            "SENT" => self.sent,
            "ACKNOWLEDGED" => self.acknowledged,
            "COMPLETED" => self.completed,
            "IGNORED" => self.ignored,
            "LEFT" => self.left,
            "MISSED" => self.missed,
            _ => return,
        };
        self.set(status, current + 1);
    }
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CompletionMetrics {
    pub total_assignments: i64,
    pub completed_assignments: i64,
    pub assignment_completion_rate: f64,
    pub total_unique_tasks: i64,
    pub completed_unique_tasks: i64,
    /// Tasks every assignee ignored (nobody left): terminal, but intentionally excluded work.
    pub ignored_unique_tasks: i64,
    pub abandoned_unique_tasks: i64,
    pub remaining_unique_tasks: i64,
    /// LIFECYCLE completion: (completed + ignored) / total.
    pub unique_task_completion_rate: f64,
    /// completed / total only (ignored tasks are closed but are not productive output).
    pub work_completion_rate: f64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskAnalyticsAssignee {
    pub assignee_id: String,
    pub assignee_username: String,
    pub status: String,
    pub assigned_at: Option<String>,
    pub acknowledged_at: Option<String>,
    pub completed_at: Option<String>,
    pub ignored_at: Option<String>,
    pub left_at: Option<String>,
    pub missed_at: Option<String>,
    pub turnaround_seconds: Option<f64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskAnalytics {
    pub task_id: String,
    pub title: String,
    pub sender_id: String,
    pub assignees: Vec<TaskAnalyticsAssignee>,
    pub status_breakdown: StatusBreakdown,
    pub completion: CompletionMetrics,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AssigneeWorkload {
    pub assignee_id: String,
    pub assignee_username: String,
    pub assigned_count: i64,
    pub completed_count: i64,
    pub ignored_count: i64,
    /// completed / assigned (productive output).
    pub completion_rate: f64,
    /// (completed + ignored) / assigned (lifecycle closure).
    pub resolution_rate: f64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelAnalytics {
    pub channel_id: String,
    pub status_breakdown: StatusBreakdown,
    pub completion: CompletionMetrics,
    pub workload: Vec<AssigneeWorkload>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectTaskAssignee {
    pub assignee_id: String,
    pub assignee_username: String,
    pub status: String,
    pub assigned_at: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectTaskSummary {
    pub task_id: String,
    pub title: String,
    pub sender_id: String,
    pub sender_username: String,
    pub created_at: String,
    pub deadline_at: Option<String>,
    pub overdue: bool,
    pub task_status: &'static str,
    pub assignees: Vec<ProjectTaskAssignee>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectAnalytics {
    pub project_id: String,
    pub status_breakdown: StatusBreakdown,
    pub completion: CompletionMetrics,
    pub workload: Vec<AssigneeWorkload>,
    pub overdue_unique_tasks: i64,
    pub tasks: Vec<ProjectTaskSummary>,
    pub tasks_offset: i64,
    pub tasks_limit: i64,
    pub tasks_total: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkloadBreakdown {
    pub assignee_id: String,
    pub assignee_username: String,
    pub assigned_count: i64,
    pub completed_count: i64,
    pub ignored_count: i64,
    pub in_progress_count: i64,
    pub completion_rate: f64,
    pub resolution_rate: f64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyActivityPoint {
    pub day: String,
    pub tasks_created: i64,
    pub tasks_completed: i64,
    /// Tasks with an assignee IGNORED that day — closed, not "done".
    pub tasks_ignored: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectPerformance {
    pub project_id: String,
    pub name: String,
    pub total_unique_tasks: i64,
    pub completed_unique_tasks: i64,
    pub ignored_unique_tasks: i64,
    /// Tasks still open: neither completed nor ignored (includes abandoned-by-Leave).
    pub remaining_unique_tasks: i64,
    /// LIFECYCLE completion: (completed + ignored) / total.
    pub completion_rate: f64,
    /// completed / total only.
    pub work_completion_rate: f64,
    pub trend_pct: Option<f64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KpiTrend {
    pub value: i64,
    pub previous_value: i64,
    pub delta_pct: Option<f64>,
    pub sparkline: Vec<i64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceKpiTrends {
    pub total_tasks: KpiTrend,
    pub completed: KpiTrend,
    pub in_progress: KpiTrend,
    pub overdue: KpiTrend,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusDayPoint {
    pub day: String,
    pub sent: i64,
    pub acknowledged: i64,
    pub completed: i64,
    pub missed: i64,
    pub ignored: i64,
    pub left: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceOverview {
    pub status_breakdown: StatusBreakdown,
    pub completion: CompletionMetrics,
    pub overdue_unique_tasks: i64,
    pub in_progress_unique_tasks: i64,
    pub workload: Vec<WorkloadBreakdown>,
    pub project_performance: Vec<ProjectPerformance>,
    pub daily_activity: Vec<DailyActivityPoint>,
    pub kpis: WorkspaceKpiTrends,
    pub status_flow: Vec<StatusDayPoint>,
    pub range_from: String,
    pub range_to: String,
}

// ---------------------------------------------------------------------------------------------
// Pure maths (`_rate`, `_delta_pct`, `_task_aggregates`, ...)
// ---------------------------------------------------------------------------------------------

/// `_rate`: `numerator / denominator * 100`, 0.0 for an empty denominator.
pub fn rate(numerator: i64, denominator: i64) -> f64 {
    if denominator == 0 {
        0.0
    } else {
        numerator as f64 / denominator as f64 * 100.0
    }
}

/// `_delta_pct`: `None` (never 0 or infinity) when there is nothing to compare against.
pub fn delta_pct(current: i64, previous: i64) -> Option<f64> {
    (previous != 0).then(|| (current - previous) as f64 / previous as f64 * 100.0)
}

/// One row of the per-task rule (`lifecycle::PER_TASK_COUNTS_SQL` + `missed_count`): how many assignee rows
/// are still "remaining" (not LEFT/IGNORED), how many of those are not COMPLETED, how many LEFT, how many
/// are MISSED.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PerTask {
    pub remaining: i64,
    pub remaining_incomplete: i64,
    pub left_count: i64,
    pub missed_count: i64,
}

impl PerTask {
    pub fn state(&self) -> crate::lifecycle::TaskLifecycle {
        classify(self.remaining, self.remaining_incomplete, self.left_count)
    }
}

/// `_task_aggregates`: the lifecycle tally plus the overdue count. Overdue is always a subset of
/// in-progress (a MISSED row keeps `remaining_incomplete > 0`).
pub fn task_aggregates(rows: &[PerTask]) -> (Tally, i64) {
    let mut tally = Tally::default();
    for row in rows {
        tally.record(row.state());
    }
    let overdue = rows.iter().filter(|r| r.missed_count > 0).count() as i64;
    (tally, overdue)
}

fn completion_from_tally(
    breakdown_total: i64,
    completed_assignments: i64,
    tally: &Tally,
) -> CompletionMetrics {
    CompletionMetrics {
        total_assignments: breakdown_total,
        completed_assignments,
        assignment_completion_rate: rate(completed_assignments, breakdown_total),
        total_unique_tasks: tally.total,
        completed_unique_tasks: tally.completed,
        ignored_unique_tasks: tally.ignored,
        abandoned_unique_tasks: tally.abandoned,
        remaining_unique_tasks: tally.in_progress,
        unique_task_completion_rate: tally.lifecycle_rate(),
        work_completion_rate: tally.work_rate(),
    }
}

fn completion_metrics(
    breakdown_total: i64,
    completed_assignments: i64,
    rows: &[PerTask],
) -> CompletionMetrics {
    completion_from_tally(breakdown_total, completed_assignments, &task_aggregates(rows).0)
}

fn breakdown_from_counts(rows: &[(String, i64)]) -> (StatusBreakdown, i64, i64) {
    let mut breakdown = StatusBreakdown::default();
    let (mut total, mut completed) = (0, 0);
    for (status, n) in rows {
        total += n;
        if status == "COMPLETED" {
            completed = *n;
        }
        breakdown.set(status, *n);
    }
    (breakdown, total, completed)
}

// ---------------------------------------------------------------------------------------------
// Row helpers
// ---------------------------------------------------------------------------------------------

fn read(error: sqlx::Error) -> ApiError {
    internal_db_error("read analytics row", error)
}

fn opt_iso(row: &PgRow, column: &str) -> Result<Option<String>, ApiError> {
    let value: Option<String> = row.try_get(column).map_err(read)?;
    Ok(value.map(|text| python_iso(&text)))
}

fn per_task_rows(rows: &[PgRow]) -> Result<Vec<PerTask>, ApiError> {
    rows.iter()
        .map(|row| {
            Ok(PerTask {
                remaining: row.try_get("remaining").map_err(read)?,
                remaining_incomplete: row.try_get("remaining_incomplete").map_err(read)?,
                left_count: row.try_get("left_count").map_err(read)?,
                missed_count: row.try_get("missed_count").map_err(read)?,
            })
        })
        .collect()
}

fn count_rows(rows: &[PgRow]) -> Result<Vec<(String, i64)>, ApiError> {
    rows.iter()
        .map(|row| {
            Ok((
                row.try_get("status").map_err(read)?,
                row.try_get("n").map_err(read)?,
            ))
        })
        .collect()
}

fn workload_rows(rows: &[PgRow]) -> Result<Vec<AssigneeWorkload>, ApiError> {
    rows.iter()
        .map(|row| {
            let assigned: i64 = row.try_get("assigned").map_err(read)?;
            let completed: i64 = row.try_get("completed").map_err(read)?;
            let ignored: i64 = row.try_get("ignored").map_err(read)?;
            Ok(AssigneeWorkload {
                assignee_id: row
                    .try_get::<Uuid, _>("assignee_id")
                    .map_err(read)?
                    .to_string(),
                assignee_username: row.try_get("username").map_err(read)?,
                assigned_count: assigned,
                completed_count: completed,
                ignored_count: ignored,
                completion_rate: rate(completed, assigned),
                resolution_rate: rate(completed + ignored, assigned),
            })
        })
        .collect()
}

/// `ta.task_id` + the shared lifecycle counts (`lifecycle::PER_TASK_COUNTS_SQL`) + the overdue signal.
fn per_task_columns() -> String {
    format!(
        "ta.task_id, {PER_TASK_COUNTS_SQL}, COUNT(*) FILTER (WHERE ta.status = 'MISSED') AS missed_count"
    )
}

/// The three aggregate queries every channel/project snapshot runs over the same scope. `scope` is the
/// `FROM .. JOIN task_assignees ta .. WHERE org_id = $1 AND <key> = $2` text.
async fn scoped_aggregates(
    tx: &mut bliss_db::Tx,
    scope: &str,
    org: Uuid,
    key: Uuid,
) -> Result<(Vec<PgRow>, Vec<PgRow>, Vec<PgRow>), ApiError> {
    let status_sql =
        format!("SELECT ta.status::text AS status, COUNT(*) AS n {scope} GROUP BY ta.status");
    let per_task_sql = format!("SELECT {} {scope} GROUP BY ta.task_id", per_task_columns());
    let workload_sql = format!(
        "SELECT ta.assignee_id, COALESCE(up.username, '') AS username, COUNT(*) AS assigned, \
                COUNT(*) FILTER (WHERE ta.status = 'COMPLETED') AS completed, \
                COUNT(*) FILTER (WHERE ta.status = 'IGNORED') AS ignored \
         {scope_join} GROUP BY ta.assignee_id, up.username ORDER BY assigned DESC, ta.assignee_id",
        scope_join = scope.replacen(
            "WHERE",
            "LEFT JOIN user_projection up ON up.user_id = ta.assignee_id AND up.org_id = ta.org_id WHERE",
            1
        )
    );
    let mut out = Vec::with_capacity(3);
    for sql in [status_sql, per_task_sql, workload_sql] {
        out.push(
            sqlx::query(&sql)
                .bind(org)
                .bind(key)
                .fetch_all(tx.conn())
                .await
                .map_err(|error| internal_db_error("analytics aggregate", error))?,
        );
    }
    let workload = out.pop().unwrap_or_default();
    let per_task = out.pop().unwrap_or_default();
    let status = out.pop().unwrap_or_default();
    Ok((status, per_task, workload))
}

// ---------------------------------------------------------------------------------------------
// GET /tasks/{task_id}/analytics
// ---------------------------------------------------------------------------------------------

pub async fn task_analytics(
    State(state): State<AppState>,
    Path(task_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<TaskAnalytics>, ApiError> {
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "GET", None)
            .await,
    )?;
    let org = parse_org(&principal.org_id)?;
    let me = parse_user(&principal.user_id)?;
    let task = parse_uuid(&task_id)?;
    let org_id = org.as_uuid();
    let mut tx = state
        .db
        .begin(bliss_db::Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin task analytics", error))?;
    let task_row =
        sqlx::query("SELECT title_enc, sender_id FROM tasks WHERE id = $1 AND org_id = $2")
            .bind(task)
            .bind(org_id)
            .fetch_optional(tx.conn())
            .await
            .map_err(|error| internal_db_error("load analytics task", error))?
            .ok_or_else(|| ApiError::new(404, "task not found"))?;
    let sender_id: Uuid = task_row.try_get("sender_id").map_err(read)?;
    let title_enc: Option<Vec<u8>> = task_row.try_get("title_enc").map_err(read)?;
    let sql = format!(
        "SELECT ta.assignee_id, ta.status::text AS status, {assigned} AS assigned_at, \
                {acknowledged} AS acknowledged_at, {completed} AS completed_at, {ignored} AS ignored_at, \
                {left} AS left_at, {missed} AS missed_at, \
                CASE WHEN ta.status = 'COMPLETED' AND ta.assigned_at IS NOT NULL AND ta.completed_at IS NOT NULL \
                     THEN (EXTRACT(EPOCH FROM (ta.completed_at - ta.assigned_at))::numeric)::float8 END \
                     AS turnaround_seconds, \
                COALESCE(up.username, '') AS assignee_username \
         FROM task_assignees ta \
         LEFT JOIN user_projection up ON up.user_id = ta.assignee_id AND up.org_id = ta.org_id \
         WHERE ta.org_id = $1 AND ta.task_id = $2 \
         ORDER BY ta.assigned_at, ta.assignee_id",
        assigned = timestamp_text("ta.assigned_at"),
        acknowledged = timestamp_text("ta.acknowledged_at"),
        completed = timestamp_text("ta.completed_at"),
        ignored = timestamp_text("ta.ignored_at"),
        left = timestamp_text("ta.left_at"),
        missed = timestamp_text("ta.missed_at"),
    );
    let rows = sqlx::query(&sql)
        .bind(org_id)
        .bind(task)
        .fetch_all(tx.conn())
        .await
        .map_err(|error| internal_db_error("load analytics assignees", error))?;
    if rows.is_empty() {
        return Err(ApiError::new(404, "task not found"));
    }
    let mut is_party = sender_id == me.as_uuid();
    let mut breakdown = StatusBreakdown::default();
    let mut assignees = Vec::with_capacity(rows.len());
    let (mut completed_rows, mut remaining_rows, mut remaining_incomplete, mut left_rows) =
        (0_i64, 0_i64, 0_i64, 0_i64);
    for row in &rows {
        let assignee: Uuid = row.try_get("assignee_id").map_err(read)?;
        is_party |= assignee == me.as_uuid();
        let status: String = row.try_get("status").map_err(read)?;
        breakdown.add(&status);
        if status == "COMPLETED" {
            completed_rows += 1;
        }
        if status == "LEFT" {
            left_rows += 1;
        }
        if !matches!(status.as_str(), "LEFT" | "IGNORED") {
            remaining_rows += 1;
            if status != "COMPLETED" {
                remaining_incomplete += 1;
            }
        }
        assignees.push(TaskAnalyticsAssignee {
            assignee_id: assignee.to_string(),
            assignee_username: row.try_get("assignee_username").map_err(read)?,
            status,
            assigned_at: opt_iso(row, "assigned_at")?,
            acknowledged_at: opt_iso(row, "acknowledged_at")?,
            completed_at: opt_iso(row, "completed_at")?,
            ignored_at: opt_iso(row, "ignored_at")?,
            left_at: opt_iso(row, "left_at")?,
            missed_at: opt_iso(row, "missed_at")?,
            turnaround_seconds: row.try_get("turnaround_seconds").map_err(read)?,
        });
    }
    if !is_party {
        // Do not disclose existence to someone who is neither party.
        return Err(ApiError::new(404, "task not found"));
    }
    let title = state
        .cryptor
        .decrypt(&mut tx, &org_id.to_string(), title_enc.as_deref())
        .await
        .map_err(|error| internal_db_error("decrypt analytics title", error))?
        .unwrap_or_default();
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit task analytics", error))?;
    let total = rows.len() as i64;
    let mut tally = Tally::default();
    tally.record(classify(remaining_rows, remaining_incomplete, left_rows));
    let completion = completion_from_tally(total, completed_rows, &tally);
    Ok(Json(TaskAnalytics {
        task_id,
        title,
        sender_id: sender_id.to_string(),
        assignees,
        status_breakdown: breakdown,
        completion,
    }))
}

// ---------------------------------------------------------------------------------------------
// GET /tasks/channels/{channel_id}/analytics
// ---------------------------------------------------------------------------------------------

pub async fn channel_analytics(
    State(state): State<AppState>,
    Path(channel_id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<ChannelAnalytics>, ApiError> {
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "GET", None)
            .await,
    )?;
    let org = parse_org(&principal.org_id)?;
    let me = parse_user(&principal.user_id)?;
    let channel =
        Uuid::parse_str(&channel_id).map_err(|_| ApiError::new(404, "channel not found"))?;
    // Authorization side effect only: a non-member / foreign channel is the same 404 as task creation.
    state
        .messaging
        .resolve_channel_members(channel, org.as_uuid(), me.as_uuid())
        .await?;

    let mut tx = state
        .db
        .begin(bliss_db::Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin channel analytics", error))?;
    let scope = "FROM task_channels tc \
                 JOIN task_assignees ta ON ta.task_id = tc.task_id AND ta.org_id = tc.org_id \
                 WHERE tc.org_id = $1 AND tc.channel_id = $2";
    let (status_rows, task_rows, workload) =
        scoped_aggregates(&mut tx, scope, org.as_uuid(), channel).await?;
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit channel analytics", error))?;
    let (breakdown, total, completed) = breakdown_from_counts(&count_rows(&status_rows)?);
    Ok(Json(ChannelAnalytics {
        channel_id,
        status_breakdown: breakdown,
        completion: completion_metrics(total, completed, &per_task_rows(&task_rows)?),
        workload: workload_rows(&workload)?,
    }))
}

// ---------------------------------------------------------------------------------------------
// GET /tasks/projects/{project_id}/analytics
// ---------------------------------------------------------------------------------------------

pub async fn project_analytics(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
    Query(params): Query<Vec<(String, String)>>,
    headers: HeaderMap,
) -> Result<Json<ProjectAnalytics>, ApiError> {
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "GET", None)
            .await,
    )?;
    let (limit, offset) = match (
        limit_value(&params, DEFAULT_TASKS_LIMIT, MAX_TASKS_LIMIT),
        offset_value(&params),
    ) {
        (Ok(limit), Ok(offset)) => (limit, offset),
        (limit, offset) => {
            let errors: Vec<FieldError> =
                [limit.err(), offset.err()].into_iter().flatten().collect();
            return Err(ApiError::validation(&errors));
        }
    };
    let org = parse_org(&principal.org_id)?;
    let me = parse_user(&principal.user_id)?;
    let project =
        Uuid::parse_str(&project_id).map_err(|_| ApiError::new(404, "project not found"))?;
    let org_id = org.as_uuid();
    let mut tx = state
        .db
        .begin(bliss_db::Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin project analytics", error))?;
    let visible = sqlx::query(&format!(
        "SELECT p.id FROM projects p WHERE p.id = $1 AND p.org_id = $2 AND p.channel_id IS NOT NULL AND {}",
        authorized_project("$3")
    ))
    .bind(project)
    .bind(org_id)
    .bind(me.as_uuid())
    .fetch_optional(tx.conn())
    .await
    .map_err(|error| internal_db_error("check project visibility", error))?;
    if visible.is_none() {
        return Err(ApiError::new(404, "project not found"));
    }
    let scope = "FROM tasks t JOIN task_assignees ta ON ta.task_id = t.id AND ta.org_id = t.org_id \
                 WHERE t.org_id = $1 AND t.project_id = $2";
    let (status_rows, task_rows, workload) =
        scoped_aggregates(&mut tx, scope, org_id, project).await?;
    let sql = format!(
        "SELECT t.id, t.title_enc, t.sender_id, COALESCE(up.username, '') AS sender_username, \
                {created} AS created_at, {deadline} AS deadline_at \
         FROM tasks t LEFT JOIN user_projection up ON up.user_id = t.sender_id AND up.org_id = t.org_id \
         WHERE t.org_id = $1 AND t.project_id = $2 \
         ORDER BY t.created_at DESC, t.id DESC LIMIT $3 OFFSET $4",
        created = timestamp_text("t.created_at"),
        deadline = timestamp_text("t.deadline_at"),
    );
    let page = sqlx::query(&sql)
        .bind(org_id)
        .bind(project)
        .bind(limit)
        .bind(offset)
        .fetch_all(tx.conn())
        .await
        .map_err(|error| internal_db_error("list project analytics tasks", error))?;
    let page_ids: Vec<Uuid> = page
        .iter()
        .map(|row| row.try_get("id"))
        .collect::<Result<_, _>>()
        .map_err(read)?;
    let assignee_rows = if page_ids.is_empty() {
        Vec::new()
    } else {
        let sql = format!(
            "SELECT ta.task_id, ta.assignee_id, ta.status::text AS status, {assigned} AS assigned_at, \
                    COALESCE(up.username, '') AS username \
             FROM task_assignees ta \
             LEFT JOIN user_projection up ON up.user_id = ta.assignee_id AND up.org_id = ta.org_id \
             WHERE ta.org_id = $1 AND ta.task_id = ANY($2) ORDER BY ta.assigned_at, ta.assignee_id",
            assigned = timestamp_text("ta.assigned_at"),
        );
        sqlx::query(&sql)
            .bind(org_id)
            .bind(&page_ids[..])
            .fetch_all(tx.conn())
            .await
            .map_err(|error| internal_db_error("list project analytics assignees", error))?
    };
    let mut titles = Vec::with_capacity(page.len());
    for row in &page {
        let enc: Option<Vec<u8>> = row.try_get("title_enc").map_err(read)?;
        titles.push(
            state
                .cryptor
                .decrypt(&mut tx, &org_id.to_string(), enc.as_deref())
                .await
                .map_err(|error| internal_db_error("decrypt project analytics title", error))?
                .unwrap_or_default(),
        );
    }
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit project analytics", error))?;

    let (breakdown, total_assignments, completed_assignments) =
        breakdown_from_counts(&count_rows(&status_rows)?);
    let per_task_ids: Vec<Uuid> = task_rows
        .iter()
        .map(|row| row.try_get("task_id"))
        .collect::<Result<_, _>>()
        .map_err(read)?;
    let per_task = per_task_rows(&task_rows)?;
    let by_id: HashMap<Uuid, PerTask> = per_task_ids
        .iter()
        .copied()
        .zip(per_task.iter().copied())
        .collect();
    let (_, overdue_unique) = task_aggregates(&per_task);

    let mut assignees_by_task: HashMap<Uuid, Vec<ProjectTaskAssignee>> = HashMap::new();
    for row in &assignee_rows {
        let task: Uuid = row.try_get("task_id").map_err(read)?;
        assignees_by_task
            .entry(task)
            .or_default()
            .push(ProjectTaskAssignee {
                assignee_id: row
                    .try_get::<Uuid, _>("assignee_id")
                    .map_err(read)?
                    .to_string(),
                assignee_username: row.try_get("username").map_err(read)?,
                status: row.try_get("status").map_err(read)?,
                assigned_at: opt_iso(row, "assigned_at")?,
            });
    }
    let mut tasks = Vec::with_capacity(page.len());
    for (row, title) in page.iter().zip(titles) {
        let id: Uuid = row.try_get("id").map_err(read)?;
        let stats = by_id.get(&id);
        let task_status = stats.map_or("ABANDONED", |s| s.state().as_str());
        tasks.push(ProjectTaskSummary {
            task_id: id.to_string(),
            title,
            sender_id: row
                .try_get::<Uuid, _>("sender_id")
                .map_err(read)?
                .to_string(),
            sender_username: row.try_get("sender_username").map_err(read)?,
            created_at: opt_iso(row, "created_at")?.unwrap_or_default(),
            deadline_at: opt_iso(row, "deadline_at")?,
            overdue: stats.is_some_and(|s| s.missed_count > 0),
            task_status,
            assignees: assignees_by_task.remove(&id).unwrap_or_default(),
        });
    }
    Ok(Json(ProjectAnalytics {
        project_id: project.to_string(),
        status_breakdown: breakdown,
        completion: completion_metrics(total_assignments, completed_assignments, &per_task),
        workload: workload_rows(&workload)?,
        overdue_unique_tasks: overdue_unique,
        tasks,
        tasks_offset: offset,
        tasks_limit: limit,
        tasks_total: per_task.len() as i64,
    }))
}

// ---------------------------------------------------------------------------------------------
// GET /tasks/analytics/overview
// ---------------------------------------------------------------------------------------------

/// `_parse_overview_day`: a falsy or non-`fromisoformat` value is absent. Returns `YYYY-MM-DD` text for
/// PostgreSQL.
pub fn overview_day(value: Option<&str>) -> Option<String> {
    let value = value.filter(|text| !text.is_empty())?;
    calendar::parse_iso_date(value).map(|(y, m, d)| calendar::format_date(y, m, d))
}

/// `_overview_range` and the window bounds, ALL in SQL: `to` defaults to today (UTC), `from` to 29 days
/// before `to`, a reversed pair is swapped, a span over 400 days keeps the last 400. Returns
/// `(start_day, end_day, start_ts, end_ts, prev_start_ts)` as text PostgreSQL parses back exactly
/// (`end_ts` is the midnight AFTER `end_day`; the previous window is the equal-length one before
/// `start_ts`).
pub const RANGE_SQL: &str = "\
WITH b AS (SELECT COALESCE(CAST($2 AS date), (now() AT TIME ZONE 'UTC')::date) AS e0), \
     c AS (SELECT e0, COALESCE(CAST($1 AS date), e0 - 29) AS s0 FROM b), \
     d AS (SELECT LEAST(s0, e0) AS s1, GREATEST(s0, e0) AS e1 FROM c), \
     r AS (SELECT CASE WHEN e1 - s1 > 400 THEN e1 - 400 ELSE s1 END AS s, e1 AS e FROM d) \
SELECT to_char(s, 'YYYY-MM-DD') AS start_day, \
       to_char(e, 'YYYY-MM-DD') AS end_day, \
       to_char(s, 'YYYY-MM-DD') || ' 00:00:00+00' AS start_ts, \
       to_char(e + 1, 'YYYY-MM-DD') || ' 00:00:00+00' AS end_ts, \
       to_char(s - (e + 1 - s), 'YYYY-MM-DD') || ' 00:00:00+00' AS prev_start_ts \
FROM r";

/// The `allTime=true` range, same output columns as [`RANGE_SQL`]. `$1` org, `$2` `to` (nullable date text,
/// default today UTC), `$3` me, `$4` project (nullable), `$5` is_admin. The start is the earliest
/// `tasks.created_at` UNDER THE CALLER'S SCOPE (the same project/member predicates as every query below, so an
/// older task the caller cannot see never shifts the range), clamped to `to`; with no visible task it is `to`
/// itself. `prev_start_ts` equals `start_ts`: the previous window is empty.
pub const ALL_TIME_RANGE_SQL: &str = "\
WITH f AS (SELECT MIN(t.created_at) AS first_at FROM tasks t WHERE t.org_id = $1 \
             AND ($4::uuid IS NULL OR t.project_id = $4::uuid) \
             AND ($5::boolean OR (t.sender_id = $3 OR EXISTS (SELECT 1 FROM task_assignees ta_mine \
                  WHERE ta_mine.org_id = t.org_id AND ta_mine.task_id = t.id AND ta_mine.assignee_id = $3)))), \
     b AS (SELECT COALESCE(CAST($2 AS date), (now() AT TIME ZONE 'UTC')::date) AS e FROM f), \
     r AS (SELECT CASE WHEN f.first_at IS NULL THEN b.e \
                       ELSE LEAST((f.first_at AT TIME ZONE 'UTC')::date, b.e) END AS s, b.e AS e \
           FROM f, b) \
SELECT to_char(s, 'YYYY-MM-DD') AS start_day, \
       to_char(e, 'YYYY-MM-DD') AS end_day, \
       to_char(s, 'YYYY-MM-DD') || ' 00:00:00+00' AS start_ts, \
       to_char(e + 1, 'YYYY-MM-DD') || ' 00:00:00+00' AS end_ts, \
       to_char(s, 'YYYY-MM-DD') || ' 00:00:00+00' AS prev_start_ts \
FROM r";

/// Projects that belong in Project Performance besides those with tasks in the window: still ACTIVE, or
/// COMPLETED inside the window. Layout `$1 org, $2 start, $3 end, $4 me, $5 project (nullable), $6 is_admin`
/// (the admin keeps the org-wide view; a non-admin is held to `_AUTHORIZED_PROJECT`).
pub fn open_projects_sql() -> String {
    format!(
        "SELECT p.id FROM projects p WHERE p.org_id = $1 \
         AND (p.status = 'ACTIVE' OR \
              (p.status = 'COMPLETED' AND p.completed_at >= CAST($2 AS timestamptz) \
                                      AND p.completed_at < CAST($3 AS timestamptz))) \
         AND ($5::uuid IS NULL OR p.id = $5::uuid) AND ($6::boolean OR {})",
        authorized_project("$4")
    )
}

/// Whole-history per-task completion for projects with no task in the window (no date bound; same member
/// scoping). `$1 org, $2 project ids, $3 me, $4 is_admin`.
pub fn lifetime_project_sql() -> String {
    format!(
        "SELECT t.project_id, t.id AS task_id, {PER_TASK_COUNTS_SQL} \
         FROM tasks t JOIN task_assignees ta ON ta.task_id = t.id AND ta.org_id = t.org_id \
         WHERE t.org_id = $1 AND t.project_id = ANY($2) {} \
         GROUP BY t.project_id, t.id",
        member_where("$3", "$4")
    )
}

/// `member_where` / `project_where` / `workload_where` over the fixed parameter layout
/// `$1 org, $2 start, $3 end, $4 me, $5 project (nullable), $6 is_admin`.
const PROJECT_WHERE: &str = "AND ($5::uuid IS NULL OR t.project_id = $5::uuid)";
const MEMBER_WHERE: &str = "AND ($6::boolean OR (t.sender_id = $4 OR EXISTS (SELECT 1 FROM task_assignees ta_mine \
    WHERE ta_mine.org_id = t.org_id AND ta_mine.task_id = t.id AND ta_mine.assignee_id = $4)))";

/// [`MEMBER_WHERE`] with other placeholders (`member_where("$4", "$6") == MEMBER_WHERE`).
fn member_where(me: &str, is_admin: &str) -> String {
    format!(
        "AND ({is_admin}::boolean OR (t.sender_id = {me} OR EXISTS (SELECT 1 FROM task_assignees ta_mine \
    WHERE ta_mine.org_id = t.org_id AND ta_mine.task_id = t.id AND ta_mine.assignee_id = {me})))"
    )
}
const WORKLOAD_WHERE: &str = "AND ($6::boolean OR ta.assignee_id = $4)";

struct Window<'a> {
    start: &'a str,
    end: &'a str,
}

fn per_task_sql() -> String {
    format!(
        "SELECT {columns} FROM tasks t JOIN task_assignees ta ON ta.task_id = t.id AND ta.org_id = t.org_id \
         WHERE t.org_id = $1 AND t.created_at >= CAST($2 AS timestamptz) AND t.created_at < CAST($3 AS timestamptz) \
         {PROJECT_WHERE} {MEMBER_WHERE} GROUP BY ta.task_id",
        columns = per_task_columns()
    )
}

fn per_project_sql() -> String {
    format!(
        "SELECT t.project_id, t.id AS task_id, {PER_TASK_COUNTS_SQL} \
         FROM tasks t JOIN task_assignees ta ON ta.task_id = t.id AND ta.org_id = t.org_id \
         WHERE t.org_id = $1 AND t.created_at >= CAST($2 AS timestamptz) AND t.created_at < CAST($3 AS timestamptz) \
           AND t.project_id IS NOT NULL {PROJECT_WHERE} {MEMBER_WHERE} \
         GROUP BY t.project_id, t.id ORDER BY t.project_id, t.id"
    )
}

/// The zero-filled day series. `$7`/`$8` are the first and last day.
fn daily_sql() -> String {
    // One CTE per event kind: (timestamp column, count expression, join needed).
    let event = |name: &str, column: &str, distinct: bool| {
        let count = if distinct {
            "COUNT(DISTINCT ta.task_id)"
        } else {
            "COUNT(*)"
        };
        format!(
            "{name} AS (SELECT ({column} AT TIME ZONE 'UTC')::date AS day, {count} AS n \
               FROM task_assignees ta JOIN tasks t ON t.id = ta.task_id AND t.org_id = ta.org_id \
               WHERE t.org_id = $1 AND {column} >= CAST($2 AS timestamptz) AND {column} < CAST($3 AS timestamptz) \
               {PROJECT_WHERE} {MEMBER_WHERE} GROUP BY 1)"
        )
    };
    format!(
        "WITH days AS (SELECT generate_series(CAST($7 AS date), CAST($8 AS date), interval '1 day')::date AS day), \
         created AS (SELECT (t.created_at AT TIME ZONE 'UTC')::date AS day, COUNT(*) AS n FROM tasks t \
               WHERE t.org_id = $1 AND t.created_at >= CAST($2 AS timestamptz) AND t.created_at < CAST($3 AS timestamptz) \
               {PROJECT_WHERE} {MEMBER_WHERE} GROUP BY 1), \
         {completed}, {ignored_task}, {sent}, {acknowledged}, {completed_e}, {missed}, {ignored}, {left} \
         SELECT to_char(days.day, 'YYYY-MM-DD') AS day, \
                COALESCE(created.n, 0) AS created_n, COALESCE(completed.n, 0) AS completed_n, \
                COALESCE(ignored_task.n, 0) AS ignored_task_n, \
                COALESCE(sent_e.n, 0) AS sent_n, COALESCE(acknowledged_e.n, 0) AS acknowledged_n, \
                COALESCE(completed_e.n, 0) AS completed_e_n, COALESCE(missed_e.n, 0) AS missed_n, \
                COALESCE(ignored_e.n, 0) AS ignored_n, COALESCE(left_e.n, 0) AS left_n \
         FROM days \
         LEFT JOIN created ON created.day = days.day LEFT JOIN completed ON completed.day = days.day LEFT JOIN ignored_task ON ignored_task.day = days.day \
         LEFT JOIN sent_e ON sent_e.day = days.day LEFT JOIN acknowledged_e ON acknowledged_e.day = days.day \
         LEFT JOIN completed_e ON completed_e.day = days.day LEFT JOIN missed_e ON missed_e.day = days.day \
         LEFT JOIN ignored_e ON ignored_e.day = days.day LEFT JOIN left_e ON left_e.day = days.day \
         ORDER BY days.day",
        completed = event("completed", "ta.completed_at", true),
        ignored_task = event("ignored_task", "ta.ignored_at", true),
        sent = event("sent_e", "ta.assigned_at", false),
        acknowledged = event("acknowledged_e", "ta.acknowledged_at", false),
        completed_e = event("completed_e", "ta.completed_at", false),
        missed = event("missed_e", "ta.missed_at", false),
        ignored = event("ignored_e", "ta.ignored_at", false),
        left = event("left_e", "ta.left_at", false),
    )
}

#[derive(Default)]
struct ProjectTotals {
    total: i64,
    completed: i64,
    ignored: i64,
}

impl ProjectTotals {
    /// (completed + ignored) / total — the lifecycle completion percentage.
    fn lifecycle_rate(&self) -> f64 {
        rate(self.completed + self.ignored, self.total)
    }
}

fn project_totals(rows: &[PgRow]) -> Result<(Vec<Uuid>, HashMap<Uuid, ProjectTotals>), ApiError> {
    let mut order = Vec::new();
    let mut totals: HashMap<Uuid, ProjectTotals> = HashMap::new();
    for row in rows {
        let project: Uuid = row.try_get("project_id").map_err(read)?;
        let remaining: i64 = row.try_get("remaining").map_err(read)?;
        let incomplete: i64 = row.try_get("remaining_incomplete").map_err(read)?;
        let left: i64 = row.try_get("left_count").map_err(read)?;
        if !totals.contains_key(&project) {
            order.push(project);
        }
        let bucket = totals.entry(project).or_default();
        bucket.total += 1;
        match classify(remaining, incomplete, left) {
            crate::lifecycle::TaskLifecycle::Completed => bucket.completed += 1,
            crate::lifecycle::TaskLifecycle::Ignored => bucket.ignored += 1,
            _ => {}
        }
    }
    Ok((order, totals))
}

/// `str.casefold()` for the sort key: full lower-casing plus the folds that differ from it for common text.
pub fn casefold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\u{00df}' | '\u{1e9e}' => out.push_str("ss"),
            '\u{017f}' => out.push('s'),
            '\u{03c2}' => out.push('\u{03c3}'),
            '\u{fb00}' => out.push_str("ff"),
            '\u{fb01}' => out.push_str("fi"),
            '\u{fb02}' => out.push_str("fl"),
            _ => out.extend(c.to_lowercase()),
        }
    }
    out
}

/// Every project, most unique tasks first; ties (which include every zero-task project) break by
/// case-folded name, then by id text, so the order never shuffles between requests. Never truncated.
fn rank_projects(
    ids: &[Uuid],
    totals: &HashMap<Uuid, ProjectTotals>,
    names: &HashMap<Uuid, String>,
) -> Vec<Uuid> {
    let mut ranked = ids.to_vec();
    ranked.sort_by_cached_key(|id| {
        (
            std::cmp::Reverse(totals.get(id).map_or(0, |t| t.total)),
            casefold(names.get(id).map_or("", String::as_str)),
            id.to_string(),
        )
    });
    ranked
}

/// The per-project trend: the rate change against the previous window, null for a project reported over its
/// whole history (no like-for-like window) or with no previous tasks.
fn project_trend(
    id: &Uuid,
    totals: &ProjectTotals,
    lifetime_only: &HashSet<Uuid>,
    prev_totals: &HashMap<Uuid, ProjectTotals>,
) -> Option<f64> {
    if lifetime_only.contains(id) {
        return None;
    }
    prev_totals
        .get(id)
        .filter(|p| p.total > 0)
        .map(|p| totals.lifecycle_rate() - p.lifecycle_rate())
}

/// pydantic lax `bool` for the `allTime` query parameter.
fn all_time_value(params: &[(String, String)]) -> Result<bool, FieldError> {
    let Some(raw) = last_param(params, "allTime") else {
        return Ok(false);
    };
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "t" | "yes" | "y" | "on" => Ok(true),
        "0" | "false" | "f" | "no" | "n" | "off" => Ok(false),
        _ => Err(FieldError::new(
            "bool_parsing",
            vec![Loc::from("query"), Loc::from("allTime")],
            "Input should be a valid boolean, unable to interpret input",
            json!(raw),
        )),
    }
}

pub async fn workspace_overview(
    State(state): State<AppState>,
    Query(params): Query<Vec<(String, String)>>,
    headers: HeaderMap,
) -> Result<Json<WorkspaceOverview>, ApiError> {
    let principal = authenticated(
        state
            .auth
            .verify_bearer(bearer(&headers), "GET", None)
            .await,
    )?;
    let org = parse_org(&principal.org_id)?;
    let me = parse_user(&principal.user_id)?;
    let org_id = org.as_uuid();
    let is_admin = principal.roles.iter().any(|role| role == "org_admin");
    let all_time = all_time_value(&params).map_err(|error| ApiError::validation(&[error]))?;
    let from_day = overview_day(last_param(&params, "from"));
    let to_day = overview_day(last_param(&params, "to"));
    // `if projectId:` (empty is absent); a non-UUID reaches PostgreSQL in legacy and fails there (500).
    let project_filter = match last_param(&params, "projectId").filter(|text| !text.is_empty()) {
        Some(text) => Some(parse_uuid(text)?),
        None => None,
    };

    let mut tx = state
        .db
        .begin(bliss_db::Tenant::new(org))
        .await
        .map_err(|error| internal_db_error("begin overview", error))?;
    let range = if all_time {
        // `from` is ignored; the start is the earliest task this caller may see.
        sqlx::query(ALL_TIME_RANGE_SQL)
            .bind(org_id)
            .bind(to_day)
            .bind(me.as_uuid())
            .bind(project_filter)
            .bind(is_admin)
            .fetch_one(tx.conn())
            .await
    } else {
        sqlx::query(RANGE_SQL)
            .bind(from_day)
            .bind(to_day)
            .fetch_one(tx.conn())
            .await
    }
    .map_err(|error| internal_db_error("resolve overview range", error))?;
    let start_day: String = range.try_get("start_day").map_err(read)?;
    let end_day: String = range.try_get("end_day").map_err(read)?;
    let start_ts: String = range.try_get("start_ts").map_err(read)?;
    let end_ts: String = range.try_get("end_ts").map_err(read)?;
    let prev_start_ts: String = range.try_get("prev_start_ts").map_err(read)?;
    let current = Window {
        start: &start_ts,
        end: &end_ts,
    };
    let previous = Window {
        start: &prev_start_ts,
        end: &start_ts,
    };

    // Every aggregate query takes the same fixed parameter layout (see PROJECT_WHERE).
    macro_rules! scoped {
        ($sql:expr, $window:expr) => {
            sqlx::query($sql)
                .bind(org_id)
                .bind($window.start)
                .bind($window.end)
                .bind(me.as_uuid())
                .bind(project_filter)
                .bind(is_admin)
                .fetch_all(tx.conn())
                .await
                .map_err(|error| internal_db_error("overview aggregate", error))?
        };
    }
    let status_sql = format!(
        "SELECT ta.status::text AS status, COUNT(*) AS n FROM tasks t \
         JOIN task_assignees ta ON ta.task_id = t.id AND ta.org_id = t.org_id \
         WHERE t.org_id = $1 AND t.created_at >= CAST($2 AS timestamptz) AND t.created_at < CAST($3 AS timestamptz) \
         {PROJECT_WHERE} {MEMBER_WHERE} GROUP BY ta.status"
    );
    let status_rows = scoped!(&status_sql, current);
    let per_task_sql = per_task_sql();
    let per_task = per_task_rows(&scoped!(&per_task_sql, current))?;
    let prev_per_task = per_task_rows(&scoped!(&per_task_sql, previous))?;
    let per_project_sql = per_project_sql();
    let per_project = scoped!(&per_project_sql, current);
    let prev_per_project = scoped!(&per_project_sql, previous);
    let workload_sql = format!(
        "SELECT ta.assignee_id, COALESCE(up.username, '') AS username, COUNT(*) AS assigned, \
                COUNT(*) FILTER (WHERE ta.status = 'COMPLETED') AS completed, \
                COUNT(*) FILTER (WHERE ta.status = 'IGNORED') AS ignored, \
                COUNT(*) FILTER (WHERE ta.status IN ('SENT','ACKNOWLEDGED')) AS in_progress \
         FROM tasks t JOIN task_assignees ta ON ta.task_id = t.id AND ta.org_id = t.org_id \
         LEFT JOIN user_projection up ON up.user_id = ta.assignee_id AND up.org_id = ta.org_id \
         WHERE t.org_id = $1 AND t.created_at >= CAST($2 AS timestamptz) AND t.created_at < CAST($3 AS timestamptz) \
         {PROJECT_WHERE} {MEMBER_WHERE} {WORKLOAD_WHERE} \
         GROUP BY ta.assignee_id, up.username ORDER BY assigned DESC, ta.assignee_id LIMIT {OVERVIEW_WORKLOAD_LIMIT}"
    );
    let workload = scoped!(&workload_sql, current);
    let daily = sqlx::query(&daily_sql())
        .bind(org_id)
        .bind(current.start)
        .bind(current.end)
        .bind(me.as_uuid())
        .bind(project_filter)
        .bind(is_admin)
        .bind(&start_day)
        .bind(&end_day)
        .fetch_all(tx.conn())
        .await
        .map_err(|error| internal_db_error("overview day series", error))?;

    let (order, mut totals) = project_totals(&per_project)?;
    let (_, prev_totals) = project_totals(&prev_per_project)?;

    // Every project that belongs in the list: tasks created in the window, UNION still-ACTIVE projects,
    // UNION projects completed inside the window. A project matching several reasons appears once.
    let open_rows = sqlx::query(&open_projects_sql())
        .bind(org_id)
        .bind(current.start)
        .bind(current.end)
        .bind(me.as_uuid())
        .bind(project_filter)
        .bind(is_admin)
        .fetch_all(tx.conn())
        .await
        .map_err(|error| internal_db_error("overview open projects", error))?;
    let mut ids = order;
    let mut lifetime_ids: Vec<Uuid> = Vec::new();
    for row in &open_rows {
        let id: Uuid = row.try_get("id").map_err(read)?;
        if !totals.contains_key(&id) && !lifetime_ids.contains(&id) {
            lifetime_ids.push(id);
        }
    }
    // No task of its own in the window: report the project's whole history (same per-task completion rule,
    // same member scoping, no date bound) rather than a misleading 0/0.
    if !lifetime_ids.is_empty() {
        let lifetime_rows = sqlx::query(&lifetime_project_sql())
            .bind(org_id)
            .bind(&lifetime_ids[..])
            .bind(me.as_uuid())
            .bind(is_admin)
            .fetch_all(tx.conn())
            .await
            .map_err(|error| internal_db_error("overview lifetime projects", error))?;
        for id in &lifetime_ids {
            totals.insert(*id, ProjectTotals::default());
            ids.push(*id);
        }
        let (_, lifetime_totals) = project_totals(&lifetime_rows)?;
        for (id, t) in lifetime_totals {
            totals.insert(id, t);
        }
    }
    let lifetime_only: HashSet<Uuid> = lifetime_ids.into_iter().collect();
    let mut names: HashMap<Uuid, String> = HashMap::new();
    if !ids.is_empty() {
        let rows =
            sqlx::query("SELECT id, name_enc FROM projects WHERE org_id = $1 AND id = ANY($2)")
                .bind(org_id)
                .bind(&ids[..])
                .fetch_all(tx.conn())
                .await
                .map_err(|error| internal_db_error("load project names", error))?;
        for row in rows {
            let id: Uuid = row.try_get("id").map_err(read)?;
            let enc: Option<Vec<u8>> = row.try_get("name_enc").map_err(read)?;
            let name = state
                .cryptor
                .decrypt(&mut tx, &org_id.to_string(), enc.as_deref())
                .await
                .map_err(|error| internal_db_error("decrypt project name", error))?
                .unwrap_or_default();
            names.insert(id, name);
        }
    }
    tx.commit()
        .await
        .map_err(|error| internal_db_error("commit overview", error))?;

    let ranked = rank_projects(&ids, &totals, &names);
    let (breakdown, total_assignments, completed_assignments) =
        breakdown_from_counts(&count_rows(&status_rows)?);
    let (tally, overdue_unique) = task_aggregates(&per_task);
    let (prev_tally, prev_overdue) = task_aggregates(&prev_per_task);
    let (total_unique, completed_unique) = (tally.total, tally.completed);
    let (prev_total, prev_completed) = (prev_tally.total, prev_tally.completed);
    // Still active and not overdue (overdue is a subset of in-progress).
    let in_progress_unique = tally.in_progress - overdue_unique;
    let prev_in_progress = prev_tally.in_progress - prev_overdue;
    let completion = completion_from_tally(total_assignments, completed_assignments, &tally);

    let project_performance = ranked
        .iter()
        .map(|id| {
            let t = totals.get(id);
            let (total, completed, ignored) =
                t.map_or((0, 0, 0), |t| (t.total, t.completed, t.ignored));
            let trend = t.and_then(|t| project_trend(id, t, &lifetime_only, &prev_totals));
            ProjectPerformance {
                project_id: id.to_string(),
                name: names.get(id).cloned().unwrap_or_default(),
                total_unique_tasks: total,
                completed_unique_tasks: completed,
                ignored_unique_tasks: ignored,
                remaining_unique_tasks: total - completed - ignored,
                completion_rate: rate(completed + ignored, total),
                work_completion_rate: rate(completed, total),
                trend_pct: trend,
            }
        })
        .collect();

    let workload_out = workload
        .iter()
        .map(|row| {
            let assigned: i64 = row.try_get("assigned").map_err(read)?;
            let completed: i64 = row.try_get("completed").map_err(read)?;
            let ignored: i64 = row.try_get("ignored").map_err(read)?;
            Ok(WorkloadBreakdown {
                assignee_id: row
                    .try_get::<Uuid, _>("assignee_id")
                    .map_err(read)?
                    .to_string(),
                assignee_username: row.try_get("username").map_err(read)?,
                assigned_count: assigned,
                completed_count: completed,
                ignored_count: ignored,
                in_progress_count: row.try_get("in_progress").map_err(read)?,
                completion_rate: rate(completed, assigned),
                resolution_rate: rate(completed + ignored, assigned),
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;

    let column = |name: &str| -> Result<Vec<i64>, ApiError> {
        daily
            .iter()
            .map(|row| row.try_get(name).map_err(read))
            .collect()
    };
    let (created, completed_day, sent, acked, completed_e, missed, ignored, left) = (
        column("created_n")?,
        column("completed_n")?,
        column("sent_n")?,
        column("acknowledged_n")?,
        column("completed_e_n")?,
        column("missed_n")?,
        column("ignored_n")?,
        column("left_n")?,
    );
    let ignored_tasks = column("ignored_task_n")?;
    let days: Vec<String> = daily
        .iter()
        .map(|row| row.try_get("day").map_err(read))
        .collect::<Result<_, _>>()?;
    let daily_activity = days
        .iter()
        .enumerate()
        .map(|(i, day)| DailyActivityPoint {
            day: day.clone(),
            tasks_created: created[i],
            tasks_completed: completed_day[i],
            tasks_ignored: ignored_tasks[i],
        })
        .collect();
    let status_flow = days
        .iter()
        .enumerate()
        .map(|(i, day)| StatusDayPoint {
            day: day.clone(),
            sent: sent[i],
            acknowledged: acked[i],
            completed: completed_e[i],
            missed: missed[i],
            ignored: ignored[i],
            left: left[i],
        })
        .collect();
    let kpi = |value: i64, previous: i64, sparkline: Vec<i64>| KpiTrend {
        value,
        previous_value: previous,
        delta_pct: delta_pct(value, previous),
        sparkline,
    };
    Ok(Json(WorkspaceOverview {
        status_breakdown: breakdown,
        completion,
        overdue_unique_tasks: overdue_unique,
        in_progress_unique_tasks: in_progress_unique,
        workload: workload_out,
        project_performance,
        daily_activity,
        kpis: WorkspaceKpiTrends {
            total_tasks: kpi(total_unique, prev_total, created),
            completed: kpi(completed_unique, prev_completed, completed_day),
            in_progress: kpi(in_progress_unique, prev_in_progress, acked),
            overdue: kpi(overdue_unique, prev_overdue, missed),
        },
        status_flow,
        range_from: start_day,
        range_to: end_day,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(remaining: i64, incomplete: i64, missed: i64) -> PerTask {
        row_with_left(remaining, incomplete, 0, missed)
    }

    fn row_with_left(remaining: i64, incomplete: i64, left: i64, missed: i64) -> PerTask {
        PerTask {
            remaining,
            remaining_incomplete: incomplete,
            left_count: left,
            missed_count: missed,
        }
    }

    #[test]
    fn rates_and_deltas_follow_python() {
        assert_eq!(rate(1, 3), 1.0 / 3.0 * 100.0);
        assert_eq!(rate(0, 0), 0.0);
        assert_eq!(rate(3, 3), 100.0);
        assert_eq!(delta_pct(3, 0), None);
        assert_eq!(delta_pct(6, 3), Some(100.0));
        assert_eq!(delta_pct(1, 4), Some(-75.0));
    }

    #[test]
    fn task_aggregates_split_completed_ignored_abandoned_overdue_and_in_progress() {
        // completed, ignored (every row was an Ignore), abandoned (somebody Left), overdue (MISSED keeps
        // remaining_incomplete > 0), in progress.
        let rows = [
            row(2, 0, 0),
            row(0, 0, 0),
            row_with_left(0, 0, 1, 0),
            row(2, 2, 1),
            row(3, 1, 0),
        ];
        let (tally, overdue) = task_aggregates(&rows);
        assert_eq!(
            (tally.total, tally.completed, tally.ignored, tally.abandoned, tally.in_progress, overdue),
            (5, 1, 1, 1, 2, 1)
        );
        assert_eq!(task_aggregates(&[]).0, Tally::default());
        let metrics = completion_metrics(10, 4, &rows);
        assert_eq!(metrics.remaining_unique_tasks, 2);
        assert_eq!(metrics.ignored_unique_tasks, 1);
        // lifecycle: (1 completed + 1 ignored) / 5; work: 1 / 5.
        assert_eq!(metrics.unique_task_completion_rate, 40.0);
        assert_eq!(metrics.work_completion_rate, 20.0);
        assert_eq!(metrics.assignment_completion_rate, 40.0);
    }

    #[test]
    fn status_breakdown_counts_and_serializes_in_dto_order() {
        let (breakdown, total, completed) = breakdown_from_counts(&[
            ("COMPLETED".into(), 3),
            ("SENT".into(), 2),
            ("MISSED".into(), 1),
        ]);
        assert_eq!((total, completed), (6, 3));
        assert_eq!(
            serde_json::to_string(&breakdown).unwrap(),
            r#"{"sent":2,"acknowledged":0,"completed":3,"ignored":0,"left":0,"missed":1}"#
        );
        let mut b = StatusBreakdown::default();
        b.add("LEFT");
        b.add("LEFT");
        assert_eq!(b.left, 2);
    }

    #[test]
    fn overview_days_follow_fromisoformat_and_invalid_means_absent() {
        assert_eq!(overview_day(Some("2026-11-05")), Some("2026-11-05".into()));
        assert_eq!(overview_day(Some("20261105")), Some("2026-11-05".into()));
        assert_eq!(overview_day(Some("2026-02-30")), None);
        assert_eq!(overview_day(Some("")), None);
        assert_eq!(overview_day(None), None);
        assert_eq!(overview_day(Some("yesterday")), None);
    }

    fn totals(entries: &[(Uuid, i64, i64)]) -> HashMap<Uuid, ProjectTotals> {
        entries
            .iter()
            .map(|&(id, total, completed)| {
                (
                    id,
                    ProjectTotals {
                        total,
                        completed,
                        ignored: 0,
                    },
                )
            })
            .collect()
    }

    #[test]
    fn ranking_is_by_unique_task_count_then_name_then_id() {
        let (a, b, c) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
        let t = totals(&[(a, 2, 0), (b, 5, 1), (c, 2, 2)]);
        let names: HashMap<Uuid, String> = [(a, "zeta"), (b, "x"), (c, "Alpha")]
            .into_iter()
            .map(|(id, n)| (id, n.to_owned()))
            .collect();
        // b first (most tasks); a/c tie on 2 and break by case-folded name: "alpha" < "zeta".
        assert_eq!(rank_projects(&[a, b, c], &t, &names), vec![b, c, a]);
        // Same names: the id text decides, whatever the input order.
        let same: HashMap<Uuid, String> = [(a, "p"), (c, "P")]
            .into_iter()
            .map(|(id, n)| (id, n.to_owned()))
            .collect();
        let t2 = totals(&[(a, 1, 0), (c, 1, 0)]);
        assert_eq!(rank_projects(&[c, a], &t2, &same), vec![a, c]);
    }

    /// Legacy `test_every_project_is_returned_not_just_ten`: 25 projects, nothing truncated.
    #[test]
    fn ranking_is_never_truncated() {
        let ids: Vec<Uuid> = (1..=25u128).map(Uuid::from_u128).collect();
        let t: HashMap<Uuid, ProjectTotals> = ids
            .iter()
            .map(|id| {
                (
                    *id,
                    ProjectTotals {
                        total: 1,
                        completed: 0,
                        ignored: 0,
                    },
                )
            })
            .collect();
        let ranked = rank_projects(&ids, &t, &HashMap::new());
        assert_eq!(ranked.len(), 25);
        assert_eq!(ranked.iter().collect::<HashSet<_>>().len(), 25);
    }

    /// Legacy `test_not_started_project_with_no_tasks_is_listed`: zero-task projects rank last, by name.
    #[test]
    fn zero_task_projects_sort_after_projects_with_tasks_and_by_name() {
        let (busy, b, a) = (Uuid::from_u128(9), Uuid::from_u128(1), Uuid::from_u128(2));
        let t = totals(&[(busy, 1, 0), (b, 0, 0), (a, 0, 0)]);
        let names: HashMap<Uuid, String> = [(busy, "z"), (b, "B project"), (a, "a project")]
            .into_iter()
            .map(|(id, n)| (id, n.to_owned()))
            .collect();
        assert_eq!(rank_projects(&[b, a, busy], &t, &names), vec![busy, a, b]);
    }

    #[test]
    fn casefold_matches_python_for_common_text() {
        assert_eq!(casefold("Stra\u{df}e"), "strasse");
        assert_eq!(casefold("ALPHA"), "alpha");
        assert_eq!(casefold("\u{3a3}\u{3af}\u{3c2}"), "\u{3c3}\u{3af}\u{3c3}");
        assert_eq!(casefold(""), "");
    }

    #[test]
    fn project_trend_counts_ignored_tasks_as_closed_in_both_windows() {
        let id = Uuid::from_u128(1);
        // Now: 1 completed + 1 ignored of 4 = 50%. Before: 0 of 4 = 0%.
        let current = ProjectTotals {
            total: 4,
            completed: 1,
            ignored: 1,
        };
        let prev = totals(&[(id, 4, 0)]);
        assert_eq!(current.lifecycle_rate(), 50.0);
        assert_eq!(
            project_trend(&id, &current, &HashSet::new(), &prev),
            Some(50.0)
        );
    }

    #[test]
    fn trend_is_null_for_lifetime_only_projects_and_projects_with_no_previous_tasks() {
        let (id, other) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let current = ProjectTotals {
            total: 4,
            completed: 3,
            ignored: 0,
        };
        let prev = totals(&[(id, 4, 1)]);
        let none = HashSet::new();
        // (3/4 - 1/4) * 100 = 50 points.
        assert_eq!(project_trend(&id, &current, &none, &prev), Some(50.0));
        // Included only by the ACTIVE / completed-in-window rule: never a trend.
        let lifetime: HashSet<Uuid> = [id].into_iter().collect();
        assert_eq!(project_trend(&id, &current, &lifetime, &prev), None);
        // No tasks in the previous window (or an empty one: allTime): null, not 0.
        assert_eq!(project_trend(&other, &current, &none, &prev), None);
        assert_eq!(project_trend(&id, &current, &none, &HashMap::new()), None);
        let zero = totals(&[(id, 0, 0)]);
        assert_eq!(project_trend(&id, &current, &none, &zero), None);
    }

    #[test]
    fn all_time_parses_like_pydantic_bool_and_defaults_to_false() {
        let q = |v: &[(&str, &str)]| -> Vec<(String, String)> {
            v.iter()
                .map(|(k, x)| ((*k).to_owned(), (*x).to_owned()))
                .collect()
        };
        assert!(!all_time_value(&q(&[])).unwrap());
        assert!(all_time_value(&q(&[("allTime", "")])).is_err());
        for yes in ["true", "TRUE", "True", "1", "yes", "on", "t", "y"] {
            assert!(all_time_value(&q(&[("allTime", yes)])).unwrap(), "{yes}");
        }
        for no in ["false", "0", "no", "off", "f", "n"] {
            assert!(!all_time_value(&q(&[("allTime", no)])).unwrap(), "{no}");
        }
        let error = all_time_value(&q(&[("allTime", "maybe")])).unwrap_err();
        assert_eq!(error.kind, "bool_parsing");
        // The last occurrence wins, like the other query readers here.
        assert!(all_time_value(&q(&[("allTime", "false"), ("allTime", "true")])).unwrap());
    }

    /// The legacy `prev_start = start if allTime else start - (end - start)` and the range rules live in
    /// SQL (D-C1), so their contract is asserted on the statements.
    #[test]
    fn all_time_range_has_an_empty_baseline_and_no_cap_or_swap() {
        let sql = ALL_TIME_RANGE_SQL;
        // The previous window starts where the current one starts: [start, start) is empty.
        assert!(sql.contains("to_char(s, 'YYYY-MM-DD') || ' 00:00:00+00' AS prev_start_ts"));
        assert!(!sql.contains("e + 1 - s"), "no previous-length arithmetic");
        // The start is clamped to `to` (min(first, end)) and falls back to `to` when nothing is visible.
        assert!(sql.contains("LEAST((f.first_at AT TIME ZONE 'UTC')::date, b.e)"));
        assert!(sql.contains("WHEN f.first_at IS NULL THEN b.e"));
        // `to` defaults to today (UTC); `from` is not a parameter at all.
        assert!(sql.contains("COALESCE(CAST($2 AS date), (now() AT TIME ZONE 'UTC')::date)"));
        // No 400-day cap, no from/to swap.
        assert!(!sql.contains("400") && !sql.contains("GREATEST"));
        // Scoped: project and member predicates, never a global MIN. Every placeholder 1..=5 is used.
        assert!(sql.contains("$4::uuid IS NULL OR t.project_id = $4::uuid"));
        assert!(sql.contains("$5::boolean OR (t.sender_id = $3"));
        for n in 1..=5 {
            assert!(sql.contains(&format!("${n}")), "${n} unused");
        }
        assert!(!sql.contains("$6"));
        // The windowed range keeps its previous-length baseline, its cap and its swap.
        assert!(RANGE_SQL.contains("s - (e + 1 - s)"));
        assert!(RANGE_SQL.contains("e1 - s1 > 400") && RANGE_SQL.contains("GREATEST(s0, e0)"));
    }

    #[test]
    fn member_where_with_the_overview_layout_is_the_constant() {
        assert_eq!(member_where("$4", "$6"), MEMBER_WHERE);
    }

    #[test]
    fn open_projects_query_selects_active_or_completed_in_window_under_the_visibility_rule() {
        let sql = open_projects_sql();
        assert!(sql.contains("p.status = 'ACTIVE'"));
        assert!(sql.contains(
            "p.status = 'COMPLETED' AND p.completed_at >= CAST($2 AS timestamptz) \
                                      AND p.completed_at < CAST($3 AS timestamptz)"
        ));
        assert!(sql.contains("$5::uuid IS NULL OR p.id = $5::uuid"));
        // Admin keeps the org-wide view; everyone else goes through `_AUTHORIZED_PROJECT` bound to $4.
        assert!(sql.contains(&format!("$6::boolean OR {}", authorized_project("$4"))));
        assert!(!sql.contains("LIMIT"));
        assert!(!sql.contains("$7"));
    }

    #[test]
    fn lifetime_query_has_no_date_bound_and_the_same_member_scope() {
        let sql = lifetime_project_sql();
        assert!(sql.contains("t.project_id = ANY($2)"));
        assert!(!sql.contains("created_at"), "whole history: no window");
        assert!(sql.contains(&member_where("$3", "$4")));
        assert!(sql.contains("GROUP BY t.project_id, t.id"));
        assert!(!sql.contains("$5"));
    }

    #[test]
    fn sql_uses_one_parameter_layout() {
        for sql in [per_task_sql(), per_project_sql(), daily_sql()] {
            for needle in ["$1", "$2", "$3", "$4", "$5", "$6"] {
                assert!(sql.contains(needle), "{needle} missing");
            }
            assert!(!sql.contains("$9"));
        }
        assert!(daily_sql().contains("$7") && daily_sql().contains("$8"));
    }
}
