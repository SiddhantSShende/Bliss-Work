//! Drop every trace of a deleted organization from telemetrydb. Port of `org_purge.py` (and the shared
//! `org_purge_tables` loop). Driven by `org.deleted` from auth-svc.
//!
//! By the time this runs the org's encryption key is already destroyed, so any `*_enc` column is unreadable
//! ciphertext: this removes the rows themselves (ids, timestamps and counts a crypto-shred cannot touch).
//! `activity_sessions` holds `app_name`/`domain` in the CLEAR, so this DELETE is the only thing that ever
//! removes them. `activity_events` is day-partitioned, so its DELETE is a parent-table one, slower than the
//! retention prune's partition drop but correct for an arbitrary org spanning arbitrary days.
//!
//! IDEMPOTENT and it must stay that way: the event can be redelivered after a consumer-group rebalance, and
//! running these deletes over an org that is already gone is a no-op. All deletes happen in ONE transaction,
//! under the cross-org system scope (the org is one we were TOLD about, so there is no request org).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::BTreeMap;

use bliss_db::Db;
use bliss_db::system::SystemPurpose;
use uuid::Uuid;

use crate::api::TelemetryCryptor;

/// Ordered so nothing is deleted while something else still references it; `org_keys` LAST (once it is gone
/// the org's encrypted columns are unreadable, so deleting it earlier would only make a partial failure
/// harder to reason about).
pub const PURGE_TABLES: [&str; 15] = [
    "activity_events",
    "activity_sessions",
    "user_sessions",
    "activity_daily",
    "app_usage_daily",
    "site_usage_daily",
    "ingest_tokens",
    "beacon_batches",
    "client_event_claims",
    "activity_intervals",
    // Added after the 2026-12 deletion audit: three org-scoped tables (migration 0014) that no foreign key cascades to.
    "activity_devices",
    "activity_ingest_counters",
    "meeting_stints",
    "org_tracking_settings",
    "org_keys",
];

#[derive(Debug, thiserror::Error)]
#[error("org purge failed: {0}")]
pub struct PurgeError(pub String);

/// Delete the org's rows from every table, then drop this process's cached plaintext DEK (or the org stays
/// decryptable from memory until the cache TTL despite the crypto-shred). Returns rows deleted per table.
pub async fn purge_org(
    db: &Db,
    cryptor: &TelemetryCryptor,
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
    fn the_key_table_goes_last_and_every_table_is_listed_once() {
        assert_eq!(PURGE_TABLES.last(), Some(&"org_keys"));
        let mut sorted = PURGE_TABLES.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), PURGE_TABLES.len());
        for table in [
            "activity_events",
            "client_event_claims",
            "beacon_batches",
            "activity_intervals",
            "activity_devices",
            "activity_ingest_counters",
            "meeting_stints",
        ] {
            assert!(PURGE_TABLES.contains(&table), "{table}");
        }
    }
}
