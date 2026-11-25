//! `cmd/prune-event-tables`: retention for the event-plumbing tables (`outbox` published rows 7 d, `consumed_events` and
//! `consumed_events_inbox_tasks` 30 d, `idempotency_keys` 24 h), batches of 10 000 `FOR UPDATE SKIP LOCKED`, at most 500
//! batches per table, 50 ms pause between batches, 30 min overall limit. `--dry-run` only counts. None of these tables has
//! an `org_id` or RLS policy, so the system scope is used (the legacy tool used a plain pool).
//!
//! Exit code 1 when any table failed (the Go tool's behaviour). Log lines are `prune_done`, `prune_would_delete`,
//! `prune_hit_batch_ceiling` in the Go slog dialect.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::process::ExitCode;
use std::time::Duration;

use bliss_config::Env;
use bliss_db::system::SystemPurpose;
use bliss_db::{Db, DbConfig};
use messaging_svc::config::Config;
use messaging_svc::slog;
use serde_json::json;

const BATCH_SIZE: i64 = 10_000;
const MAX_BATCHES: usize = 500;
const PAUSE: Duration = Duration::from_millis(50);
const OVERALL_LIMIT: Duration = Duration::from_secs(30 * 60);

struct Target {
    name: &'static str,
    predicate: &'static str,
    retention_seconds: i64,
    why: &'static str,
}

const TARGETS: [Target; 4] = [
    Target {
        name: "outbox",
        predicate: "published_at IS NOT NULL AND published_at < now() - $1::text::interval",
        retention_seconds: 7 * 24 * 3600,
        why: "published rows are spent: the event is on the topic, and Kafka's own retention is the replay mechanism from here",
    },
    Target {
        name: "consumed_events",
        predicate: "consumed_at < now() - $1::text::interval",
        retention_seconds: 30 * 24 * 3600,
        why: "past Kafka's retention a redelivery cannot happen, so the row can never match",
    },
    Target {
        name: "consumed_events_inbox_tasks",
        predicate: "consumed_at < now() - $1::text::interval",
        retention_seconds: 30 * 24 * 3600,
        why: "same dedup window, separate consumer group",
    },
    Target {
        name: "idempotency_keys",
        predicate: "created_at < now() - $1::text::interval",
        retention_seconds: 24 * 3600,
        why: "a client retry arrives in seconds; past a day nothing will present the key again",
    },
];

async fn prune(db: &Db, target: &Target, dry_run: bool) -> Result<(), String> {
    let interval = format!("{} seconds", target.retention_seconds);
    let retention = format!("{}s", target.retention_seconds);
    if dry_run {
        let mut tx = db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(|e| e.to_string())?;
        let sql = format!(
            "SELECT count(*) FROM {} WHERE {}",
            target.name, target.predicate
        );
        let rows: i64 = sqlx::query_scalar(&sql)
            .bind(&interval)
            .fetch_one(tx.conn())
            .await
            .map_err(|e| e.to_string())?;
        tx.commit().await.map_err(|e| e.to_string())?;
        slog::info(
            "prune_would_delete",
            &[
                ("table", json!(target.name)),
                ("rows", json!(rows)),
                ("retention", json!(retention)),
                ("why", json!(target.why)),
            ],
        );
        return Ok(());
    }
    let sql = format!(
        "WITH doomed AS (SELECT ctid FROM {t} WHERE {p} LIMIT {b} FOR UPDATE SKIP LOCKED) \
         DELETE FROM {t} t USING doomed d WHERE t.ctid = d.ctid",
        t = target.name,
        p = target.predicate,
        b = BATCH_SIZE
    );
    let mut total = 0i64;
    for _ in 0..MAX_BATCHES {
        let mut tx = db
            .begin_system(SystemPurpose::CrossOrgWorker)
            .await
            .map_err(|e| e.to_string())?;
        let deleted = sqlx::query(&sql)
            .bind(&interval)
            .execute(tx.conn())
            .await
            .map_err(|e| e.to_string())?
            .rows_affected() as i64;
        tx.commit().await.map_err(|e| e.to_string())?;
        total += deleted;
        if deleted < BATCH_SIZE {
            slog::info(
                "prune_done",
                &[
                    ("table", json!(target.name)),
                    ("deleted", json!(total)),
                    ("retention", json!(retention)),
                ],
            );
            return Ok(());
        }
        tokio::time::sleep(PAUSE).await;
    }
    slog::warn(
        "prune_hit_batch_ceiling",
        &[
            ("table", json!(target.name)),
            ("deleted", json!(total)),
            ("max_batches", json!(MAX_BATCHES)),
            (
                "detail",
                json!("rows remain; run again or raise the ceiling — the table is still growing"),
            ),
        ],
    );
    Ok(())
}

async fn run(dry_run: bool) -> Result<bool, String> {
    let config = Config::from_env(&Env::from_process())
        .map_err(|error| format!("config invalid: {error}"))?;
    let db = Db::connect(&DbConfig::new("messaging-svc-prune", config.database_url))
        .await
        .map_err(|error| format!("connect failed: {error}"))?;
    let mut failed = false;
    for target in &TARGETS {
        if let Err(error) = prune(&db, target, dry_run).await {
            slog::error(
                "prune failed",
                &[("table", json!(target.name)), ("err", json!(error))],
            );
            failed = true;
        }
    }
    db.close().await;
    Ok(!failed)
}

fn main() -> ExitCode {
    let dry_run = std::env::args().any(|arg| arg == "--dry-run" || arg == "-dry-run");
    let Ok(runtime) = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    else {
        return ExitCode::FAILURE;
    };
    let outcome =
        runtime.block_on(async { tokio::time::timeout(OVERALL_LIMIT, run(dry_run)).await });
    match outcome {
        Ok(Ok(true)) => ExitCode::SUCCESS,
        Ok(Ok(false)) => ExitCode::FAILURE,
        Ok(Err(error)) => {
            slog::error("prune aborted", &[("err", json!(error))]);
            ExitCode::FAILURE
        }
        Err(_) => {
            slog::error("prune timed out", &[]);
            ExitCode::FAILURE
        }
    }
}
