//! Retention for the event-plumbing tables, a port of `cmd/prune-event-tables/main.go`
//! (`notification-svc prune-event-tables [--dry-run]`; also reachable as the `prune-event-tables` program
//! name, see `main.rs`, so a scheduler that ran the legacy `/app/prune-event-tables` keeps working).
//!
//! * `outbox`: PUBLISHED rows older than 7 days only. Unpublished rows are pending work and dead-lettered
//!   rows are the only surviving copy of an event that never reached its consumers: never touched.
//! * `consumed_events`: rows older than 30 days (past Kafka's retention a redelivery cannot happen).
//!
//! Deletes in bounded batches (10 000 rows, `ctid` + `FOR UPDATE SKIP LOCKED`), one short transaction each,
//! at most 500 batches per run (hitting the ceiling is reported, never silent), 50 ms pause between batches.
//! A target that fails does not stop the others; any failure makes the run exit non-zero.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::time::Duration;

use bliss_db::Db;
use bliss_db::system::SystemPurpose;
use sqlx::Row;

pub const BATCH_SIZE: i64 = 10_000;
pub const MAX_BATCHES: usize = 500;
pub const PAUSE_BETWEEN_BATCHES: Duration = Duration::from_millis(50);

pub struct Target {
    pub name: &'static str,
    /// Eligibility predicate; `$1` is the retention interval. Fixed text, never input.
    pub predicate: &'static str,
    pub retention: Duration,
    pub why: &'static str,
}

pub fn targets() -> [Target; 2] {
    [
        Target {
            name: "outbox",
            predicate: "published_at IS NOT NULL AND published_at < now() - $1::interval",
            retention: Duration::from_secs(7 * 24 * 3600),
            why: "published rows are spent: the event is on the topic, and Kafka's own retention is the replay mechanism from here",
        },
        Target {
            name: "consumed_events",
            predicate: "consumed_at < now() - $1::interval",
            retention: Duration::from_secs(30 * 24 * 3600),
            why: "past Kafka's retention a redelivery cannot happen, so the row can never match",
        },
    ]
}

pub fn count_sql(t: &Target) -> String {
    format!("SELECT count(*) FROM {} WHERE {}", t.name, t.predicate)
}

pub fn delete_sql(t: &Target) -> String {
    format!(
        "WITH doomed AS (SELECT ctid FROM {name} WHERE {pred} LIMIT {BATCH_SIZE} FOR UPDATE SKIP LOCKED) \
         DELETE FROM {name} t USING doomed d WHERE t.ctid = d.ctid",
        name = t.name,
        pred = t.predicate
    )
}

fn interval(t: &Target) -> String {
    format!("{} seconds", t.retention.as_secs())
}

async fn prune_one(db: &Db, t: &Target, dry_run: bool) -> Result<(), String> {
    let interval = interval(t);
    let err = |e: &dyn std::fmt::Display| e.to_string();
    if dry_run {
        let mut tx = db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(|e| err(&e))?;
        let row = sqlx::query(&count_sql(t))
            .bind(&interval)
            .fetch_one(tx.conn())
            .await
            .map_err(|e| err(&e))?;
        let n: i64 = row.try_get(0).map_err(|e| err(&e))?;
        tx.commit().await.map_err(|e| err(&e))?;
        tracing::info!(
            table = t.name,
            rows = n,
            retention_s = t.retention.as_secs(),
            why = t.why,
            "prune_would_delete"
        );
        return Ok(());
    }
    let sql = delete_sql(t);
    let mut total: u64 = 0;
    for _ in 0..MAX_BATCHES {
        let mut tx = db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(|e| err(&e))?;
        let done = sqlx::query(&sql)
            .bind(&interval)
            .execute(tx.conn())
            .await
            .map_err(|e| err(&e))?;
        tx.commit().await.map_err(|e| err(&e))?;
        let n = done.rows_affected();
        total += n;
        if n < BATCH_SIZE as u64 {
            tracing::info!(
                table = t.name,
                deleted = total,
                retention_s = t.retention.as_secs(),
                "prune_done"
            );
            return Ok(());
        }
        tokio::time::sleep(PAUSE_BETWEEN_BATCHES).await;
    }
    tracing::warn!(
        table = t.name,
        deleted = total,
        max_batches = MAX_BATCHES,
        "prune_hit_batch_ceiling: rows remain; run again or raise the ceiling, the table is still growing"
    );
    Ok(())
}

/// `true` if every target succeeded.
pub async fn run(db: &Db, dry_run: bool) -> bool {
    let mut ok = true;
    for t in &targets() {
        if let Err(error) = prune_one(db, t, dry_run).await {
            tracing::error!(table = t.name, error, "prune failed");
            ok = false;
        }
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_spent_rows_are_eligible() {
        let [outbox, consumed] = targets();
        assert!(outbox.predicate.contains("published_at IS NOT NULL"));
        assert!(!outbox.predicate.contains("dead_lettered"));
        assert_eq!(outbox.retention, Duration::from_secs(604_800));
        assert_eq!(consumed.retention, Duration::from_secs(2_592_000));
        assert!(delete_sql(&outbox).contains("FOR UPDATE SKIP LOCKED"));
        assert!(delete_sql(&outbox).contains("LIMIT 10000"));
        assert_eq!(
            count_sql(&consumed),
            "SELECT count(*) FROM consumed_events WHERE consumed_at < now() - $1::interval"
        );
    }
}
