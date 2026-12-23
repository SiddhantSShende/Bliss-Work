//! Org purge, a port of `internal/store/org_purge.go` (`PurgeOrg`) and the blob removal of the auth consumer
//! (`blob.RemoveOrg`). Driven by `org.deleted` from auth-svc.
//!
//! Deletes run in BATCHES of 2 000 rows (`ctid IN (SELECT ctid ... LIMIT 2000)`), each batch in its own BYPASS
//! transaction so one huge org cannot hold one giant transaction; children before parents and `org_keys` LAST (so a
//! crash mid-purge never leaves ciphertext whose key is already gone but whose rows still exist). Idempotent: a
//! redelivered event re-runs deletes over an org that is partly or fully gone.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::BTreeMap;
use std::path::PathBuf;

use uuid::Uuid;

use super::Store;
use crate::apierror::StoreError;

pub const PURGE_BATCH_SIZE: i64 = 2000;

/// `orgPurgeTables` (migrations 0001-0048), in the legacy order.
pub const ORG_PURGE_TABLES: [&str; 42] = [
    "message_reactions",
    "message_hides",
    "message_stars",
    "message_forwards",
    "messages",
    // External mailboxes (0046/0047_ext_mail*.sql), children first. Local rows only: purging an org never reaches out to a member's
    // mail provider; the credentials in ext_mail_accounts go with the rows (and, last of all, with org_keys). The tables exist (the
    // shared migration runner applies the legacy files) and are empty while EXTMAIL_ENABLED is off.
    "ext_mail_attachments",
    "ext_mail_send_attempts",
    "ext_mail_staged_attachments",
    "ext_mail_audit",
    "ext_mail_oauth_states",
    "ext_mail_outgoing",
    "ext_mail_sync_runs",
    "ext_mail_messages",
    "ext_mail_org_usage",
    "ext_mail_org_state",
    "ext_mail_folders",
    "ext_mail_accounts",
    "mail_recipients",
    "mail_deliveries",
    "mail_messages",
    // Task discussions point at a conversation / channel / thread; listed before them (see org_purge.go).
    "task_discussions",
    "inbox_items",
    "thread_members",
    "threads",
    "conversation_members",
    "conversations",
    "channel_messages",
    "channel_members",
    "channel_member_history",
    "channel_blocks",
    "channels",
    "call_recordings",
    "call_invites",
    "call_screenshares",
    "call_chat_messages",
    "call_notes",
    "calls",
    "call_series",
    "attachments",
    "user_projection",
    // Parked consumer failures: ids, event types and (org-DEK-encrypted) payloads of events for this org.
    "consumer_dead_letters",
    "org_keys",
];

impl Store {
    /// `purgeInBatches`: delete matching rows batch by batch until a short batch. `table` and `where_sql` are fixed
    /// strings from this file (never input), so identifier formatting is safe.
    async fn purge_in_batches(
        &self,
        table: &str,
        where_sql: &str,
        org: Uuid,
    ) -> Result<i64, StoreError> {
        let query = format!(
            "DELETE FROM {table} WHERE ctid IN (SELECT ctid FROM {table} WHERE {where_sql} LIMIT {PURGE_BATCH_SIZE})"
        );
        let mut total = 0i64;
        loop {
            let mut tx = self.begin_bypass().await?;
            let deleted = sqlx::query(&query)
                .bind(org)
                .execute(tx.conn())
                .await?
                .rows_affected() as i64;
            tx.commit().await?;
            total += deleted;
            if deleted < PURGE_BATCH_SIZE {
                return Ok(total);
            }
        }
    }

    /// `PurgeOrg`: rows deleted per table (zero counts omitted). Tables without an `org_id` of their own
    /// (`message_delivery`, the call participant tables) are reached through their parents first.
    pub async fn purge_org(&self, org: Uuid) -> Result<BTreeMap<&'static str, i64>, StoreError> {
        let mut deleted: BTreeMap<&'static str, i64> = BTreeMap::new();
        // Tombstone FIRST, committed on its own (migration 0054_purged_orgs_guard): from here the database refuses
        // every write that would put a row back for this org. See org_purge.go for the reasoning.
        let mut guard = self.begin_bypass().await?;
        sqlx::query("INSERT INTO purged_orgs (org_id) VALUES ($1) ON CONFLICT (org_id) DO NOTHING")
            .bind(org)
            .execute(guard.conn())
            .await?;
        guard.commit().await?;
        let special: [(&'static str, &str); 3] = [
            (
                "message_delivery",
                "message_id IN (SELECT id FROM messages WHERE org_id = $1)",
            ),
            ("call_participant_stints", "org_id = $1 OR call_org_id = $1"),
            (
                "call_participants",
                "org_id = $1 OR call_id IN (SELECT id FROM calls WHERE org_id = $1)",
            ),
        ];
        for (table, where_sql) in special {
            let count = self.purge_in_batches(table, where_sql, org).await?;
            if count > 0 {
                deleted.insert(table, count);
            }
        }
        for table in ORG_PURGE_TABLES {
            let count = self.purge_in_batches(table, "org_id = $1", org).await?;
            if count > 0 {
                deleted.insert(table, count);
            }
        }
        // The outbox has no org_id column; the event payload carries it.
        let mut tx = self.begin_bypass().await?;
        let outbox = sqlx::query("DELETE FROM outbox WHERE payload->>'orgId' = $1")
            .bind(org.to_string())
            .execute(tx.conn())
            .await?
            .rows_affected() as i64;
        tx.commit().await?;
        if outbox > 0 {
            deleted.insert("outbox", outbox);
        }
        Ok(deleted)
    }
}

/// `FSStore.RemoveOrg`: `{MEDIA_ROOT}/blobs/{orgId}` removed recursively; absent is success. The org id is a parsed
/// UUID, so no path component can come from the event.
pub async fn remove_org_blobs(media_root: &str, org: Uuid) -> Result<(), std::io::Error> {
    let dir: PathBuf = [media_root, "blobs", &org.to_string()].iter().collect();
    match tokio::fs::remove_dir_all(&dir).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// `FSStore.Remove`: delete one blob and its derived variants (`{sha}.vN.pdf|json`). Both components are validated
/// (`orgID` a UUID, `sha` 64 lowercase hex) before they become a path.
pub async fn remove_blob(media_root: &str, org: Uuid, sha: &str) -> Result<(), std::io::Error> {
    if sha.len() != 64
        || !sha
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "bad blob key",
        ));
    }
    let dir: PathBuf = [
        media_root,
        "blobs",
        &org.to_string(),
        &sha[0..2],
        &sha[2..4],
    ]
    .iter()
    .collect();
    match tokio::fs::remove_file(dir.join(sha)).await {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut entries = match tokio::fs::read_dir(&dir).await {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    while let Some(entry) = entries.next_entry().await? {
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(variant) = name.strip_prefix(&format!("{sha}."))
            && is_variant(variant)
        {
            let _ = tokio::fs::remove_file(entry.path()).await;
        }
    }
    Ok(())
}

/// `variantRe`: `^v[0-9]{1,3}\.(pdf|json)$`.
pub fn is_variant(name: &str) -> bool {
    let Some(rest) = name.strip_prefix('v') else {
        return false;
    };
    let Some((digits, extension)) = rest.split_once('.') else {
        return false;
    };
    (1..=3).contains(&digits.len())
        && digits.bytes().all(|b| b.is_ascii_digit())
        && matches!(extension, "pdf" | "json")
}

#[cfg(test)]
mod tests {
    #[test]
    fn derived_variant_names() {
        assert!(super::is_variant("v1.pdf") && super::is_variant("v123.json"));
        assert!(
            !super::is_variant("v1234.pdf")
                && !super::is_variant("v1.txt")
                && !super::is_variant("x1.pdf")
        );
    }

    use super::*;

    #[test]
    fn children_precede_parents_and_keys_are_last() {
        let position = |name: &str| {
            ORG_PURGE_TABLES
                .iter()
                .position(|table| *table == name)
                .unwrap()
        };
        assert!(position("messages") < position("conversations"));
        assert!(position("channel_messages") < position("channels"));
        assert!(position("calls") < position("call_series"));
        assert_eq!(ORG_PURGE_TABLES.last(), Some(&"org_keys"));
        assert_eq!(ORG_PURGE_TABLES.len(), 42);
        // External-mail children precede their parents, all precede `messages`' successors, and nothing is listed twice.
        let ext = [
            "ext_mail_attachments",
            "ext_mail_send_attempts",
            "ext_mail_staged_attachments",
            "ext_mail_audit",
            "ext_mail_oauth_states",
            "ext_mail_outgoing",
            "ext_mail_sync_runs",
            "ext_mail_messages",
            "ext_mail_org_usage",
            "ext_mail_org_state",
            "ext_mail_folders",
            "ext_mail_accounts",
        ];
        for pair in ext.windows(2) {
            assert_eq!(position(pair[1]), position(pair[0]) + 1, "legacy order");
        }
        assert!(position("messages") < position("ext_mail_attachments"));
        assert!(position("ext_mail_accounts") < position("mail_recipients"));
        let mut sorted = ORG_PURGE_TABLES.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), ORG_PURGE_TABLES.len());
    }

    #[tokio::test]
    async fn removing_an_absent_org_directory_is_success() {
        let root = std::env::temp_dir().join(format!("bliss-purge-test-{}", Uuid::new_v4()));
        assert!(
            remove_org_blobs(root.to_str().unwrap_or("/nonexistent"), Uuid::new_v4())
                .await
                .is_ok()
        );
    }
}
