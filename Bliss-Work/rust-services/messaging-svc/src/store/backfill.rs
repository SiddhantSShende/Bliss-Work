//! `cmd/backfill-threads` data access: the three one-shot stages that give pre-thread conversations a thread, stamp
//! `messages.thread_id` / `is_thread_root`, and seed the unified inbox's THREAD rows.
//!
//! DIFFERENCE (security, see the migration doc): the Go tool predates column encryption (migration 0006). It reads the
//! plaintext `messages.body` / `threads.subject_preview` (a NULL there is a scan error in Go) and writes plaintext
//! `threads.subject_preview` / `inbox_items.preview`. This port reads through `body_enc` / `subject_preview_enc` (falling back
//! to the plaintext column when that is all a legacy row has) and ALWAYS writes `*_enc`, so it never re-introduces
//! plaintext previews. Previews use the shared `truncate_preview` (cuts at the envelope sentinel and on a rune boundary).
//!
//! STATUS: written without a compiler; never compiled or executed.

use sqlx::Row;
use uuid::Uuid;

use super::{Store, truncate_preview};
use crate::apierror::StoreError;
use crate::crypto_boundary;

#[derive(Debug, Clone)]
pub struct LegacyConversation {
    pub id: Uuid,
    pub org: Uuid,
    pub low: Uuid,
    pub high: Uuid,
}

#[derive(Debug, Clone)]
pub struct InboxSeedJob {
    pub thread: Uuid,
    pub org: Uuid,
    pub sender: Uuid,
    pub recipient: Uuid,
    pub preview: String,
    /// `to_char` UTC microsecond text of `COALESCE(t.last_event_at, c.last_msg_at)`.
    pub last_at: String,
}

impl Store {
    /// Stage 1 input: conversations that have messages but no thread.
    pub async fn legacy_conversations_without_threads(
        &self,
    ) -> Result<Vec<LegacyConversation>, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let rows = sqlx::query(
            "SELECT c.id, c.org_id, c.user_low, c.user_high FROM conversations c \
              WHERE NOT EXISTS (SELECT 1 FROM threads t WHERE t.conversation_id = c.id) \
                AND EXISTS (SELECT 1 FROM messages m WHERE m.conversation_id = c.id)",
        )
        .fetch_all(tx.conn())
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(LegacyConversation {
                id: row.try_get("id")?,
                org: row.try_get("org_id")?,
                low: row.try_get("user_low")?,
                high: row.try_get("user_high")?,
            });
        }
        tx.commit().await?;
        Ok(out)
    }

    /// Stage 1 per conversation: the conversation's first message becomes the thread root; both parties become members.
    /// Idempotent (`ON CONFLICT DO NOTHING`).
    pub async fn seed_thread_for_conversation(
        &self,
        conversation: &LegacyConversation,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_bypass().await?;
        let root = sqlx::query("SELECT id, body, body_enc, sender_id FROM messages WHERE conversation_id = $1 ORDER BY seq ASC LIMIT 1")
            .bind(conversation.id)
            .fetch_one(tx.conn())
            .await
            .map_err(|error| StoreError::Internal(format!("lookup root for conv {}: {error}", conversation.id)))?;
        let root_id: Uuid = root.try_get("id")?;
        let root_sender: Uuid = root.try_get("sender_id")?;
        let enc: Option<Vec<u8>> = root.try_get("body_enc")?;
        let plain: Option<String> = root.try_get("body")?;
        let body = crypto_boundary::decrypt_column(
            &self.cryptor,
            &mut tx,
            &conversation.org.to_string(),
            enc.as_deref(),
            plain,
        )
        .await?;
        let recipient = if root_sender == conversation.high {
            conversation.low
        } else {
            conversation.high
        };
        let preview_enc = crypto_boundary::encrypt(
            &self.cryptor,
            &mut tx,
            &conversation.org.to_string(),
            &truncate_preview(&body),
        )
        .await?;
        sqlx::query(
            "INSERT INTO threads (id, org_id, conversation_id, root_message_id, sender_id, recipient_id, \
                subject_preview, subject_preview_enc, last_event_at, last_message_seq) \
             VALUES ($1, $2, $3, $4, $5, $6, NULL, $7, \
                (SELECT max(created_at) FROM messages WHERE conversation_id = $3), \
                (SELECT max(seq) FROM messages WHERE conversation_id = $3)) \
             ON CONFLICT (conversation_id, root_message_id) DO NOTHING",
        )
        .bind(Uuid::now_v7())
        .bind(conversation.org)
        .bind(conversation.id)
        .bind(root_id)
        .bind(root_sender)
        .bind(recipient)
        .bind(&preview_enc)
        .execute(tx.conn())
        .await?;
        // Go inserts `thread_members` against the id it just generated; on a conflicting (already seeded) thread that id
        // does not exist, so the member rows must target the thread that actually holds this root.
        let thread: Uuid = sqlx::query_scalar(
            "SELECT id FROM threads WHERE conversation_id = $1 AND root_message_id = $2",
        )
        .bind(conversation.id)
        .bind(root_id)
        .fetch_one(tx.conn())
        .await?;
        for user in [conversation.low, conversation.high] {
            sqlx::query(
                "INSERT INTO thread_members (thread_id, user_id, org_id) VALUES ($1, $2, $3) \
                 ON CONFLICT (thread_id, user_id) DO NOTHING",
            )
            .bind(thread)
            .bind(user)
            .bind(conversation.org)
            .execute(tx.conn())
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Stage 2: stamp one batch of messages that still have no `thread_id`; returns the rows updated (0 = done).
    pub async fn backfill_message_thread_columns(&self, batch: i64) -> Result<u64, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let updated = sqlx::query(
            "WITH batch AS ( \
                SELECT m.id, t.id AS thread_id, t.root_message_id FROM messages m \
                  JOIN threads t ON t.conversation_id = m.conversation_id WHERE m.thread_id IS NULL LIMIT $1) \
             UPDATE messages m SET thread_id = b.thread_id, is_thread_root = (m.id = b.root_message_id) \
               FROM batch b WHERE m.id = b.id",
        )
        .bind(batch)
        .execute(tx.conn())
        .await?
        .rows_affected();
        tx.commit().await?;
        Ok(updated)
    }

    /// Stage 3 input: threads active within the lookback window, previews decrypted.
    pub async fn inbox_seed_jobs(
        &self,
        lookback_days: i64,
    ) -> Result<Vec<InboxSeedJob>, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let rows = sqlx::query(
            "SELECT t.id, t.org_id, t.sender_id, t.recipient_id, t.subject_preview, t.subject_preview_enc, \
                    to_char(COALESCE(t.last_event_at, c.last_msg_at) AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS effective_at \
               FROM threads t JOIN conversations c ON c.id = t.conversation_id \
              WHERE COALESCE(t.last_event_at, c.last_msg_at) >= now() - make_interval(days => $1::int)",
        )
        .bind(lookback_days as i32)
        .fetch_all(tx.conn())
        .await?;
        let mut jobs = Vec::with_capacity(rows.len());
        for row in rows {
            let org: Uuid = row.try_get("org_id")?;
            let enc: Option<Vec<u8>> = row.try_get("subject_preview_enc")?;
            let plain: Option<String> = row.try_get("subject_preview")?;
            let preview = crypto_boundary::decrypt_column(
                &self.cryptor,
                &mut tx,
                &org.to_string(),
                enc.as_deref(),
                plain,
            )
            .await?;
            jobs.push(InboxSeedJob {
                thread: row.try_get("id")?,
                org,
                sender: row.try_get("sender_id")?,
                recipient: row.try_get("recipient_id")?,
                preview,
                last_at: row.try_get("effective_at")?,
            });
        }
        tx.commit().await?;
        Ok(jobs)
    }

    /// Stage 3 per thread: one THREAD inbox row per party (unread = messages from the other side after the member's read
    /// cursor); an existing row keeps the larger `last_event_at` / `unread_count` and takes the new preview.
    pub async fn seed_inbox_for_thread(&self, job: &InboxSeedJob) -> Result<(), StoreError> {
        let mut tx = self.begin_bypass().await?;
        for (owner, peer) in [(job.sender, job.recipient), (job.recipient, job.sender)] {
            let last_read: Option<i64> = sqlx::query_scalar("SELECT COALESCE(last_read_seq, 0) FROM thread_members WHERE thread_id = $1 AND user_id = $2")
                .bind(job.thread)
                .bind(owner)
                .fetch_optional(tx.conn())
                .await?;
            let unread: i64 = sqlx::query_scalar("SELECT count(*) FROM messages WHERE thread_id = $1 AND sender_id <> $2 AND seq > $3")
                .bind(job.thread)
                .bind(owner)
                .bind(last_read.unwrap_or(0))
                .fetch_one(tx.conn())
                .await?;
            let preview_enc = crypto_boundary::encrypt(
                &self.cryptor,
                &mut tx,
                &job.org.to_string(),
                &job.preview,
            )
            .await?;
            sqlx::query(
                "INSERT INTO inbox_items (org_id, owner_user_id, item_kind, ref_id, peer_user_id, preview, preview_enc, \
                    last_event_at, unread_count, status_badge, hidden_for_owner, deleted_for_owner, updated_at) \
                 VALUES ($1, $2, 'THREAD', $3, $4, NULL, $5, $6::text::timestamptz, $7, NULL, false, false, now()) \
                 ON CONFLICT (owner_user_id, item_kind, ref_id) DO UPDATE SET \
                    last_event_at = GREATEST(inbox_items.last_event_at, EXCLUDED.last_event_at), \
                    unread_count  = GREATEST(inbox_items.unread_count, EXCLUDED.unread_count), \
                    preview       = NULL, preview_enc = EXCLUDED.preview_enc, updated_at = now()",
            )
            .bind(job.org)
            .bind(owner)
            .bind(job.thread)
            .bind(peer)
            .bind(&preview_enc)
            .bind(&job.last_at)
            .bind(unread)
            .execute(tx.conn())
            .await
            .map_err(|error| StoreError::Internal(format!("seed inbox_items thread {} owner {owner}: {error}", job.thread)))?;
        }
        tx.commit().await?;
        Ok(())
    }
}
