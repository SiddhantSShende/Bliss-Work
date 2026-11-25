//! Retention for the event-plumbing tables (`app/jobs/prune_event_tables.py`).
//!
//! ```text
//! integrations-svc prune-event-tables [--dry-run]
//! ```
//!
//! Each table is kept for as long as something can still USE it, and not longer:
//!
//! * `outbox`          - PUBLISHED rows only, past the point where replaying could help (7 days).
//!   Unpublished rows are pending work and dead-lettered rows are the only surviving copy of an
//!   event that never reached its consumers: neither is ever touched.
//! * `consumed_events` - the dedup window (30 days); Kafka cannot redeliver past its retention.
//! * `oauth_states`    - an abandoned OAuth flow (closed tab, declined consent) never reaches the
//!   callback; the row carries an ENCRYPTED client-secret snapshot and PKCE verifier, so bound it.
//!   `expires_at` already marks it dead; one day is pure grace.
//!
//! Deletes run in bounded batches (10 000 rows, a commit and a short pause between them, at most
//! 500 batches) so the job competes with live traffic for milliseconds, not a long transaction.

use std::time::Duration;

use bliss_db::Db;
use bliss_db::system::SystemPurpose;

const BATCH_SIZE: i64 = 10_000;
const MAX_BATCHES: usize = 500;
const PAUSE_BETWEEN_BATCHES: Duration = Duration::from_millis(50);
const DAY_SECONDS: i64 = 24 * 60 * 60;

pub struct Target {
    pub table: &'static str,
    /// Orders the doomed rows (oldest first).
    pub order_by: &'static str,
    pub eligibility: &'static str,
    pub retention_seconds: i64,
    pub why: &'static str,
}

pub const TARGETS: [Target; 3] = [
    Target {
        table: "outbox",
        order_by: "published_at",
        eligibility: "published_at IS NOT NULL AND published_at < now() - make_interval(secs => $1)",
        retention_seconds: 7 * DAY_SECONDS,
        why: "published rows are spent; Kafka's own retention is the replay mechanism from here",
    },
    Target {
        table: "consumed_events",
        order_by: "consumed_at",
        eligibility: "consumed_at < now() - make_interval(secs => $1)",
        retention_seconds: 30 * DAY_SECONDS,
        why: "past Kafka's retention a redelivery cannot happen, so the row can never match",
    },
    Target {
        table: "oauth_states",
        order_by: "expires_at",
        eligibility: "expires_at < now() - make_interval(secs => $1)",
        retention_seconds: DAY_SECONDS,
        why: "an abandoned OAuth flow never gets consumed by the callback; expires_at already marks the row dead",
    },
];

/// Run every target; a failing target is reported and does NOT stop the others.
pub async fn run(db: &Db, dry_run: bool) -> Result<(), String> {
    let mut failed = false;
    for target in &TARGETS {
        if let Err(error) = prune_target(db, target, dry_run).await {
            failed = true;
            tracing::error!(table = target.table, error = %error, "prune_failed");
        }
    }
    if failed {
        Err("one or more event-table prune targets failed".to_owned())
    } else {
        Ok(())
    }
}

/// Returns the number of rows deleted (or that WOULD be deleted when `dry_run`).
pub async fn prune_target(db: &Db, target: &Target, dry_run: bool) -> Result<i64, String> {
    let err = |e: &dyn std::fmt::Display| e.to_string();
    if dry_run {
        let mut tx = db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(|e| err(&e))?;
        let count: i64 = sqlx::query_scalar(&format!(
            "SELECT count(*) FROM {} WHERE {}",
            target.table, target.eligibility
        ))
        .bind(target.retention_seconds)
        .fetch_one(tx.conn())
        .await
        .map_err(|e| err(&e))?;
        tx.commit().await.map_err(|e| err(&e))?;
        tracing::info!(
            table = target.table,
            rows = count,
            why = target.why,
            "prune_would_delete"
        );
        return Ok(count);
    }
    // Fixed table/column literals from TARGETS (never input), so identifier formatting is safe.
    let statement = format!(
        "WITH doomed AS (SELECT ctid FROM {t} WHERE {e} ORDER BY {o} LIMIT {b} FOR UPDATE SKIP LOCKED) \
         DELETE FROM {t} AS target USING doomed WHERE target.ctid = doomed.ctid",
        t = target.table,
        e = target.eligibility,
        o = target.order_by,
        b = BATCH_SIZE
    );
    let mut deleted = 0i64;
    for batch in 0..MAX_BATCHES {
        let mut tx = db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(|e| err(&e))?;
        let count = sqlx::query(&statement)
            .bind(target.retention_seconds)
            .execute(tx.conn())
            .await
            .map_err(|e| err(&e))?
            .rows_affected();
        tx.commit().await.map_err(|e| err(&e))?;
        let count = i64::try_from(count).unwrap_or(i64::MAX);
        deleted = deleted.saturating_add(count);
        if count < BATCH_SIZE {
            tracing::info!(table = target.table, deleted, "prune_done");
            return Ok(deleted);
        }
        if batch + 1 < MAX_BATCHES {
            tokio::time::sleep(PAUSE_BETWEEN_BATCHES).await;
        }
    }
    tracing::warn!(
        table = target.table,
        deleted,
        max_batches = MAX_BATCHES,
        "prune_hit_batch_ceiling: rows remain; run again or raise the ceiling"
    );
    Ok(deleted)
}
