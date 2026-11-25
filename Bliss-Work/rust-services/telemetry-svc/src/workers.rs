//! Background workers and maintenance jobs of telemetry-svc. Ports of `sweeper.py`, `jobs/rollup.py` (the
//! in-process `Roller` and the `rollup` CLI job) and `jobs/prune.py`.
//!
//! * Sweeper (in-process, every `SWEEPER_INTERVAL_SECONDS`): closes sessions nobody said goodbye for (killed
//!   tab, crashed browser, closed lid). `ended_at` is BACKDATED to `last_seen_at`, not set to the sweep
//!   time: recording the sweep time would credit every user up to one extra timeout window of online time,
//!   every day. One sweeper at a time across the whole deployment via `pg_try_advisory_xact_lock`
//!   (XACT-scoped so it cannot leak across a pooled connection or a transaction-mode pooler).
//! * Roller (in-process, every `ROLLUP_INTERVAL_SECONDS`): keeps `activity_daily` warm by re-running the
//!   rollup for yesterday and today, after pulling the server's meeting record (`meeting_sync`, in its own
//!   short transactions so the HTTP read never holds the roll's advisory lock), then re-reconciles
//!   person-days that received late intervals. Every write is an upsert keyed on (org, user, day), so a
//!   repeat produces the same rows, not doubled ones.
//! * `rollup_day` (CLI `rollup --day=... | --from=... --to=...`): the same idempotent rollup for any day.
//! * `prune` (CLI `prune [--dry-run]`): drops expired raw partitions and trims the small tables, but
//!   REFUSES to run if a day it is about to drop was never rolled up (rollups are the only thing that
//!   survives; dropping a never-rolled-up partition destroys that day permanently and silently). A refusal
//!   is a non-zero exit so the scheduler goes red.
//!
//! All of them span orgs and so run under the cross-org system scope. Day arithmetic uses UTC dates (the
//! legacy roller's `datetime.now(utc).date()`), and SQL applies the rollup time zone by NAME, which
//! `config.rs` currently pins to UTC (owner decision D-T1).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::sync::Arc;
use std::time::Duration;

use bliss_db::system::SystemPurpose;
use bliss_db::{Db, Tx};
use chrono::{Days, NaiveDate, Utc};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::activity::FILE_SECURITY_ACTIONS;
use crate::meeting_sync::{MeetingSyncConfig, sync_meeting_stints};
use crate::reconcile::UtcZone;
use crate::reconcile_store::{StoreSettings, rollup_late, rollup_reconciled};

/// Advisory-lock keys: arbitrary constants, stable across replicas and distinct from each other (Postgres
/// advisory locks share one keyspace per database, and telemetrydb is this service's alone).
pub const SWEEP_LOCK: i64 = 0x7E1E_5E55;
pub const ROLL_LOCK: i64 = 0x801B_0110;

/// Kafka dedup keys only need to outlive any plausible redelivery window; a week is far beyond it.
pub const CONSUMED_EVENT_RETENTION_DAYS: i32 = 7;
/// A beacon-batch claim only needs to outlive a client's own retry window; a day is generous margin.
pub const BEACON_BATCH_RETENTION_DAYS: i32 = 1;
const PARTITION_PREFIX: &str = "activity_events_";

#[derive(Debug, Clone)]
pub struct WorkerSettings {
    pub rollup_timezone: String,
    pub rollup_interval: Duration,
    pub sweeper_interval: Duration,
    pub session_timeout_seconds: i64,
    pub raw_retention_days: i64,
    pub interval_retention_days: i64,
    pub derived_interval_retention_days: i64,
    pub partition_days_ahead: i32,
    pub store: StoreSettings,
}

#[derive(Debug, thiserror::Error)]
pub enum JobError {
    #[error("database: {0}")]
    Database(String),
    /// A partition (or session) is due for deletion but its day was never rolled up.
    #[error("{0}")]
    Unrolled(String),
}

fn db(error: impl std::fmt::Display) -> JobError {
    JobError::Database(error.to_string())
}

fn day_text(day: NaiveDate) -> String {
    day.format("%Y-%m-%d").to_string()
}

fn mirror_actions() -> Vec<&'static str> {
    let mut names: Vec<&'static str> = FILE_SECURITY_ACTIONS
        .iter()
        .map(|(_, mirrored)| *mirrored)
        .collect();
    names.sort_unstable();
    names
}

// ---------------------------------------------------------------------------------------------
// Rollup
// ---------------------------------------------------------------------------------------------

/// A session belongs to the day if ANY part of its wall-clock span overlaps it (not just the day it
/// STARTED on); its counters are prorated by the day's share of the session's total span, strictly better
/// than crediting 100% to one day. `online_ms` is exact (the clipped overlap).
const SESSION_ROLLUP: &str = "\
WITH day_bounds AS ( \
    SELECT (CAST(CAST($1 AS date) AS timestamp) AT TIME ZONE $2) AS day_start, \
           (CAST(CAST($1 AS date) AS timestamp) AT TIME ZONE $2) + interval '1 day' AS day_end \
), overlapping AS ( \
    SELECT s.org_id, s.user_id, s.active_ms, s.idle_ms, s.started_at, \
           COALESCE(s.ended_at, s.last_seen_at) AS session_end, \
           GREATEST(s.started_at, db.day_start) AS clipped_start, \
           LEAST(COALESCE(s.ended_at, s.last_seen_at), db.day_end) AS clipped_end \
      FROM user_sessions s, day_bounds db \
     WHERE s.started_at < db.day_end AND COALESCE(s.ended_at, s.last_seen_at) >= db.day_start \
), per_session AS ( \
    SELECT org_id, user_id, active_ms, idle_ms, clipped_start, clipped_end, \
           EXTRACT(EPOCH FROM (clipped_end - clipped_start)) * 1000 AS day_online_ms, \
           GREATEST(EXTRACT(EPOCH FROM (session_end - started_at)) * 1000, 1) AS total_online_ms \
      FROM overlapping \
) \
INSERT INTO activity_daily ( \
    org_id, user_id, day, first_seen_at, last_seen_at, sessions_count, active_ms, idle_ms, online_ms, computed_at) \
SELECT org_id, user_id, CAST($1 AS date), MIN(clipped_start), MAX(clipped_end), COUNT(*), \
       COALESCE(SUM(active_ms * day_online_ms / total_online_ms), 0)::bigint, \
       COALESCE(SUM(idle_ms * day_online_ms / total_online_ms), 0)::bigint, \
       COALESCE(SUM(day_online_ms), 0)::bigint, now() \
  FROM per_session GROUP BY org_id, user_id \
ON CONFLICT (org_id, user_id, day) DO UPDATE SET \
    first_seen_at = EXCLUDED.first_seen_at, last_seen_at = EXCLUDED.last_seen_at, \
    sessions_count = EXCLUDED.sessions_count, active_ms = EXCLUDED.active_ms, \
    idle_ms = EXCLUDED.idle_ms, online_ms = EXCLUDED.online_ms, computed_at = now()";

/// Events are rolled up separately from sessions because a member can generate activity with no session at
/// all (every server-observed row arrives via Kafka carrying no session id). Each jsonb map is aggregated
/// from its OWN pre-grouped CTE: `jsonb_object_agg` raises on a duplicate key. The derived file-security
/// mirror rows are excluded (they restate an engagement row already counted).
const EVENT_ROLLUP: &str = "\
WITH day_rows AS ( \
    SELECT org_id, user_id, surface, action, COALESCE(duration_ms, 0) AS ms, \
           EXTRACT(HOUR FROM occurred_at AT TIME ZONE $2)::int AS hour \
      FROM activity_events \
     WHERE (occurred_at AT TIME ZONE $2)::date = CAST($1 AS date) \
       AND NOT (action = ANY(CAST($3 AS text[]))) \
), totals AS ( \
    SELECT org_id, user_id, COUNT(*) AS events FROM day_rows GROUP BY org_id, user_id \
), surfaces AS ( \
    SELECT org_id, user_id, jsonb_object_agg(surface, ms) AS by_surface \
      FROM (SELECT org_id, user_id, surface, SUM(ms) AS ms FROM day_rows \
             WHERE surface IS NOT NULL GROUP BY org_id, user_id, surface) s \
     GROUP BY org_id, user_id \
), actions AS ( \
    SELECT org_id, user_id, jsonb_object_agg(action, n) AS by_action \
      FROM (SELECT org_id, user_id, action, COUNT(*) AS n FROM day_rows \
             GROUP BY org_id, user_id, action) a \
     GROUP BY org_id, user_id \
), hours AS ( \
    SELECT org_id, user_id, jsonb_object_agg(hour::text, ms) AS by_hour \
      FROM (SELECT org_id, user_id, hour, SUM(ms) AS ms FROM day_rows \
             GROUP BY org_id, user_id, hour) h \
     GROUP BY org_id, user_id \
) \
INSERT INTO activity_daily (org_id, user_id, day, events_count, by_surface, by_action, by_hour, computed_at) \
SELECT t.org_id, t.user_id, CAST($1 AS date), t.events, \
       COALESCE(s.by_surface, '{}'::jsonb), COALESCE(a.by_action, '{}'::jsonb), \
       COALESCE(h.by_hour, '{}'::jsonb), now() \
  FROM totals t \
  LEFT JOIN surfaces s USING (org_id, user_id) \
  LEFT JOIN actions a USING (org_id, user_id) \
  LEFT JOIN hours h USING (org_id, user_id) \
ON CONFLICT (org_id, user_id, day) DO UPDATE SET \
    events_count = EXCLUDED.events_count, by_surface = EXCLUDED.by_surface, \
    by_action = EXCLUDED.by_action, by_hour = EXCLUDED.by_hour, computed_at = now()";

/// The three rollups for one day inside an open system-scope transaction: sessions FIRST (it inserts the
/// row the event rollup then upserts onto), then events, then reconciliation (which fills only the `rec_*`
/// columns and leaves the legacy ones alone). Returns the reconciled person-days.
async fn rollup_in(
    tx: &mut Tx,
    settings: &WorkerSettings,
    day: NaiveDate,
) -> Result<usize, JobError> {
    sqlx::query(SESSION_ROLLUP)
        .bind(day_text(day))
        .bind(&settings.rollup_timezone)
        .execute(tx.conn())
        .await
        .map_err(db)?;
    sqlx::query(EVENT_ROLLUP)
        .bind(day_text(day))
        .bind(&settings.rollup_timezone)
        .bind(mirror_actions())
        .execute(tx.conn())
        .await
        .map_err(db)?;
    rollup_reconciled(tx, &UtcZone, &settings.store, day)
        .await
        .map_err(|error| {
            JobError::Database(format!(
                "reconcile {}: status {}",
                day_text(day),
                error.status()
            ))
        })
}

/// `python -m app.jobs.rollup`: roll up one day, in its own transaction.
pub async fn rollup_day(
    database: &Db,
    settings: &WorkerSettings,
    day: NaiveDate,
) -> Result<usize, JobError> {
    let mut tx = database
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .map_err(db)?;
    let reconciled = rollup_in(&mut tx, settings, day).await?;
    tx.commit().await.map_err(db)?;
    tracing::info!(day = %day_text(day), timezone = %settings.rollup_timezone, reconciled, "rollup_complete");
    Ok(reconciled)
}

/// One roller tick. The meeting pull happens FIRST, in its own short transactions: the reconcile uses it,
/// and the HTTP read must not hold the roll's advisory lock.
pub async fn roll_once(
    database: &Db,
    settings: &WorkerSettings,
    http: &reqwest::Client,
    meeting: &MeetingSyncConfig,
) -> Result<(), JobError> {
    let today = Utc::now().date_naive();
    sync_meeting_stints(database, http, meeting).await;
    let mut tx = database
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .map_err(db)?;
    // Held for the whole tick (released at commit/rollback): the point is to stop every replica rolling up
    // at once, not merely to observe that one of them is.
    let got: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)")
        .bind(ROLL_LOCK)
        .fetch_one(tx.conn())
        .await
        .map_err(db)?;
    if !got {
        tx.rollback().await.map_err(db)?;
        return Ok(());
    }
    let yesterday = today.checked_sub_days(Days::new(1)).unwrap_or(today);
    for day in [yesterday, today] {
        rollup_in(&mut tx, settings, day).await?;
    }
    // Older days that received late intervals (offline devices flushing).
    let since_ms = (Utc::now() - chrono::Duration::hours(3)).timestamp_millis();
    rollup_late(
        &mut tx,
        &UtcZone,
        &settings.rollup_timezone,
        &settings.store,
        since_ms,
    )
    .await
    .map_err(|error| JobError::Database(format!("late rollup: status {}", error.status())))?;
    tx.commit().await.map_err(db)
}

pub fn spawn_roller(
    database: Db,
    settings: Arc<WorkerSettings>,
    http: reqwest::Client,
    meeting: MeetingSyncConfig,
    mut shutdown: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        tracing::info!(
            interval_s = settings.rollup_interval.as_secs(),
            "roller_started"
        );
        while !*shutdown.borrow() {
            // A bad tick must not kill the loop.
            if let Err(error) = roll_once(&database, &settings, &http, &meeting).await {
                tracing::error!(error = %error, "roll_failed");
            }
            if wait_for(&mut shutdown, settings.rollup_interval).await {
                break;
            }
        }
        tracing::info!("roller_stopped");
    })
}

// ---------------------------------------------------------------------------------------------
// Sweeper
// ---------------------------------------------------------------------------------------------

/// Close sessions whose last beat is older than the timeout, at their `last_seen_at`. Returns how many.
pub async fn sweep_once(database: &Db, timeout_seconds: i64) -> Result<u64, JobError> {
    let mut tx = database
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .map_err(db)?;
    // try_ rather than plain advisory lock: a replica that loses the race skips this tick instead of queuing
    // behind the winner and redoing work that is already done.
    let got: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock($1)")
        .bind(SWEEP_LOCK)
        .fetch_one(tx.conn())
        .await
        .map_err(db)?;
    if !got {
        tx.rollback().await.map_err(db)?;
        return Ok(0);
    }
    let result = sqlx::query(
        "UPDATE user_sessions SET ended_at = last_seen_at, end_reason = 'timeout' \
          WHERE ended_at IS NULL AND last_seen_at < now() - make_interval(secs => $1)",
    )
    .bind(timeout_seconds as f64)
    .execute(tx.conn())
    .await
    .map_err(db)?;
    tx.commit().await.map_err(db)?;
    if result.rows_affected() > 0 {
        tracing::info!(count = result.rows_affected(), "sessions_swept");
    }
    Ok(result.rows_affected())
}

pub fn spawn_sweeper(
    database: Db,
    settings: Arc<WorkerSettings>,
    mut shutdown: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        tracing::info!(
            interval_s = settings.sweeper_interval.as_secs(),
            "sweeper_started"
        );
        // The first sweep happens one interval after start, as in the legacy loop.
        while !wait_for(&mut shutdown, settings.sweeper_interval).await {
            if let Err(error) = sweep_once(&database, settings.session_timeout_seconds).await {
                tracing::error!(error = %error, "sweep_failed");
            }
        }
        tracing::info!("sweeper_stopped");
    })
}

// ---------------------------------------------------------------------------------------------
// Prune
// ---------------------------------------------------------------------------------------------

/// The day a partition name stands for (`activity_events_YYYYMMDD`); `None` for anything that is not one of
/// ours (a manual copy, a rename), which is NEVER dropped.
pub fn partition_day(name: &str) -> Option<NaiveDate> {
    let stamp = name.strip_prefix(PARTITION_PREFIX)?;
    if stamp.len() != 8 || !stamp.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    NaiveDate::parse_from_str(stamp, "%Y%m%d").ok()
}

async fn expired_partitions(
    tx: &mut Tx,
    cutoff: NaiveDate,
) -> Result<Vec<(String, NaiveDate)>, JobError> {
    let names = sqlx::query_scalar::<_, String>(
        "SELECT c.relname::text FROM pg_class c \
           JOIN pg_inherits i ON i.inhrelid = c.oid \
           JOIN pg_class p ON p.oid = i.inhparent \
          WHERE p.relname = 'activity_events' AND c.relkind = 'r' ORDER BY c.relname",
    )
    .fetch_all(tx.conn())
    .await
    .map_err(db)?;
    let mut out = Vec::new();
    for name in names {
        match partition_day(&name) {
            Some(day) if day < cutoff => out.push((name, day)),
            Some(_) => {}
            None => tracing::warn!(name = %name, "prune_unrecognized_partition"),
        }
    }
    Ok(out)
}

/// Refuse to drop a day whose aggregates were never computed, for EVERY org that had activity that day.
/// Rollups are per (org, user, day), so "was this day rolled up" is asked per org, not once for the table:
/// an org whose events arrived late would otherwise be invisible to a single EXISTS the moment any OTHER
/// org's rollup for the same day exists.
async fn assert_rolled_up(tx: &mut Tx, day: NaiveDate) -> Result<(), JobError> {
    let next = day.checked_add_days(Days::new(1)).unwrap_or(day);
    let unrolled = sqlx::query_scalar::<_, uuid::Uuid>(
        "SELECT DISTINCT ae.org_id FROM activity_events ae \
          WHERE ae.occurred_at >= CAST($1 AS date) AND ae.occurred_at < CAST($2 AS date) \
            AND NOT EXISTS (SELECT 1 FROM activity_daily ad \
                             WHERE ad.org_id = ae.org_id AND ad.day = CAST($1 AS date))",
    )
    .bind(day_text(day))
    .bind(day_text(next))
    .fetch_all(tx.conn())
    .await
    .map_err(db)?;
    if unrolled.is_empty() {
        return Ok(());
    }
    Err(JobError::Unrolled(format!(
        "{} has raw events for {} org(s) with no activity_daily rollup; run `telemetry-svc rollup --day={}` first",
        day_text(day),
        unrolled.len(),
        day_text(day)
    )))
}

/// The same safety property for `user_sessions`: checked at BOTH of a session's endpoints (a midnight-
/// spanning session is prorated across every day it touches). Needed because `assert_rolled_up` only looks
/// at `activity_events`, and a day whose only activity was heartbeat traffic has no qualifying event rows.
async fn assert_sessions_rolled_up(
    tx: &mut Tx,
    zone: &str,
    retention_days: i32,
) -> Result<(), JobError> {
    let unrolled = sqlx::query_as::<_, (uuid::Uuid, String)>(
        "SELECT DISTINCT org_id, to_char(day, 'YYYY-MM-DD') FROM ( \
             SELECT org_id, (started_at AT TIME ZONE $2)::date AS day FROM user_sessions \
              WHERE ended_at IS NOT NULL AND ended_at < now() - make_interval(days => $1) \
             UNION \
             SELECT org_id, (ended_at AT TIME ZONE $2)::date AS day FROM user_sessions \
              WHERE ended_at IS NOT NULL AND ended_at < now() - make_interval(days => $1) \
         ) endpoints \
         WHERE NOT EXISTS (SELECT 1 FROM activity_daily ad \
                            WHERE ad.org_id = endpoints.org_id AND ad.day = endpoints.day)",
    )
    .bind(retention_days)
    .bind(zone)
    .fetch_all(tx.conn())
    .await
    .map_err(db)?;
    if unrolled.is_empty() {
        return Ok(());
    }
    let mut days: Vec<&str> = unrolled.iter().map(|(_, day)| day.as_str()).collect();
    days.sort_unstable();
    Err(JobError::Unrolled(format!(
        "user_sessions has {} (org, day) pair(s) about to be pruned with no activity_daily rollup, spanning {}..{}; \
         run `telemetry-svc rollup` for the missing day(s) first",
        unrolled.len(),
        days.first().copied().unwrap_or(""),
        days.last().copied().unwrap_or("")
    )))
}

/// What a prune run did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PruneReport {
    pub partitions_dropped: usize,
    pub sessions: u64,
    pub consumed: u64,
    pub beacon_batches: u64,
    pub client_event_claims: u64,
    pub activity_sessions: u64,
    pub activity_intervals: u64,
    pub derived_intervals: u64,
}

pub async fn prune(
    database: &Db,
    settings: &WorkerSettings,
    dry_run: bool,
) -> Result<PruneReport, JobError> {
    let cutoff = Utc::now()
        .date_naive()
        .checked_sub_days(Days::new(
            u64::try_from(settings.raw_retention_days).unwrap_or(90),
        ))
        .ok_or_else(|| JobError::Database("retention cutoff out of range".into()))?;

    // Keep the window ahead of "now" open BEFORE deleting anything, so a failure below can never leave
    // ingest without a partition to write to. Its own transaction, deliberately: the system-scope setting is
    // transaction-local, so continuing in the same one after a commit would leave later reads fenced by RLS
    // with no org context, returning zero rows, and `assert_rolled_up` would conclude there was nothing to
    // lose and drop a partition whose aggregates were never computed.
    {
        let mut tx = database
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(db)?;
        sqlx::query("SELECT ensure_activity_partitions($1)")
            .bind(settings.partition_days_ahead)
            .execute(tx.conn())
            .await
            .map_err(db)?;
        tx.commit().await.map_err(db)?;
    }

    let mut tx = database
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .map_err(db)?;
    let mut report = PruneReport::default();
    for (name, day) in expired_partitions(&mut tx, cutoff).await? {
        assert_rolled_up(&mut tx, day).await?;
        if dry_run {
            tracing::info!(partition = %name, day = %day_text(day), "prune_would_drop");
            continue;
        }
        // DROP, not DELETE: the entire reason the table is partitioned by day. The name is one of ours
        // (prefix and digits verified by `partition_day`), so quoting it is safe.
        sqlx::query(&format!(
            "DROP TABLE IF EXISTS \"{}\"",
            name.replace('"', "")
        ))
        .execute(tx.conn())
        .await
        .map_err(db)?;
        report.partitions_dropped += 1;
        tracing::info!(partition = %name, day = %day_text(day), "prune_dropped_partition");
    }
    let retention = i32::try_from(settings.raw_retention_days).unwrap_or(90);
    assert_sessions_rolled_up(&mut tx, &settings.rollup_timezone, retention).await?;
    if dry_run {
        tx.rollback().await.map_err(db)?;
        return Ok(report);
    }

    // Sessions are not partitioned (orders of magnitude fewer), so they are deleted the ordinary way.
    report.sessions = delete_older(&mut tx, "DELETE FROM user_sessions WHERE ended_at IS NOT NULL AND ended_at < now() - make_interval(days => $1)", retention).await?;
    report.consumed = delete_older(
        &mut tx,
        "DELETE FROM consumed_events WHERE consumed_at < now() - make_interval(days => $1)",
        CONSUMED_EVENT_RETENTION_DAYS,
    )
    .await?;
    report.beacon_batches = delete_older(
        &mut tx,
        "DELETE FROM beacon_batches WHERE claimed_at < now() - make_interval(days => $1)",
        BEACON_BATCH_RETENTION_DAYS,
    )
    .await?;
    report.client_event_claims = delete_older(
        &mut tx,
        "DELETE FROM client_event_claims WHERE claimed_at < now() - make_interval(days => $1)",
        retention,
    )
    .await?;
    // `activity_sessions` is a DERIVED, recomputable projection (never a rollup input), so it needs no
    // rolled-up gate; it shares the raw retention window and holds `app_name`/`domain` in the CLEAR.
    report.activity_sessions = delete_older(
        &mut tx,
        "DELETE FROM activity_sessions WHERE ended_at < now() - make_interval(days => $1)",
        retention,
    )
    .await?;

    // Cursor-engine / derived intervals: kept until their day has been reconciled into activity_daily (the
    // only input the reconciled numbers can be recomputed from). The second arm is a valve, not the rule: a
    // day that never reconciled must not hold personal activity data forever.
    let interval_days = i32::try_from(settings.interval_retention_days).unwrap_or(90);
    report.activity_intervals = sqlx::query(
        "DELETE FROM activity_intervals i \
          WHERE (i.ended_at < now() - make_interval(days => $1) AND EXISTS ( \
                    SELECT 1 FROM activity_daily a \
                     WHERE a.org_id = i.org_id AND a.user_id = i.user_id \
                       AND a.day = (i.started_at AT TIME ZONE $3)::date AND a.reconciled_at IS NOT NULL)) \
             OR i.ended_at < now() - make_interval(days => $2)",
    )
    .bind(interval_days)
    .bind(interval_days.saturating_mul(2))
    .bind(&settings.rollup_timezone)
    .execute(tx.conn())
    .await
    .map_err(db)?
    .rows_affected();
    // Derived rows dominate the table and are only a fallback input, so they leave sooner than cursor rows,
    // under the same reconciled-day guard and the same never-forever valve.
    let derived_days = i32::try_from(
        settings
            .derived_interval_retention_days
            .min(settings.interval_retention_days),
    )
    .unwrap_or(30);
    report.derived_intervals = sqlx::query(
        "DELETE FROM activity_intervals i \
          WHERE i.source <> 'cursor_primary' \
            AND ((i.ended_at < now() - make_interval(days => $1) AND EXISTS ( \
                    SELECT 1 FROM activity_daily a \
                     WHERE a.org_id = i.org_id AND a.user_id = i.user_id \
                       AND a.day = (i.started_at AT TIME ZONE $3)::date AND a.reconciled_at IS NOT NULL)) \
                 OR i.ended_at < now() - make_interval(days => $2))",
    )
    .bind(derived_days)
    .bind(derived_days.saturating_mul(2))
    .bind(&settings.rollup_timezone)
    .execute(tx.conn())
    .await
    .map_err(db)?
    .rows_affected();
    tx.commit().await.map_err(db)?;
    tracing::info!(
        activity_intervals_deleted = report.activity_intervals + report.derived_intervals,
        derived_intervals_deleted = report.derived_intervals,
        partitions_dropped = report.partitions_dropped,
        sessions_deleted = report.sessions,
        consumed_deleted = report.consumed,
        beacon_batches_deleted = report.beacon_batches,
        client_event_claims_deleted = report.client_event_claims,
        activity_sessions_deleted = report.activity_sessions,
        retention_days = settings.raw_retention_days,
        "prune_complete"
    );
    Ok(report)
}

async fn delete_older(tx: &mut Tx, sql: &'static str, days: i32) -> Result<u64, JobError> {
    Ok(sqlx::query(sql)
        .bind(days)
        .execute(tx.conn())
        .await
        .map_err(db)?
        .rows_affected())
}

async fn wait_for(shutdown: &mut watch::Receiver<bool>, duration: Duration) -> bool {
    tokio::select! {
        () = tokio::time::sleep(duration) => false,
        _ = shutdown.changed() => *shutdown.borrow(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_partitions_are_recognised_for_dropping() {
        assert_eq!(
            partition_day("activity_events_20261120"),
            NaiveDate::from_ymd_opt(2026, 11, 20)
        );
        for foreign in [
            "activity_events_copy",
            "activity_events_2026112",
            "activity_events_202611201",
            "activity_events_20261320",
            "other_20261120",
            "activity_events_",
            "activity_events_2026-11-20",
        ] {
            assert_eq!(
                partition_day(foreign),
                None,
                "{foreign} must never be dropped"
            );
        }
    }

    #[test]
    fn the_mirror_actions_are_bound_sorted() {
        assert_eq!(mirror_actions(), ["file.downloaded", "file.opened"]);
    }

    #[test]
    fn advisory_lock_keys_are_distinct_and_fit_a_bigint() {
        assert_ne!(SWEEP_LOCK, ROLL_LOCK);
        assert_eq!(SWEEP_LOCK, 0x7E1E_5E55);
        assert_eq!(ROLL_LOCK, 0x801B_0110);
    }
}
