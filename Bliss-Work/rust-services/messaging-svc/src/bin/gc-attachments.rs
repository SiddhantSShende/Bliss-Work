//! `cmd/gc-attachments`: reclaim disk from chat attachments that were uploaded but never referenced by a sent message.
//!
//! The server cannot tell whether a blob is still reachable (message bodies are encrypted, so references are invisible to it),
//! so uploads EXPIRE by default (`expires_at = now() + MEDIA_UPLOAD_TTL`) and the client clears the expiry with
//! `POST /attachments/{id}/commit` once the message was accepted. This job deletes expired rows in batches and unlinks the
//! blobs no surviving row references. `GC_DRY_RUN=<anything>` only counts; `GC_BATCH_SIZE` (default 500). Exit code 1 on a
//! reap failure (Go behaviour); an unlink failure is counted and logged, not fatal. Only the filesystem backend exists here.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

use bliss_config::Env;
use bliss_db::{Db, DbConfig};
use messaging_svc::config::Config;
use messaging_svc::store::Store;
use messaging_svc::store::purge::remove_blob;
use messaging_svc::{crypto_boundary, slog};
use serde_json::json;

async fn run() -> Result<(), String> {
    let env = Env::from_process();
    let config = Config::from_env(&env).map_err(|error| format!("config load failed: {error}"))?;
    let cryptor = Arc::new(
        crypto_boundary::build(&config.data)
            .map_err(|error| format!("cryptor init failed: {error}"))?,
    );
    let db = Db::connect(&DbConfig::new(
        "messaging-svc-gc",
        config.database_url.clone(),
    ))
    .await
    .map_err(|error| format!("db connect failed: {error}"))?;
    let store = Store::new(db.clone(), cryptor, None);
    let dry_run = env.get("GC_DRY_RUN").is_some_and(|value| !value.is_empty());
    let batch = env
        .get("GC_BATCH_SIZE")
        .and_then(bliss_config::go::atoi)
        .filter(|n| *n > 0)
        .unwrap_or(500);
    let started = Instant::now();
    if dry_run {
        let (rows, bytes) = store
            .count_expired_attachments()
            .await
            .map_err(|error| format!("dry run count failed: {error}"))?;
        slog::info(
            "gc-attachments dry run: nothing deleted",
            &[
                ("would_delete_rows", json!(rows)),
                ("would_reclaim_bytes_upper_bound", json!(bytes)),
                ("duration_ms", json!(started.elapsed().as_millis() as u64)),
            ],
        );
        db.close().await;
        return Ok(());
    }
    let (mut rows, mut unlinked, mut failed) = (0usize, 0usize, 0usize);
    loop {
        let expired = store
            .reap_expired_attachments(batch)
            .await
            .map_err(|error| format!("reap query failed: {error}"))?;
        if expired.is_empty() {
            break;
        }
        rows += expired.len();
        for (org, sha) in &expired {
            match remove_blob(&config.media.root, *org, sha).await {
                Ok(()) => unlinked += 1,
                Err(error) => {
                    failed += 1;
                    slog::warn(
                        "blob unlink failed",
                        &[
                            ("err", json!(error.to_string())),
                            ("org_id", json!(org.to_string())),
                            ("sha256", json!(sha)),
                        ],
                    );
                }
            }
        }
        if (expired.len() as i64) < batch {
            break;
        }
    }
    slog::info(
        "gc-attachments finished",
        &[
            ("rows_deleted", json!(rows)),
            ("blobs_unlinked", json!(unlinked)),
            ("unlink_failures", json!(failed)),
            ("dry_run", json!(dry_run)),
            ("duration_ms", json!(started.elapsed().as_millis() as u64)),
        ],
    );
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
