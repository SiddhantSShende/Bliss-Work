//! `python -m app.jobs.prune_event_tables [--dry-run]` of `services/task-svc/app/jobs/prune_event_tables.py`
//! (shared runner `services/shared/prune_events`): retention for the event-plumbing tables, run as
//! `task-svc prune-event-tables [--dry-run]`.
//!
//! * `outbox`: PUBLISHED rows older than 7 days only (unpublished and dead-lettered rows are never touched);
//! * `consumed_events`: older than 30 days (past Kafka's retention a redelivery cannot match);
//! * `idempotency_keys`: older than 1 day (a client retry arrives in seconds).
//!
//! Batches of 10,000 (`FOR UPDATE SKIP LOCKED`, own transaction each, 50 ms pause), at most 500 batches per
//! run (hitting the ceiling is logged, not silent), a cross-organization system transaction. Exit code
//! non-zero when any target failed.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::time::Duration;

use bliss_db::Db;
use bliss_db::system::SystemPurpose;

const BATCH_SIZE: i64 = 10_000;
const MAX_BATCHES: usize = 500;
const PAUSE_BETWEEN_BATCHES: Duration = Duration::from_millis(50);
const DAY_SECONDS: i64 = 24 * 60 * 60;

struct Target {
    table: &'static str,
    timestamp: &'static str,
    eligibility: &'static str,
    retention_seconds: i64,
    retention_days: i64,
    description: &'static str,
}

const TARGETS: [Target; 3] = [
    Target {
        table: "outbox",
        timestamp: "published_at",
        eligibility: "published_at IS NOT NULL AND published_at < now() - make_interval(secs => $1)",
        retention_seconds: 7 * DAY_SECONDS,
        retention_days: 7,
        description: "published rows are spent; Kafka retention is the replay mechanism",
    },
    Target {
        table: "consumed_events",
        timestamp: "consumed_at",
        eligibility: "consumed_at < now() - make_interval(secs => $1)",
        retention_seconds: 30 * DAY_SECONDS,
        retention_days: 30,
        description: "Kafka retention bounds redelivery after this dedup claim can be removed",
    },
    Target {
        table: "idempotency_keys",
        timestamp: "created_at",
        eligibility: "created_at < now() - make_interval(secs => $1)",
        retention_seconds: DAY_SECONDS,
        retention_days: 1,
        description: "a client retry arrives in seconds; past a day nothing presents the key again",
    },
];

pub async fn run(db: &Db, dry_run: bool) -> Result<(), String> {
    let mut failed = false;
    for target in &TARGETS {
        match prune_target(db, target, dry_run).await {
            Ok(()) => {}
            Err(error) => {
                failed = true;
                tracing::error!(
                    table = target.table,
                    error = %error,
                    "prune_failed"
                );
            }
        }
    }
    if failed {
        Err("one or more event-table prune targets failed".to_owned())
    } else {
        Ok(())
    }
}

async fn prune_target(db: &Db, target: &Target, dry_run: bool) -> Result<(), String> {
    if dry_run {
        let mut tx = db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(|error| error.to_string())?;
        let statement = format!(
            "SELECT count(*) FROM {} WHERE {}",
            target.table, target.eligibility
        );
        let count: i64 = sqlx::query_scalar(&statement)
            .bind(target.retention_seconds)
            .fetch_one(tx.conn())
            .await
            .map_err(|error| error.to_string())?;
        tx.commit().await.map_err(|error| error.to_string())?;
        tracing::info!(
            table = target.table,
            rows = count,
            retention_days = target.retention_days,
            why = target.description,
            "prune_would_delete"
        );
        return Ok(());
    }

    let statement = format!(
        "WITH doomed AS (\
             SELECT ctid FROM {} WHERE {} \
             ORDER BY {} LIMIT {} FOR UPDATE SKIP LOCKED\
         ) \
         DELETE FROM {} AS target USING doomed \
         WHERE target.ctid = doomed.ctid",
        target.table, target.eligibility, target.timestamp, BATCH_SIZE, target.table
    );
    let mut deleted = 0i64;
    for batch in 0..MAX_BATCHES {
        let mut tx = db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(|error| error.to_string())?;
        let count = sqlx::query(&statement)
            .bind(target.retention_seconds)
            .execute(tx.conn())
            .await
            .map_err(|error| error.to_string())?
            .rows_affected();
        tx.commit().await.map_err(|error| error.to_string())?;
        let count = i64::try_from(count).unwrap_or(i64::MAX);
        deleted = deleted.saturating_add(count);
        if count < BATCH_SIZE {
            tracing::info!(
                table = target.table,
                deleted,
                retention_days = target.retention_days,
                "prune_done"
            );
            return Ok(());
        }
        if batch + 1 < MAX_BATCHES {
            tokio::time::sleep(PAUSE_BETWEEN_BATCHES).await;
        }
    }

    tracing::warn!(
        table = target.table,
        deleted,
        max_batches = MAX_BATCHES,
        detail = "rows remain; run again or raise the ceiling",
        "prune_hit_batch_ceiling"
    );
    Ok(())
}
