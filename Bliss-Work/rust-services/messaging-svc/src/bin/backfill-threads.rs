//! `cmd/backfill-threads`: one-shot, idempotent backfill for the thread/inbox rollout. Stages, in order:
//! 1. `backfillThreadsForLegacyConversations`: a thread (first message = root) and both members for every conversation that has
//!    messages but no thread;
//! 2. `backfillMessageThreadColumns`: stamp `thread_id` / `is_thread_root` on messages still lacking them, `BATCH_SIZE` at a time;
//! 3. `seedInboxItemsForActiveConversations`: THREAD inbox rows for threads active in the last `LOOKBACK_DAYS`.
//!
//! Env: `LOOKBACK_DAYS` (default 90), `BATCH_SIZE` (default 500); a non-positive or non-numeric value keeps the default. A failed
//! stage exits 1.
//!
//! DIFFERENCES: connects through the standard service config (`MESSAGING_DATABASE_URL`, not Go's `DATABASE_URL`), reads
//! and writes previews ENCRYPTED (see `store::backfill`), and each unit of work commits in its own transaction.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::process::ExitCode;
use std::sync::Arc;

use bliss_config::Env;
use bliss_db::{Db, DbConfig};
use messaging_svc::config::Config;
use messaging_svc::store::Store;
use messaging_svc::{crypto_boundary, slog};
use serde_json::json;

const DEFAULT_LOOKBACK_DAYS: i64 = 90;
const DEFAULT_BATCH_SIZE: i64 = 500;

/// `loadCfg`: a positive integer overrides the default, anything else keeps it.
fn positive_or(env: &Env, key: &str, default: i64) -> i64 {
    env.get(key)
        .and_then(bliss_config::go::atoi)
        .filter(|n| *n > 0)
        .unwrap_or(default)
}

async fn run() -> Result<(), String> {
    let env = Env::from_process();
    let config = Config::from_env(&env).map_err(|error| format!("config load failed: {error}"))?;
    let cryptor = Arc::new(
        crypto_boundary::build(&config.data)
            .map_err(|error| format!("cryptor init failed: {error}"))?,
    );
    let db = Db::connect(&DbConfig::new(
        "messaging-svc-backfill",
        config.database_url.clone(),
    ))
    .await
    .map_err(|error| format!("db connect failed: {error}"))?;
    let store = Store::new(db.clone(), cryptor, None);
    let lookback_days = positive_or(&env, "LOOKBACK_DAYS", DEFAULT_LOOKBACK_DAYS);
    let batch_size = positive_or(&env, "BATCH_SIZE", DEFAULT_BATCH_SIZE);
    slog::info(
        "backfill starting",
        &[
            ("lookbackDays", json!(lookback_days)),
            ("batchSize", json!(batch_size)),
        ],
    );

    let stage = |name: &'static str| slog::info("stage start", &[("stage", json!(name))]);
    let stage_failed = |name: &'static str, error: &dyn std::fmt::Display| {
        slog::error(
            "stage failed",
            &[("stage", json!(name)), ("err", json!(error.to_string()))],
        );
        format!("stage {name} failed")
    };

    // Stage 1.
    stage("backfillThreadsForLegacyConversations");
    let work = store
        .legacy_conversations_without_threads()
        .await
        .map_err(|error| stage_failed("backfillThreadsForLegacyConversations", &error))?;
    slog::info(
        "legacy conversations needing thread seed",
        &[("count", json!(work.len()))],
    );
    for (index, conversation) in work.iter().enumerate() {
        store
            .seed_thread_for_conversation(conversation)
            .await
            .map_err(|error| stage_failed("backfillThreadsForLegacyConversations", &error))?;
        if (index + 1) % 200 == 0 {
            slog::info(
                "backfill threads progress",
                &[("done", json!(index + 1)), ("total", json!(work.len()))],
            );
        }
    }
    slog::info(
        "stage done",
        &[("stage", json!("backfillThreadsForLegacyConversations"))],
    );

    // Stage 2.
    stage("backfillMessageThreadColumns");
    loop {
        let updated = store
            .backfill_message_thread_columns(batch_size)
            .await
            .map_err(|error| stage_failed("backfillMessageThreadColumns", &error))?;
        slog::info("backfill messages batch", &[("updated", json!(updated))]);
        if updated == 0 {
            break;
        }
    }
    slog::info(
        "stage done",
        &[("stage", json!("backfillMessageThreadColumns"))],
    );

    // Stage 3.
    stage("seedInboxItemsForActiveConversations");
    let jobs = store
        .inbox_seed_jobs(lookback_days)
        .await
        .map_err(|error| stage_failed("seedInboxItemsForActiveConversations", &error))?;
    slog::info("inbox_items seed jobs", &[("count", json!(jobs.len()))]);
    for (index, job) in jobs.iter().enumerate() {
        store
            .seed_inbox_for_thread(job)
            .await
            .map_err(|error| stage_failed("seedInboxItemsForActiveConversations", &error))?;
        if (index + 1) % 200 == 0 {
            slog::info(
                "seed inbox_items progress",
                &[("done", json!(index + 1)), ("total", json!(jobs.len()))],
            );
        }
    }
    slog::info(
        "stage done",
        &[("stage", json!("seedInboxItemsForActiveConversations"))],
    );
    slog::info("backfill complete", &[]);
    db.close().await;
    Ok(())
}

fn main() -> ExitCode {
    let Ok(runtime) = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    else {
        return ExitCode::FAILURE;
    };
    match runtime.block_on(run()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            slog::error(&error, &[]);
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_positive_or_bad_values_keep_the_default() {
        let env = Env::from_pairs([("LOOKBACK_DAYS", "30"), ("BATCH_SIZE", "0")]);
        assert_eq!(positive_or(&env, "LOOKBACK_DAYS", 90), 30);
        assert_eq!(positive_or(&env, "BATCH_SIZE", 500), 500);
        assert_eq!(positive_or(&env, "MISSING", 7), 7);
    }
}
