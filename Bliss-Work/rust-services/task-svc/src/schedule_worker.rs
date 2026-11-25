//! The schedule worker, ported from `services/task-svc/app/schedule_worker.py`.
//!
//! Every second it claims due `task_schedules` rows (`status = 'ACTIVE' AND next_run_at <= now()`, oldest
//! first, `FOR UPDATE OF s SKIP LOCKED`, one per transaction, up to 50 per poll, organizations the authz
//! guard reports suspended excluded IN the query) in a cross-organization system transaction and
//! materializes each into one `tasks` occurrence with its `task_channels`, `task_assignees` and one
//! `task.assigned` outbox event per assignee, then advances or completes the schedule, all in one
//! transaction. A schedule that cannot run now (channel members unreachable, nobody left to assign,
//! project channel missing, a failure while materializing) is rolled back and PARKED for 60 s in memory so
//! it cannot starve the ones behind it; it stays ACTIVE.
//!
//! Recurrence maths is UTC calendar arithmetic in [`crate::calendar`] (owner decision D-C1 governs that
//! module); the occurrence's deadline comes from [`crate::deadline_rules::resolve_deadline`]. Only the DAYS
//! and FIXED_TIME deadline rules call the [`TimeZoneResolver`] (owner decision D-T1, open): with the
//! shipped `UnconfiguredResolver` such an occurrence fails, is rolled back and parked, and is retried
//! every 60 s until a resolver exists; nothing is created with a wrong deadline. Schedules without a
//! zone-dependent rule are fully served.
//!
//! Differences from legacy (intended): "now" for the recurrence skip is the database clock (legacy: the
//! replica clock; the due test itself already used the database clock); timestamps are carried as
//! microseconds read with `extract(epoch ..)` and written back with `timestamptz 'epoch' + n * interval
//! '1 microsecond'`, which is exact for PostgreSQL's microsecond resolution.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bliss_db::system::SystemPurpose;
use bliss_db::{Db, Tx};
use bliss_error::ApiError;
use sqlx::Row;
use sqlx::postgres::PgRow;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use uuid::Uuid;

use crate::app::{AuthFlow, TaskCryptor, database_timestamp, internal_db_error};
use crate::calendar::{
    Frequency, MICROS_PER_SECOND, MonthlyRule, Recurrence, first_occurrence, latest_due_occurrence,
    next_occurrence,
};
use crate::deadline_rules::{DeadlineRule, TimeZoneResolver, resolve_deadline};
use crate::deadlines::parse_suspended;
use crate::events::{TaskAssigned, task_assigned};
use crate::messaging::MessagingClient;

pub const POLL_INTERVAL: Duration = Duration::from_secs(1);
pub const BATCH_SIZE: usize = 50;
pub const PARK_DURATION: Duration = Duration::from_secs(60);
/// `RECURRENCE_GRACE`: an occurrence due longer ago than this is skipped, not created late.
pub const RECURRENCE_GRACE_MICROS: i64 = 3600 * MICROS_PER_SECOND;

/// Timestamp column as microseconds since the epoch.
fn micros(column: &str) -> String {
    format!("round(extract(epoch from {column})::numeric * 1000000)::bigint")
}

/// SQL for a microsecond count bound at `$n` (NULL stays NULL).
fn from_micros(n: usize) -> String {
    format!("(timestamptz 'epoch' + (${n}::bigint * interval '1 microsecond'))")
}

pub struct WorkerDeps {
    pub db: Db,
    pub auth: Arc<AuthFlow>,
    pub cryptor: Arc<TaskCryptor>,
    pub messaging: Arc<MessagingClient>,
    pub zones: Arc<dyn TimeZoneResolver>,
}

/// In-memory parking (a restart or another replica retries sooner, which is harmless).
#[derive(Default)]
pub struct Parked(Mutex<HashMap<Uuid, Instant>>);

impl Parked {
    pub fn park(&self, id: Uuid) {
        if let Ok(mut map) = self.0.lock() {
            map.insert(id, Instant::now() + PARK_DURATION);
        }
    }

    pub fn ids(&self) -> Vec<Uuid> {
        let now = Instant::now();
        match self.0.lock() {
            Ok(mut map) => {
                map.retain(|_, until| *until > now);
                map.keys().copied().collect()
            }
            Err(_) => Vec::new(),
        }
    }
}

/// What one claim did.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing due, or the run only moved a recurring schedule to its real first occurrence (legacy
    /// returns `None` for both, which ends the poll's batch loop).
    Idle,
    /// An occurrence was created.
    Materialized(Uuid),
    /// The schedule cannot run now and was parked; carry on with the ones behind it.
    Parked,
}

struct Schedule {
    id: Uuid,
    org_id: Uuid,
    sender_id: Uuid,
    title_enc: Option<Vec<u8>>,
    description_enc: Option<Vec<u8>>,
    channel_id: Option<Uuid>,
    channel_ids: Vec<Uuid>,
    assignee_ids: Vec<Uuid>,
    project_id: Option<Uuid>,
    project_channel_id: Option<Uuid>,
    kind: String,
    start_at: i64,
    frequency: Option<String>,
    interval: i64,
    weekdays: Vec<i64>,
    monthly_rule: Option<String>,
    monthly_day: Option<i64>,
    monthly_ordinal: Option<i64>,
    monthly_weekday: Option<i64>,
    end_condition: String,
    end_at: Option<i64>,
    occurrence_limit: Option<i64>,
    occurrence_count: i64,
    next_run_at: i64,
    deadline_at: Option<i64>,
    deadline: Result<Option<DeadlineRule>, String>,
}

impl Schedule {
    fn recurrence(&self) -> Result<Recurrence, String> {
        Ok(Recurrence {
            start_at: self.start_at,
            frequency: self
                .frequency
                .as_deref()
                .and_then(Frequency::parse)
                .ok_or("schedule without frequency")?,
            interval: self.interval.max(1),
            weekdays: self.weekdays.clone(),
            monthly_rule: self.monthly_rule.as_deref().and_then(MonthlyRule::parse),
            monthly_day: self.monthly_day,
            monthly_ordinal: self.monthly_ordinal,
            monthly_weekday: self.monthly_weekday,
        })
    }

    /// The legacy `declared` list: `channel_ids`, else the single pre-012 `channel_id`.
    fn declared_channels(&self) -> Vec<Uuid> {
        if self.channel_ids.is_empty() {
            self.channel_id.into_iter().collect()
        } else {
            self.channel_ids.clone()
        }
    }
}

fn load(row: &PgRow) -> Result<Schedule, ApiError> {
    let read = |error: sqlx::Error| internal_db_error("read schedule", error);
    let opt_i32 = |name: &str| -> Result<Option<i64>, ApiError> {
        Ok(row
            .try_get::<Option<i32>, _>(name)
            .map_err(read)?
            .map(i64::from))
    };
    let deadline = DeadlineRule::from_columns(
        row.try_get::<Option<String>, _>("deadline_kind")
            .map_err(read)?
            .as_deref(),
        row.try_get::<Option<String>, _>("deadline_tz")
            .map_err(read)?
            .as_deref(),
        row.try_get("deadline_amount").map_err(read)?,
        row.try_get::<Option<String>, _>("deadline_unit")
            .map_err(read)?
            .as_deref(),
        row.try_get::<Option<String>, _>("deadline_time")
            .map_err(read)?
            .as_deref(),
    );
    Ok(Schedule {
        id: row.try_get("id").map_err(read)?,
        org_id: row.try_get("org_id").map_err(read)?,
        sender_id: row.try_get("sender_id").map_err(read)?,
        title_enc: row.try_get("title_enc").map_err(read)?,
        description_enc: row.try_get("description_enc").map_err(read)?,
        channel_id: row.try_get("channel_id").map_err(read)?,
        channel_ids: row
            .try_get::<Option<Vec<Uuid>>, _>("channel_ids")
            .map_err(read)?
            .unwrap_or_default(),
        assignee_ids: row
            .try_get::<Option<Vec<Uuid>>, _>("assignee_ids")
            .map_err(read)?
            .unwrap_or_default(),
        project_id: row.try_get("project_id").map_err(read)?,
        project_channel_id: row.try_get("project_channel_id").map_err(read)?,
        kind: row.try_get("kind").map_err(read)?,
        start_at: row.try_get("start_at").map_err(read)?,
        frequency: row.try_get("frequency").map_err(read)?,
        interval: opt_i32("frequency_interval")?.unwrap_or(1),
        weekdays: row
            .try_get::<Option<Vec<i32>>, _>("weekdays")
            .map_err(read)?
            .unwrap_or_default()
            .into_iter()
            .map(i64::from)
            .collect(),
        monthly_rule: row.try_get("monthly_rule").map_err(read)?,
        monthly_day: opt_i32("monthly_day")?,
        monthly_ordinal: opt_i32("monthly_ordinal")?,
        monthly_weekday: opt_i32("monthly_weekday")?,
        end_condition: row.try_get("end_condition").map_err(read)?,
        end_at: row.try_get("end_at").map_err(read)?,
        occurrence_limit: opt_i32("occurrence_limit")?,
        occurrence_count: opt_i32("occurrence_count")?.unwrap_or(0),
        next_run_at: row.try_get("next_run_at").map_err(read)?,
        deadline_at: row.try_get("deadline_at").map_err(read)?,
        deadline,
    })
}

/// `should_end` of a recurring schedule after an occurrence (`occurrence_number` is the one just made).
pub fn series_ends(
    next_run: Option<i64>,
    end_condition: &str,
    occurrence_number: i64,
    occurrence_limit: Option<i64>,
    end_at: Option<i64>,
) -> bool {
    match next_run {
        None => true,
        Some(next) => {
            (end_condition == "AFTER_OCCURRENCES"
                && occurrence_limit.is_some_and(|limit| occurrence_number >= limit))
                || (end_condition == "ON_DATE" && end_at.is_some_and(|end| next > end))
        }
    }
}

/// `_resolve_targets`: `(assignees, live channels, channel origin)`. A channel messaging-svc answers 404
/// for is skipped (kept on the schedule); any other failure is raised so the schedule is parked whole.
async fn resolve_targets(
    messaging: &MessagingClient,
    schedule: &Schedule,
) -> Result<(Vec<Uuid>, Vec<Uuid>, HashMap<Uuid, (Uuid, String)>), ApiError> {
    let named: std::collections::HashSet<Uuid> = schedule.assignee_ids.iter().copied().collect();
    let mut recipients: Vec<Uuid> = schedule.assignee_ids.clone();
    let mut live = Vec::new();
    let mut origin: HashMap<Uuid, (Uuid, String)> = HashMap::new();
    for channel in schedule.declared_channels() {
        let (members, name) = match messaging
            .resolve_channel_members(channel, schedule.org_id, schedule.sender_id)
            .await
        {
            Ok(found) => found,
            Err(error) if error.status() == 404 => {
                tracing::warn!(schedule_id = %schedule.id, channel_id = %channel, "task_schedule_channel_unresolvable");
                continue;
            }
            Err(error) => return Err(error),
        };
        live.push(channel);
        for member in members {
            let id = Uuid::parse_str(&member).map_err(|_| ApiError::internal())?;
            if !named.contains(&id) && !origin.contains_key(&id) {
                origin.insert(id, (channel, name.clone()));
            }
            recipients.push(id);
        }
    }
    let mut seen = std::collections::HashSet::new();
    recipients.retain(|id| seen.insert(*id));
    Ok((recipients, live, origin))
}

async fn db_now(tx: &mut Tx) -> Result<i64, ApiError> {
    sqlx::query_scalar(&format!("SELECT {}", micros("clock_timestamp()")))
        .fetch_one(tx.conn())
        .await
        .map_err(|error| internal_db_error("read database clock", error))
}

async fn update_next_run(
    tx: &mut Tx,
    id: Uuid,
    next_run: i64,
    ended: bool,
) -> Result<(), ApiError> {
    sqlx::query(&format!(
        "UPDATE task_schedules SET next_run_at = {}, \
             status = CASE WHEN $2 THEN 'COMPLETED' ELSE 'ACTIVE' END, updated_at = now() WHERE id = $3",
        from_micros(1)
    ))
    .bind(next_run)
    .bind(ended)
    .bind(id)
    .execute(tx.conn())
    .await
    .map_err(|error| internal_db_error("advance schedule", error))?;
    Ok(())
}

/// `_materialize`: turn one claimed, due schedule into a task occurrence in the caller's transaction.
/// `Err` means "roll back and park".
async fn materialize(
    deps: &WorkerDeps,
    tx: &mut Tx,
    schedule: &Schedule,
) -> Result<Outcome, ApiError> {
    let mut run_at = schedule.next_run_at;
    let mut next_run: Option<i64> = None;
    let recurring = schedule.kind == "RECURRING";
    let rule = if recurring {
        Some(schedule.recurrence().map_err(|message| {
            tracing::error!(schedule_id = %schedule.id, message, "task_schedule_invalid");
            ApiError::internal()
        })?)
    } else {
        None
    };

    if let Some(rule) = &rule {
        if schedule.occurrence_count == 0 {
            let first = first_occurrence(rule);
            if first.is_none_or(|at| at > schedule.next_run_at) {
                sqlx::query(&format!(
                    "UPDATE task_schedules SET next_run_at = {}, updated_at = now() WHERE id = $2",
                    from_micros(1)
                ))
                .bind(first.unwrap_or(schedule.next_run_at))
                .bind(schedule.id)
                .execute(tx.conn())
                .await
                .map_err(|error| internal_db_error("move schedule to first occurrence", error))?;
                return Ok(Outcome::Idle);
            }
            run_at = first.unwrap_or(run_at);
        }
        let now = db_now(tx).await?;
        let (latest, following) = latest_due_occurrence(run_at, now, rule);
        run_at = latest;
        next_run = following;
        if run_at < now - RECURRENCE_GRACE_MICROS {
            let ended = next_run.is_none()
                || (schedule.end_condition == "ON_DATE"
                    && schedule
                        .end_at
                        .is_some_and(|end| next_run.is_some_and(|n| n > end)));
            update_next_run(
                tx,
                schedule.id,
                next_run.unwrap_or(schedule.next_run_at),
                ended,
            )
            .await?;
            tracing::info!(schedule_id = %schedule.id, "task_schedule_missed_occurrences_skipped");
            return Ok(Outcome::Idle);
        }
    }

    // Targets only for an occurrence that will actually be created.
    let (assignees, channels, origin) = resolve_targets(&deps.messaging, schedule).await?;
    if assignees.is_empty() {
        tracing::warn!(schedule_id = %schedule.id, "task_schedule_unassignable");
        return Ok(Outcome::Parked);
    }
    let project_channel = match schedule.project_id {
        Some(project) => Some(schedule.project_channel_id.ok_or_else(|| {
            tracing::error!(project_id = %project, "project has no channel");
            ApiError::internal()
        })?),
        None => None,
    };

    // The deadline of THIS occurrence, resolved against the moment it was due, not when the worker got to it.
    let deadline_rule = schedule.deadline.clone().map_err(|message| {
        tracing::error!(schedule_id = %schedule.id, message, "task_schedule_invalid_deadline_rule");
        ApiError::internal()
    })?;
    let deadline_at = match &deadline_rule {
        Some(rule) => Some(resolve_deadline(rule, run_at, deps.zones.as_ref()).map_err(|error| {
            tracing::warn!(schedule_id = %schedule.id, error = %error, "task_schedule_deadline_unresolvable");
            ApiError::internal()
        })?),
        None => schedule.deadline_at,
    };

    let org_text = schedule.org_id.to_string();
    let title = deps
        .cryptor
        .decrypt(tx, &org_text, schedule.title_enc.as_deref())
        .await
        .map_err(|error| internal_db_error("decrypt schedule title", error))?
        .unwrap_or_default();
    let description = deps
        .cryptor
        .decrypt(tx, &org_text, schedule.description_enc.as_deref())
        .await
        .map_err(|error| internal_db_error("decrypt schedule description", error))?
        .unwrap_or_default();
    let sender_username: String = sqlx::query_scalar(
        "SELECT username FROM user_projection WHERE user_id = $1 AND org_id = $2",
    )
    .bind(schedule.sender_id)
    .bind(schedule.org_id)
    .fetch_optional(tx.conn())
    .await
    .map_err(|error| internal_db_error("resolve schedule sender", error))?
    .unwrap_or_default();
    let occurrence_number = schedule.occurrence_count + 1;
    let task = Uuid::now_v7();
    sqlx::query(&format!(
        "INSERT INTO tasks (id, org_id, sender_id, title_enc, description_enc, channel_id, schedule_id, \
                            occurrence_number, deadline_at, project_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, {}, $10)",
        from_micros(9)
    ))
    .bind(task)
    .bind(schedule.org_id)
    .bind(schedule.sender_id)
    .bind(&schedule.title_enc)
    .bind(&schedule.description_enc)
    // Legacy single-channel column: the first live assignment channel (the project channel is linked
    // through project_id).
    .bind(channels.first().copied())
    .bind(schedule.id)
    .bind(i32::try_from(occurrence_number).unwrap_or(i32::MAX))
    .bind(deadline_at)
    .bind(schedule.project_id)
    .execute(tx.conn())
    .await
    .map_err(|error| internal_db_error("insert occurrence", error))?;
    if !channels.is_empty() {
        sqlx::query(
            "INSERT INTO task_channels (task_id, org_id, channel_id) \
             SELECT $1, $2, c FROM unnest($3::uuid[]) AS c ON CONFLICT (task_id, channel_id) DO NOTHING",
        )
        .bind(task)
        .bind(schedule.org_id)
        .bind(&channels[..])
        .execute(tx.conn())
        .await
        .map_err(|error| internal_db_error("insert occurrence channels", error))?;
    }
    sqlx::query(
        "INSERT INTO task_assignees (task_id, org_id, assignee_id, status, status_version) \
         SELECT $1, $2, a, 'SENT', 0 FROM unnest($3::uuid[]) AS a",
    )
    .bind(task)
    .bind(schedule.org_id)
    .bind(&assignees[..])
    .execute(tx.conn())
    .await
    .map_err(|error| internal_db_error("insert occurrence assignees", error))?;
    let occurred_at = database_timestamp(tx).await?;
    let mut event_ids = Vec::with_capacity(assignees.len());
    let mut payloads = Vec::with_capacity(assignees.len());
    for assignee in &assignees {
        let channel = origin
            .get(assignee)
            .map(|(id, name)| (id.to_string(), name.clone()));
        let payload = task_assigned(TaskAssigned {
            event_id: Uuid::now_v7(),
            org_id: schedule.org_id,
            occurred_at: occurred_at.clone(),
            task_id: task,
            assignee_id: *assignee,
            sender_id: schedule.sender_id,
            status_version: 0,
            sender_username: &sender_username,
            title: &title,
            description: &description,
            members: &[],
            channel: channel
                .as_ref()
                .map(|(id, name)| (id.as_str(), Some(name.as_str()))),
        });
        event_ids.push(Uuid::now_v7());
        payloads.push(
            serde_json::to_string(&payload)
                .map_err(|error| internal_db_error("encode occurrence event", error))?,
        );
    }
    sqlx::query(
        "INSERT INTO outbox (id, topic, kafka_key, payload) \
         SELECT i, 'task.events.v1', $1, CAST(p AS jsonb) FROM unnest($2::uuid[], $3::text[]) AS t(i, p)",
    )
    .bind(task.to_string())
    .bind(&event_ids[..])
    .bind(&payloads[..])
    .execute(tx.conn())
    .await
    .map_err(|error| internal_db_error("enqueue occurrence events", error))?;

    // Keep the schedule due until project-channel membership is confirmed: a failure here rolls the whole
    // occurrence back and parks the schedule; a successful sync is idempotent on retry.
    if let Some(channel) = project_channel {
        deps.messaging
            .sync_channel_members(schedule.org_id, channel, schedule.sender_id, &assignees)
            .await?;
    }

    if schedule.kind == "SCHEDULED" {
        sqlx::query(
            "UPDATE task_schedules SET occurrence_count = $1, status = 'COMPLETED', updated_at = now() WHERE id = $2",
        )
        .bind(i32::try_from(occurrence_number).unwrap_or(i32::MAX))
        .bind(schedule.id)
        .execute(tx.conn())
        .await
        .map_err(|error| internal_db_error("complete scheduled task", error))?;
    } else if let Some(rule) = &rule {
        let next = next_run.or_else(|| next_occurrence(run_at, rule));
        let ended = series_ends(
            next,
            &schedule.end_condition,
            occurrence_number,
            schedule.occurrence_limit,
            schedule.end_at,
        );
        sqlx::query(&format!(
            "UPDATE task_schedules SET occurrence_count = $2, next_run_at = {}, \
                 status = CASE WHEN $3 THEN 'COMPLETED' ELSE 'ACTIVE' END, updated_at = now() WHERE id = $4",
            from_micros(1)
        ))
        .bind(next.unwrap_or(schedule.next_run_at))
        .bind(i32::try_from(occurrence_number).unwrap_or(i32::MAX))
        .bind(ended)
        .bind(schedule.id)
        .execute(tx.conn())
        .await
        .map_err(|error| internal_db_error("advance recurring schedule", error))?;
    }
    Ok(Outcome::Materialized(schedule.id))
}

fn claim_sql() -> String {
    format!(
        "SELECT s.id, s.org_id, s.sender_id, s.title_enc, s.description_enc, s.channel_id, s.channel_ids, \
                s.assignee_ids, s.project_id, p.channel_id AS project_channel_id, s.kind::text AS kind, \
                {start_at} AS start_at, s.frequency::text AS frequency, s.frequency_interval::int4 AS frequency_interval, \
                s.weekdays::int4[] AS weekdays, s.monthly_rule::text AS monthly_rule, \
                s.monthly_day::int4 AS monthly_day, s.monthly_ordinal::int4 AS monthly_ordinal, \
                s.monthly_weekday::int4 AS monthly_weekday, s.end_condition::text AS end_condition, \
                {end_at} AS end_at, s.occurrence_limit::int4 AS occurrence_limit, \
                s.occurrence_count::int4 AS occurrence_count, {next_run_at} AS next_run_at, \
                {deadline_at} AS deadline_at, s.deadline_kind::text AS deadline_kind, \
                s.deadline_amount::int4 AS deadline_amount, s.deadline_unit::text AS deadline_unit, \
                to_char(s.deadline_time, 'HH24:MI') AS deadline_time, s.deadline_tz::text AS deadline_tz \
         FROM task_schedules s \
         LEFT JOIN projects p ON p.id = s.project_id AND p.org_id = s.org_id \
         WHERE s.status = 'ACTIVE' AND s.next_run_at <= now() \
           AND s.id <> ALL(CAST($1 AS uuid[])) AND s.org_id <> ALL(CAST($2 AS uuid[])) \
         ORDER BY s.next_run_at, s.id LIMIT 1 FOR UPDATE OF s SKIP LOCKED",
        start_at = micros("s.start_at"),
        end_at = micros("s.end_at"),
        next_run_at = micros("s.next_run_at"),
        deadline_at = micros("s.deadline_at"),
    )
}

/// `_claim_due_schedule`: claim one due schedule and run it in its own system transaction.
pub async fn claim_due_schedule(deps: &WorkerDeps, parked: &Parked) -> Result<Outcome, ApiError> {
    // Suspended organizations (subscription lapsed) get no new scheduled tasks; the schedules stay due.
    let suspended = parse_suspended(deps.auth.guard.suspended_orgs().await);
    let mut tx = deps
        .db
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .map_err(|error| internal_db_error("begin schedule claim", error))?;
    let row = sqlx::query(&claim_sql())
        .bind(&parked.ids()[..])
        .bind(&suspended[..])
        .fetch_optional(tx.conn())
        .await
        .map_err(|error| internal_db_error("claim due schedule", error))?;
    let Some(row) = row else {
        tx.rollback()
            .await
            .map_err(|error| internal_db_error("end empty schedule claim", error))?;
        return Ok(Outcome::Idle);
    };
    let schedule = load(&row)?;
    match materialize(deps, &mut tx, &schedule).await {
        Ok(Outcome::Parked) => {
            // Nothing persisted: leave the schedule exactly as it was.
            let _ = tx.rollback().await;
            parked.park(schedule.id);
            Ok(Outcome::Parked)
        }
        Ok(outcome) => {
            tx.commit()
                .await
                .map_err(|error| internal_db_error("commit schedule run", error))?;
            Ok(outcome)
        }
        Err(error) => {
            // Nothing of this occurrence is persisted (one transaction), and the schedule must not block
            // the ones behind it.
            let _ = tx.rollback().await;
            parked.park(schedule.id);
            tracing::error!(schedule_id = %schedule.id, status = error.status(), "task_schedule_materialization_failed");
            Ok(Outcome::Parked)
        }
    }
}

/// `run_due_schedules_once`: up to [`BATCH_SIZE`] claims; returns how many occurrences were created.
pub async fn run_due_schedules_once(deps: &WorkerDeps, parked: &Parked) -> usize {
    let mut processed = 0;
    for _ in 0..BATCH_SIZE {
        match claim_due_schedule(deps, parked).await {
            Err(error) => {
                tracing::error!(
                    status = error.status(),
                    "task_schedule_materialization_failed"
                );
                break;
            }
            Ok(Outcome::Idle) => break,
            Ok(Outcome::Parked) => continue,
            Ok(Outcome::Materialized(id)) => {
                processed += 1;
                tracing::info!(schedule_id = %id, "task_schedule_materialized");
            }
        }
    }
    processed
}

/// The worker task: poll, then wait [`POLL_INTERVAL`] or until shutdown.
pub fn spawn_worker(deps: WorkerDeps, mut shutdown: watch::Receiver<bool>) -> JoinHandle<()> {
    tokio::spawn(async move {
        let parked = Parked::default();
        while !*shutdown.borrow() {
            run_due_schedules_once(&deps, &parked).await;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn series_end_rules_follow_the_legacy_expression() {
        // No next occurrence: the series ends whatever its condition.
        assert!(series_ends(None, "NO_END", 3, None, None));
        assert!(!series_ends(Some(10), "NO_END", 3, None, None));
        assert!(!series_ends(
            Some(10),
            "AFTER_OCCURRENCES",
            2,
            Some(3),
            None
        ));
        assert!(series_ends(Some(10), "AFTER_OCCURRENCES", 3, Some(3), None));
        assert!(!series_ends(Some(10), "ON_DATE", 1, None, Some(10)));
        assert!(series_ends(Some(11), "ON_DATE", 1, None, Some(10)));
    }

    #[test]
    fn parking_expires_and_hides_ids_until_then() {
        let parked = Parked::default();
        let id = Uuid::from_u128(7);
        assert!(parked.ids().is_empty());
        parked.park(id);
        assert_eq!(parked.ids(), vec![id]);
    }

    #[test]
    fn sql_fragments_are_exact_and_the_claim_is_skip_locked() {
        assert_eq!(
            from_micros(3),
            "(timestamptz 'epoch' + ($3::bigint * interval '1 microsecond'))"
        );
        let sql = claim_sql();
        assert!(sql.contains("FOR UPDATE OF s SKIP LOCKED"));
        assert!(sql.contains("s.status = 'ACTIVE' AND s.next_run_at <= now()"));
        assert!(sql.contains("s.org_id <> ALL(CAST($2 AS uuid[]))"));
    }

    #[test]
    fn declared_channels_fall_back_to_the_pre_012_single_channel() {
        let channel = Uuid::from_u128(1);
        let schedule = |ids: Vec<Uuid>| Schedule {
            id: Uuid::nil(),
            org_id: Uuid::nil(),
            sender_id: Uuid::nil(),
            title_enc: None,
            description_enc: None,
            channel_id: Some(channel),
            channel_ids: ids,
            assignee_ids: vec![],
            project_id: None,
            project_channel_id: None,
            kind: "SCHEDULED".into(),
            start_at: 0,
            frequency: None,
            interval: 1,
            weekdays: vec![],
            monthly_rule: None,
            monthly_day: None,
            monthly_ordinal: None,
            monthly_weekday: None,
            end_condition: "NO_END".into(),
            end_at: None,
            occurrence_limit: None,
            occurrence_count: 0,
            next_run_at: 0,
            deadline_at: None,
            deadline: Ok(None),
        };
        assert_eq!(schedule(vec![]).declared_channels(), vec![channel]);
        let other = Uuid::from_u128(2);
        assert_eq!(schedule(vec![other]).declared_channels(), vec![other]);
    }
}
