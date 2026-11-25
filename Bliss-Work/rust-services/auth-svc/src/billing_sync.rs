//! Subscription lifecycle + AEIV reconciliation worker (`jobs/billing_sync.py`): `auth-svc billing-sync [--check [--max-age-minutes N]]`.
//!
//! Every 15 minutes (systemd timer). One run:
//!
//! 1. takes a database advisory lock (`pg_try_advisory_lock(hashtext('blisswork:billing_sync'))` on a DEDICATED session connection, released when
//!    that connection closes, even on a crash) -- only one run is ever active, however many replicas or manual invocations there are; a second one
//!    exits 0 at once;
//! 2. retries inbox rows stuck in received/failed (back-off respected);
//! 3. pulls the AEIV events feed (`feed::pull_feed`: own checkpoints, persistent late replay); a run that spends a page budget while AEIV still has
//!    pages is `degraded` (`stats.feed.incomplete`) with its progress saved for the next run;
//! 4. `GET /subscriptions/{org}` for organizations that look like they should have renewed;
//! 4. (b) DONATIONS (AEIV-hosted checkout, a separate business process): donations still `pending` after a few minutes are asked of AEIV and each
//!    authoritative snapshot is handed to billing-svc; a donation problem never stops the other steps or the tick;
//! 5. THE LIFECYCLE TICK (`aeiv::tick`): recomputes every organization whose status may have changed and queues the existing notices and
//!    deletion-schedule rows. It never deletes anything: permanent deletion is `purge-orgs`'s business;
//! 6. re-publishes the suspended-organization flags now.
//!
//! AEIV steps 2-4 are skipped, and reported as `aeiv: not_configured`, when BlissWork holds no AEIV credentials. An AEIV that is configured but
//! unreachable IS a failure: the tick still runs, the run is `degraded` and the process exits non-zero.
//!
//! Health check: exit 0 iff a run COMPLETED its tick within `--max-age-minutes` (default 45).
//!
//! Exit codes: 0 ok (or skipped because another run holds the lock), 1 degraded/failed/unhealthy.
//!
//! DIFFERENCES: the `billing_sync_done` log carries the stats as one JSON field (`stats`), not spread keys; `--check` prints the legacy shape with
//! `serde_json` pretty printing (non-ASCII is not `\u`-escaped).
//!
//! STATUS: the pure parts are unit-tested; everything touching PostgreSQL/AEIV/Pushgateway is unverified.

use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use sqlx::Connection;
use sqlx::Row;
use sqlx::postgres::PgConnection;

use crate::aeiv;
use crate::billing_svc;
use crate::clock;
use crate::dbx;
use crate::error::ApiErr;
use crate::feed::{self, FeedError};
use crate::state::AppState;

pub const SNAPSHOT_STATES: [&str; 4] = [
    "PAYMENT_PENDING",
    "PAST_DUE",
    "RENEWAL_DUE",
    "TRIAL_EXPIRED",
];
pub const LOCK_NAME: &str = "blisswork:billing_sync";
pub const RUN_RETENTION_DAYS: i32 = 30;
/// Three missed 15-minute runs.
pub const DEFAULT_MAX_AGE_MINUTES: i64 = 45;
/// In-network address, same as the prod compose file.
pub const PUSHGATEWAY_URL: &str = "http://pushgateway:9091";
/// An old orphan (a deleted organisation) must not alert forever.
pub const EVENTS_ATTENTION_DAYS: i32 = 7;

type Stats = Map<String, Value>;

#[derive(Debug)]
struct SyncError(String);

impl From<ApiErr> for SyncError {
    fn from(e: ApiErr) -> Self {
        Self(format!("ApiErr: {}", e.message))
    }
}

impl From<sqlx::Error> for SyncError {
    fn from(e: sqlx::Error) -> Self {
        Self(format!("sqlx: {e}"))
    }
}

impl From<bliss_db::DbError> for SyncError {
    fn from(e: bliss_db::DbError) -> Self {
        Self(format!("db: {e}"))
    }
}

impl From<FeedError> for SyncError {
    fn from(e: FeedError) -> Self {
        match e {
            FeedError::Db(e) => e.into(),
            FeedError::Aeiv(e) => Self(format!("AeivError: {e}")),
        }
    }
}

async fn start_run(state: &AppState, run_id: &str) -> Result<(), SyncError> {
    let mut tx = dbx::begin_bypass(&state.db).await?;
    // We hold the lock, so any run still 'running' died without finishing.
    sqlx::query("UPDATE billing_sync_runs SET status = 'abandoned', finished_at = now(), error = 'run never finished' WHERE status = 'running'")
        .execute(tx.conn())
        .await?;
    sqlx::query(
        "DELETE FROM billing_sync_runs WHERE started_at < now() - make_interval(days => $1)",
    )
    .bind(RUN_RETENTION_DAYS)
    .execute(tx.conn())
    .await?;
    sqlx::query("INSERT INTO billing_sync_runs (id) VALUES (CAST($1 AS uuid))")
        .bind(run_id)
        .execute(tx.conn())
        .await?;
    tx.commit().await?;
    Ok(())
}

async fn finish_run(
    state: &AppState,
    run_id: &str,
    status: &str,
    stats: &Stats,
    error: Option<&str>,
) -> Result<(), SyncError> {
    let mut tx = dbx::begin_bypass(&state.db).await?;
    sqlx::query(
        "UPDATE billing_sync_runs SET status = $1, finished_at = now(), stats = CAST($2 AS jsonb), error = $3 WHERE id = CAST($4 AS uuid)",
    )
    .bind(status)
    .bind(crate::pyjson::dumps_default(&Value::Object(stats.clone())))
    .bind(error)
    .bind(run_id)
    .execute(tx.conn())
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Event retry, pull, snapshots, donations. Returns the number of failures.
async fn aeiv_steps(state: &AppState, stats: &mut Stats) -> Result<u32, SyncError> {
    let mut failures = 0;
    stats.insert(
        "retried".into(),
        json!(aeiv::process_pending(state, 200).await?),
    );
    if !aeiv::is_configured(state) {
        stats.insert("aeiv".into(), json!("not_configured"));
        // Visible, but not a failure: nothing to reconcile with.
        tracing::warn!("billing_sync_aeiv_not_configured");
        return Ok(failures);
    }
    stats.insert("aeiv".into(), json!("ok"));
    match feed::pull_feed(state).await {
        Ok(f) => {
            stats.insert("pulled".into(), json!(f.applied));
            stats.insert("feed".into(), f.stats());
            if f.incomplete() {
                // A page budget ran out while AEIV still had pages: progress is saved, but this is not "synchronized".
                tracing::warn!(
                    forward_complete = f.forward_complete,
                    replay_complete = f.replay_complete,
                    "billing_sync_feed_incomplete"
                );
                stats.insert("aeiv".into(), json!("feed_incomplete"));
                failures += 1;
            }
        }
        Err(FeedError::Aeiv(e)) => {
            tracing::error!(status = e.status, code = %e.code, "billing_sync_pull_failed");
            stats.insert("pulled".into(), json!(0));
            stats.insert("aeiv".into(), json!("unreachable"));
            failures += 1;
        }
        Err(FeedError::Db(e)) => return Err(e.into()),
    }
    let orgs: Vec<String> = {
        let mut tx = dbx::begin_bypass(&state.db).await?;
        let ids = sqlx::query_scalar(
            "SELECT org_id::text FROM organization_subscriptions WHERE subscription_status = ANY($1) LIMIT 500",
        )
        .bind(SNAPSHOT_STATES.map(str::to_owned).to_vec())
        .fetch_all(tx.conn())
        .await?;
        tx.commit().await?;
        ids
    };
    stats.insert(
        "events_attention".into(),
        json!(events_attention(state).await?),
    );
    stats.insert("snapshots".into(), json!(0));
    let mut snapshots = 0;
    for org in &orgs {
        match aeiv::pull_snapshot(state, org).await {
            Ok(Some(_)) => snapshots += 1,
            Ok(None) => {}
            Err(e) => {
                tracing::error!(org_id = %org, status = e.status, "billing_sync_snapshot_failed");
                stats.insert("aeiv".into(), json!("unreachable"));
                failures += 1;
            }
        }
    }
    stats.insert("snapshots".into(), json!(snapshots));
    failures += donation_steps(state, stats).await?;
    Ok(failures)
}

/// AEIV events of ANY kind (subscription or donation) stored in the last week that a person has to look at: `conflict` (e.g. a second subscription
/// id: AEIV may have charged twice), `orphaned`, or `failed` and still retrying.
async fn events_attention(state: &AppState) -> Result<i64, SyncError> {
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM billing_events WHERE processing_status IN ('conflict', 'orphaned', 'failed') AND received_at > now() - make_interval(days => $1)",
    )
    .bind(EVENTS_ATTENTION_DAYS)
    .fetch_one(tx.conn())
    .await?;
    tx.commit().await?;
    Ok(n)
}

/// Donations (AEIV-hosted checkout) ride the same run: pending ones are re-asked of AEIV and the snapshot goes to billing-svc. Kept apart from the
/// subscription steps so a donation problem cannot stop subscription reconciliation or the lifecycle tick. Returns failures.
///
/// Without BILLING_INTERNAL_BASE/TOKEN donations cannot be started at all (the hand-over answers 503 and the UI says so), so, like "AEIV not
/// configured", that is a reported state and not a failure.
async fn donation_steps(state: &AppState, stats: &mut Stats) -> Result<u32, SyncError> {
    // Visible even when nothing else works: events a person must look at.
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let attention: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM billing_events WHERE event_type LIKE 'donation.%' AND processing_status IN ('conflict', 'orphaned', 'failed')",
    )
    .fetch_one(tx.conn())
    .await?;
    tx.commit().await?;
    stats.insert("donation_events_attention".into(), json!(attention));
    if !billing_svc::is_configured(&state.settings) {
        stats.insert("donations".into(), json!("billing_svc_not_configured"));
        tracing::warn!("billing_sync_billing_svc_not_configured");
        return Ok(0);
    }
    let result = feed::reconcile_donations(state).await;
    let failures = failures_of_donations(&result);
    stats.insert("donations".into(), Value::Object(result));
    Ok(failures)
}

/// `int(result["errors"]) + int(result["unapplied"] > 0)`.
pub fn failures_of_donations(result: &Map<String, Value>) -> u32 {
    let n = |k: &str| result.get(k).and_then(Value::as_u64).unwrap_or(0);
    u32::try_from(n("errors")).unwrap_or(u32::MAX) + u32::from(n("unapplied") > 0)
}

/// The work of one run. Returns `(status, failures)`; errors only if the tick itself failed.
async fn execute(state: &AppState, stats: &mut Stats) -> Result<(&'static str, u32), SyncError> {
    let mut failures = aeiv_steps(state, stats).await?;
    // Per-organization transactions; one bad org does not stop the rest.
    let tick = aeiv::tick(state, 1000).await?;
    stats.extend(tick.counts());
    failures += u32::try_from(tick.errors).unwrap_or(u32::MAX);
    // Propagate suspensions/restorations now rather than at the next ~20 s reconcile.
    match state.publisher.sync_org_suspensions().await {
        Ok((flagged, cleared)) => {
            stats.insert("flags_set".into(), json!(flagged));
            stats.insert("flags_cleared".into(), json!(cleared));
        }
        Err(e) => {
            tracing::error!(error = %e, "billing_sync_flag_publish_failed");
            failures += 1;
        }
    }
    Ok((if failures > 0 { "degraded" } else { "ok" }, failures))
}

/// The Pushgateway lines for one run (pure, so the names the alert rules rely on are tested).
pub fn metric_lines(stats: &Value, status: &str, duration: f64, now: f64) -> Vec<String> {
    let mut lines = vec![
        format!(
            "blisswork_billing_sync_last_run_timestamp_seconds {}",
            bliss_observability::python_float_repr(now)
        ),
        format!(
            "blisswork_billing_sync_last_run_ok {}",
            i32::from(status == "ok")
        ),
        format!("blisswork_billing_sync_duration_seconds {duration:.3}"),
    ];
    if status == "ok" || status == "degraded" {
        // The tick completed.
        lines.push(format!(
            "blisswork_billing_sync_last_tick_timestamp_seconds {}",
            bliss_observability::python_float_repr(now)
        ));
    }
    for k in [
        "inspected",
        "updated",
        "expirations",
        "suspensions",
        "deletions_scheduled",
        "reactivations",
        "complimentary_protected",
        "errors",
        "events_attention",
    ] {
        if let Some(n) = stats.get(k).and_then(Value::as_i64) {
            lines.push(format!("blisswork_billing_sync_{k} {n}"));
        }
    }
    if let Some(feed) = stats.get("feed").filter(|f| f.is_object()) {
        lines.push(format!(
            "blisswork_billing_sync_feed_incomplete {}",
            i32::from(feed.get("incomplete").is_some_and(bliss_authz::truthy))
        ));
        for k in [
            "pages",
            "late",
            "cursor_resets",
            "forward_pages",
            "replay_pages",
        ] {
            lines.push(format!(
                "blisswork_billing_sync_feed_{k} {}",
                feed.get(k).and_then(Value::as_i64).unwrap_or(0)
            ));
        }
    }
    if let Some(don) = stats.get("donations").filter(|d| d.is_object()) {
        for k in ["checked", "applied", "errors", "unapplied"] {
            lines.push(format!(
                "blisswork_billing_sync_donations_{k} {}",
                don.get(k).and_then(Value::as_i64).unwrap_or(0)
            ));
        }
    }
    if let Some(n) = stats
        .get("donation_events_attention")
        .and_then(Value::as_i64)
    {
        lines.push(format!(
            "blisswork_billing_sync_donation_events_attention {n}"
        ));
    }
    lines
}

/// Best-effort push to the Pushgateway Prometheus already scrapes. Never fails: metrics must not be able to fail a run that did its job.
async fn push_metrics(state: &AppState, stats: &Stats, status: &str, duration: f64) {
    let now = clock::now_micros() as f64 / 1_000_000.0;
    let lines = metric_lines(&Value::Object(stats.clone()), status, duration, now);
    let body = format!("{}\n", lines.join("\n"));
    let sent = state
        .http
        .put(format!(
            "{PUSHGATEWAY_URL}/metrics/job/blisswork_billing_sync"
        ))
        .timeout(Duration::from_secs(3))
        .body(body)
        .send()
        .await;
    if let Err(e) = sent {
        tracing::warn!(error = %e.without_url(), "billing_sync_metrics_push_failed");
    }
}

/// One run; returns the process exit code.
pub async fn run(state: &AppState) -> i32 {
    let run_id = uuid::Uuid::new_v4().hyphenated().to_string();
    let started = Instant::now();
    let started_at = clock::iso_from_micros(clock::now_micros());
    // Session-level lock on its own connection: released when this connection closes, even on a crash; no transaction is held open for the run.
    let mut lock = match PgConnection::connect(&state.settings.auth_database_url).await {
        Ok(c) => c,
        Err(e) => {
            tracing::error!(error = %e, "billing_sync_lock_connection_failed");
            return 1;
        }
    };
    let code = run_locked(state, &mut lock, &run_id, started, &started_at).await;
    // Either we never held it (skipped run) or this releases it; closing the session drops any lock that unlock could not.
    let _ = sqlx::query("SELECT pg_advisory_unlock(hashtext($1)::bigint)")
        .bind(LOCK_NAME)
        .execute(&mut lock)
        .await;
    let _ = lock.close().await;
    code
}

async fn run_locked(
    state: &AppState,
    lock: &mut PgConnection,
    run_id: &str,
    started: Instant,
    started_at: &str,
) -> i32 {
    let got = sqlx::query_scalar::<_, bool>("SELECT pg_try_advisory_lock(hashtext($1)::bigint)")
        .bind(LOCK_NAME)
        .fetch_one(&mut *lock)
        .await;
    match got {
        Ok(true) => {}
        Ok(false) => {
            // The running one is doing the work; this is not an error.
            tracing::warn!(run_id = run_id, "billing_sync_skipped_already_running");
            return 0;
        }
        Err(e) => {
            tracing::error!(error = %e, "billing_sync_lock_failed");
            return 1;
        }
    }
    if let Err(e) = start_run(state, run_id).await {
        tracing::error!(error = %e.0, "billing_sync_start_failed");
        return 1;
    }
    tracing::info!(
        run_id = run_id,
        started_at = started_at,
        "billing_sync_start"
    );
    let mut stats = Stats::new();
    let (status, failures, error) = match execute(state, &mut stats).await {
        Ok((status, failures)) => (status, failures, None),
        Err(e) => {
            // The tick itself failed: record it, exit non-zero.
            tracing::error!(run_id = run_id, error = %e.0.chars().take(120).collect::<String>(), "billing_sync_failed");
            ("failed", 1, Some(e.0.chars().take(300).collect::<String>()))
        }
    };
    let duration = started.elapsed().as_secs_f64();
    stats.insert(
        "duration_seconds".into(),
        json!((duration * 1000.0).round() / 1000.0),
    );
    if let Err(e) = finish_run(state, run_id, status, &stats, error.as_deref()).await {
        tracing::error!(run_id = run_id, error = %e.0, "billing_sync_finish_failed");
        return 1;
    }
    let stats_json = Value::Object(stats.clone()).to_string();
    tracing::info!(
        run_id = run_id,
        status = status,
        failures = failures,
        finished_at = %clock::iso_from_micros(clock::now_micros()),
        stats = %stats_json,
        "billing_sync_done"
    );
    push_metrics(state, &stats, status, duration).await;
    i32::from(failures > 0)
}

/// Exit 0 iff a run COMPLETED its lifecycle tick within `max_age_minutes`. Prints the legacy JSON document.
pub async fn check(db: &bliss_db::Db, max_age_minutes: i64) -> Result<i32, String> {
    let mut tx = db
        .begin_system(bliss_db::system::SystemPurpose::AuthPreContext)
        .await
        .map_err(|e| e.to_string())?;
    let last = sqlx::query(&format!(
        "SELECT id::text AS id, status, {} AS started_at, {} AS finished_at, stats::text AS stats, \
                finished_at >= now() - make_interval(mins => $1::int) AS fresh \
           FROM billing_sync_runs WHERE status IN ('ok','degraded') ORDER BY finished_at DESC LIMIT 1",
        dbx::isoformat("started_at"),
        dbx::isoformat("finished_at")
    ))
    .bind(i32::try_from(max_age_minutes).unwrap_or(i32::MAX))
    .fetch_optional(tx.conn())
    .await
    .map_err(|e| e.to_string())?;
    let latest: Option<String> =
        sqlx::query_scalar("SELECT status FROM billing_sync_runs ORDER BY started_at DESC LIMIT 1")
            .fetch_optional(tx.conn())
            .await
            .map_err(|e| e.to_string())?;
    tx.commit().await.map_err(|e| e.to_string())?;
    let (healthy, last_run) = match &last {
        None => (false, Value::Null),
        Some(r) => {
            let stats: Value =
                serde_json::from_str(&r.try_get::<String, _>("stats").map_err(|e| e.to_string())?)
                    .unwrap_or(Value::Null);
            (
                r.try_get::<Option<bool>, _>("fresh")
                    .map_err(|e| e.to_string())?
                    .unwrap_or(false),
                json!({"id": r.try_get::<String, _>("id").map_err(|e| e.to_string())?,
                       "status": r.try_get::<String, _>("status").map_err(|e| e.to_string())?,
                       "startedAt": r.try_get::<String, _>("started_at").map_err(|e| e.to_string())?,
                       "finishedAt": r.try_get::<String, _>("finished_at").map_err(|e| e.to_string())?,
                       "stats": stats}),
            )
        }
    };
    println!(
        "{}",
        serde_json::to_string_pretty(&check_document(
            healthy,
            max_age_minutes,
            latest.as_deref(),
            last_run
        ))
        .unwrap_or_default()
    );
    Ok(i32::from(!healthy))
}

/// The `--check` output document (legacy key order).
pub fn check_document(
    healthy: bool,
    max_age_minutes: i64,
    latest: Option<&str>,
    last: Value,
) -> Value {
    json!({"healthy": healthy, "maxAgeMinutes": max_age_minutes, "latestRunStatus": latest, "lastCompletedRun": last})
}

/// `billing-sync` arguments: `--check`, `--max-age-minutes N`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Args {
    pub check: bool,
    pub max_age_minutes: i64,
}

pub fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut out = Args {
        check: false,
        max_age_minutes: DEFAULT_MAX_AGE_MINUTES,
    };
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        match a.as_str() {
            "--check" => out.check = true,
            "--dry-run" => {} // accepted by the generic job runner; billing-sync has no dry run
            "--max-age-minutes" => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or("argument --max-age-minutes: expected one argument")?;
                out.max_age_minutes = v
                    .trim()
                    .parse()
                    .map_err(|_| format!("argument --max-age-minutes: invalid int value: {v:?}"))?;
            }
            other => match other.strip_prefix("--max-age-minutes=") {
                Some(v) => {
                    out.max_age_minutes = v.trim().parse().map_err(|_| {
                        format!("argument --max-age-minutes: invalid int value: {v:?}")
                    })?;
                }
                None => return Err(format!("unrecognized arguments: {other}")),
            },
        }
        i += 1;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed_stats() -> Value {
        json!({"pages": 3, "late": 1, "cursor_resets": 2, "forward_pages": 2, "replay_pages": 1, "forward_complete": true,
               "replay_complete": false, "replay_passes_finished": 0, "incomplete": true})
    }

    fn got(lines: &[String]) -> std::collections::BTreeMap<String, String> {
        lines
            .iter()
            .map(|l| {
                let (k, v) = l.split_once(' ').expect("name value");
                (k.to_owned(), v.to_owned())
            })
            .collect()
    }

    #[test]
    fn every_metric_the_alert_rules_use_is_pushed() {
        let stats = json!({"feed": feed_stats(), "events_attention": 4, "donation_events_attention": 1,
                           "donations": {"errors": 0, "unapplied": 0}});
        let g = got(&metric_lines(&stats, "degraded", 1.5, 1000.0));
        assert_eq!(g["blisswork_billing_sync_feed_incomplete"], "1");
        assert_eq!(g["blisswork_billing_sync_feed_cursor_resets"], "2");
        assert_eq!(g["blisswork_billing_sync_feed_late"], "1");
        assert_eq!(g["blisswork_billing_sync_feed_forward_pages"], "2");
        assert_eq!(g["blisswork_billing_sync_feed_replay_pages"], "1");
        assert_eq!(g["blisswork_billing_sync_events_attention"], "4");
        assert_eq!(g["blisswork_billing_sync_last_run_ok"], "0");
        assert_eq!(g["blisswork_billing_sync_donation_events_attention"], "1");
        assert_eq!(g["blisswork_billing_sync_donations_errors"], "0");
        assert_eq!(g["blisswork_billing_sync_duration_seconds"], "1.500");
        assert_eq!(
            g["blisswork_billing_sync_last_run_timestamp_seconds"],
            "1000.0"
        );
        assert!(
            g.contains_key("blisswork_billing_sync_last_tick_timestamp_seconds"),
            "a degraded run still completed its tick"
        );
    }

    #[test]
    fn a_failed_run_pushes_no_tick_and_no_feed_series_when_the_feed_was_not_read() {
        let g = got(&metric_lines(&json!({}), "failed", 0.1, 1.0));
        assert!(!g.contains_key("blisswork_billing_sync_last_tick_timestamp_seconds"));
        assert!(!g.keys().any(|k| k.contains("feed_")));
        assert_eq!(g["blisswork_billing_sync_last_run_ok"], "0");
    }

    #[test]
    fn an_ok_run_pushes_the_tick_counts() {
        let stats = json!({"inspected": 5, "updated": 1, "expirations": 0, "suspensions": 1, "deletions_scheduled": 0,
                           "reactivations": 0, "complimentary_protected": 1, "errors": 0, "held_back": 9, "aeiv": "ok"});
        let g = got(&metric_lines(&stats, "ok", 2.0, 5.0));
        assert_eq!(g["blisswork_billing_sync_last_run_ok"], "1");
        assert_eq!(g["blisswork_billing_sync_suspensions"], "1");
        assert_eq!(g["blisswork_billing_sync_complimentary_protected"], "1");
        assert!(
            !g.contains_key("blisswork_billing_sync_held_back"),
            "only the legacy series are pushed"
        );
        assert!(
            !g.contains_key("blisswork_billing_sync_events_attention"),
            "absent stat, absent series"
        );
    }

    #[test]
    fn donation_failures_count_errors_and_any_unapplied_once() {
        let m = |v: Value| v.as_object().cloned().expect("object");
        assert_eq!(
            failures_of_donations(&m(json!({"errors": 0, "unapplied": 0}))),
            0
        );
        assert_eq!(
            failures_of_donations(&m(json!({"errors": 2, "unapplied": 0}))),
            2
        );
        assert_eq!(
            failures_of_donations(&m(json!({"errors": 0, "unapplied": 5}))),
            1
        );
        assert_eq!(
            failures_of_donations(&m(json!({"errors": 1, "unapplied": 1}))),
            2
        );
    }

    #[test]
    fn the_check_document_has_the_legacy_shape() {
        let doc = check_document(false, 45, None, Value::Null);
        assert_eq!(
            doc.as_object().unwrap().keys().cloned().collect::<Vec<_>>(),
            [
                "healthy",
                "maxAgeMinutes",
                "latestRunStatus",
                "lastCompletedRun"
            ]
        );
        assert_eq!(doc["latestRunStatus"], Value::Null);
        assert_eq!(doc["maxAgeMinutes"], 45);
    }

    #[test]
    fn arguments_parse_like_the_legacy_argparse() {
        let a = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            parse_args(&a(&[])).unwrap(),
            Args {
                check: false,
                max_age_minutes: 45
            }
        );
        assert_eq!(
            parse_args(&a(&["--check", "--max-age-minutes", "180"])).unwrap(),
            Args {
                check: true,
                max_age_minutes: 180
            }
        );
        assert_eq!(
            parse_args(&a(&["--check", "--max-age-minutes=90"]))
                .unwrap()
                .max_age_minutes,
            90
        );
        assert!(parse_args(&a(&["--max-age-minutes"])).is_err());
        assert!(parse_args(&a(&["--max-age-minutes", "soon"])).is_err());
        assert!(parse_args(&a(&["--bogus"])).is_err());
    }

    #[test]
    fn constants_match_legacy() {
        assert_eq!(LOCK_NAME, "blisswork:billing_sync");
        assert_eq!(
            SNAPSHOT_STATES,
            [
                "PAYMENT_PENDING",
                "PAST_DUE",
                "RENEWAL_DUE",
                "TRIAL_EXPIRED"
            ]
        );
        assert_eq!(
            (
                RUN_RETENTION_DAYS,
                DEFAULT_MAX_AGE_MINUTES,
                EVENTS_ATTENTION_DAYS
            ),
            (30, 45, 7)
        );
    }
}
