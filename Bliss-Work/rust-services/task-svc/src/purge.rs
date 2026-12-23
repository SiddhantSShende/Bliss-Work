//! Drop every trace of a deleted organization from taskdb. Port of `services/task-svc/app/org_purge.py` and
//! the shared `org_purge_tables` loop. Driven by `org.deleted` from auth-svc.
//!
//! The org's encryption key is already destroyed by the time this runs, so `title_enc` / `description_enc` /
//! `review_enc` are unreadable ciphertext: this removes the rows themselves (ids, timestamps, counts, which a
//! crypto-shred cannot touch). Reviews are columns ON `task_assignees`, not a table of their own.
//!
//! Children before parents (`task_assignees` references `tasks`); `org_keys` LAST. `consumed_events` is NOT
//! here: it is a global event-id dedup table with NO `org_id` column, and a stale reference to it made every
//! legacy purge raise (undefined column), rolling back the whole transaction and leaving every `org.deleted`
//! permanently unprocessed. There is no Redis or Kafka state to clean in the legacy workflow (the outbox
//! carries no org id and is drained, not purged).
//!
//! IDEMPOTENT: the event can be redelivered after a rebalance, and re-running these deletes over an org that
//! is already gone is a no-op. All deletes happen in ONE transaction under the cross-org system scope (the
//! org is one we were TOLD about, so there is no request org), so a failure rolls the whole purge back and
//! the redelivery repeats it from the start. Only rows with this `org_id` are touched.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::BTreeMap;

use bliss_db::Db;
use bliss_db::system::SystemPurpose;
use uuid::Uuid;

use crate::app::TaskCryptor;

pub const PURGE_TABLES: [&str; 11] = [
    "task_assignees",
    "task_channels",
    // Comments and project/channel links cascade off tasks/projects but are listed explicitly (see purge.py).
    "task_comments",
    "tasks",
    "task_schedules",
    "project_channels",
    "projects",
    "availability_hidden",
    "user_projection",
    "idempotency_keys",
    "org_keys",
];

#[derive(Debug, thiserror::Error)]
#[error("org purge failed: {0}")]
pub struct PurgeError(pub String);

/// Delete the org's rows from every table, then drop this process's cached plaintext DEK (or the org stays
/// decryptable from memory until the cache TTL despite the crypto-shred). Rows deleted per table.
pub async fn purge_org(
    db: &Db,
    cryptor: &TaskCryptor,
    org: Uuid,
) -> Result<BTreeMap<&'static str, u64>, PurgeError> {
    // Tombstone FIRST, in its own committed transaction (migration *_purged_orgs_guard): from here the database
    // refuses every INSERT / UPDATE that would put a row back for this org, so a delayed event, a background job
    // or a stale access token cannot recreate what the deletes below remove. Committed before the deletes so a
    // crash part-way leaves the org guarded AND still to be purged (the redelivered event finishes the job).
    let mut guard = db
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .map_err(|error| PurgeError(error.to_string()))?;
    sqlx::query("INSERT INTO purged_orgs (org_id) VALUES ($1) ON CONFLICT (org_id) DO NOTHING")
        .bind(org)
        .execute(guard.conn())
        .await
        .map_err(|error| PurgeError(error.to_string()))?;
    guard.commit().await.map_err(|error| PurgeError(error.to_string()))?;
    let mut tx = db
        .begin_system(SystemPurpose::CrossOrgWorker)
        .await
        .map_err(|error| PurgeError(error.to_string()))?;
    let mut deleted = BTreeMap::new();
    for table in PURGE_TABLES {
        // A fixed table list (never input), so identifier formatting is safe.
        let result = sqlx::query(&format!("DELETE FROM {table} WHERE org_id = $1"))
            .bind(org)
            .execute(tx.conn())
            .await
            .map_err(|error| PurgeError(format!("{table}: {error}")))?;
        if result.rows_affected() > 0 {
            deleted.insert(table, result.rows_affected());
        }
    }
    // The outbox has no org_id column; the event payload carries it. Published rows are plaintext JSON copies of what
    // the tables above held, and unpublished ones would announce changes to an organization that no longer exists.
    let outbox = sqlx::query("DELETE FROM outbox WHERE payload->>'orgId' = $1")
        .bind(org.to_string())
        .execute(tx.conn())
        .await
        .map_err(|error| PurgeError(format!("outbox: {error}")))?;
    if outbox.rows_affected() > 0 {
        deleted.insert("outbox", outbox.rows_affected());
    }
    tx.commit()
        .await
        .map_err(|error| PurgeError(error.to_string()))?;
    tracing::warn!(org_id = %org, deleted = ?deleted, "org_purged");
    cryptor.purge_org(&org.to_string());
    Ok(deleted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn children_precede_parents_and_the_key_table_is_last() {
        let position = |name: &str| {
            PURGE_TABLES
                .iter()
                .position(|table| *table == name)
                .unwrap()
        };
        assert!(position("task_assignees") < position("tasks"));
        assert!(position("task_channels") < position("tasks"));
        assert!(position("task_comments") < position("tasks"));
        assert!(position("project_channels") < position("projects"));
        assert_eq!(PURGE_TABLES.last(), Some(&"org_keys"));
        assert!(
            !PURGE_TABLES.contains(&"consumed_events"),
            "it has no org_id column"
        );
    }
}
