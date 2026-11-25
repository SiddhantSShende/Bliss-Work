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

pub const PURGE_TABLES: [&str; 9] = [
    "task_assignees",
    "task_channels",
    "tasks",
    "task_schedules",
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
        assert_eq!(PURGE_TABLES.last(), Some(&"org_keys"));
        assert!(
            !PURGE_TABLES.contains(&"consumed_events"),
            "it has no org_id column"
        );
    }
}
