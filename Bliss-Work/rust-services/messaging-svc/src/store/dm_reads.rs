//! One-to-one reads and receipts: ports of `conversations.go` (`ListConversations`, `Block`, `Unblock`),
//! `receipts.go` (`MarkRead`, `ListMessages`) and `threads.go` (`messageColumns`, `scanRawMessage`).
//!
//! DIFFERENCE: bodies are decrypted inside the read transaction (Go warms the DEK versions, releases the connection and
//! decrypts afterwards). Results are intended to be identical.
//!
//! NOT ported here: `clear`, delete-for-everyone, hide/dismiss, reactions, stars, `unread-counts`, thread reads.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use serde::Serialize;
use sqlx::Row;
use sqlx::postgres::PgRow;
use uuid::Uuid;

use super::dm::conversation_members;
use super::users::require_same_org_user;
use super::{KIND_TEXT, Store, ordered_pair, retry};
use crate::apierror::StoreError;
use crate::crypto_boundary;
use crate::events::{
    ConversationBlocked, ConversationUnblocked, MessageRead, TYPE_CONVERSATION_BLOCKED,
    TYPE_CONVERSATION_UNBLOCKED, TYPE_MESSAGE_READ,
};
use crate::outbox::{insert_outbox, now_iso};

pub const DEFAULT_MESSAGE_PAGE: i64 = 50;
pub const MAX_MESSAGE_PAGE: i64 = 100;

/// `ts` as the Go layout `2006-01-02T15:04:05.000Z`, formatted by PostgreSQL (no date-time crate, D-C1).
fn iso(column: &str) -> String {
    format!("to_char({column} AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')")
}

/// `clampMessagePage`.
pub fn clamp_message_page(limit: i64) -> i64 {
    if limit <= 0 {
        DEFAULT_MESSAGE_PAGE
    } else {
        limit.min(MAX_MESSAGE_PAGE)
    }
}

/// `beforeSeqOrNewest`: a non-positive cursor means "newest".
pub fn before_seq_or_newest(before_seq: i64) -> i64 {
    if before_seq <= 0 {
        (1i64 << 62) - 1
    } else {
        before_seq
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// `MessageDTO` (field order and omit rules of `store.go`).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MessageDto {
    pub id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[serde(rename = "conversationId")]
    pub conversation_id: String,
    #[serde(rename = "threadId", skip_serializing_if = "String::is_empty")]
    pub thread_id: String,
    #[serde(rename = "parentMessageId", skip_serializing_if = "Option::is_none")]
    pub parent_message_id: Option<String>,
    #[serde(rename = "isThreadRoot", skip_serializing_if = "is_false")]
    pub is_thread_root: bool,
    pub seq: i64,
    #[serde(rename = "senderId")]
    pub sender_id: String,
    pub body: String,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(rename = "dismissedBySender", skip_serializing_if = "is_false")]
    pub dismissed_by_sender: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub status: String,
    #[serde(rename = "replyToId", skip_serializing_if = "String::is_empty")]
    pub reply_to_id: String,
    #[serde(rename = "deletedForAll", skip_serializing_if = "is_false")]
    pub deleted_for_all: bool,
    #[serde(rename = "isForward", skip_serializing_if = "is_false")]
    pub is_forward: bool,
    #[serde(rename = "forwardPlatform", skip_serializing_if = "String::is_empty")]
    pub forward_platform: String,
    #[serde(rename = "taskId", skip_serializing_if = "String::is_empty")]
    pub task_id: String,
}

/// `messageColumns` + `messageDeliveryJoin` (the 1:1 recipient owns the single `message_delivery` row).
pub(super) fn message_select() -> String {
    format!(
        "SELECT m.id, m.conversation_id, m.thread_id, m.parent_message_id, m.is_thread_root, m.seq, m.sender_id, \
                m.body, m.body_enc, {created} AS created, (m.sender_dismissed_at IS NOT NULL) AS dismissed, m.kind, \
                m.reply_to_id, (m.deleted_for_all_at IS NOT NULL) AS deleted, m.is_forward, m.forward_platform, m.task_id, \
                CASE WHEN md.read_at IS NOT NULL THEN 'SEEN' WHEN md.delivered_at IS NOT NULL THEN 'DELIVERED' ELSE 'SENT' END AS status \
           FROM messages m LEFT JOIN message_delivery md ON md.message_id = m.id AND md.recipient_id <> m.sender_id",
        created = iso("m.created_at")
    )
}

/// `scanRawMessage` + `decryptMessageCached`: a tombstone keeps its row but never its body.
pub(super) async fn read_message(
    store: &Store,
    tx: &mut Tx,
    org: Uuid,
    row: &PgRow,
) -> Result<MessageDto, StoreError> {
    let deleted: bool = row.try_get("deleted")?;
    let body = if deleted {
        String::new()
    } else {
        let enc: Option<Vec<u8>> = row.try_get("body_enc")?;
        let plain: Option<String> = row.try_get("body")?;
        crypto_boundary::decrypt_column(&store.cryptor, tx, &org.to_string(), enc.as_deref(), plain)
            .await?
    };
    let kind: String = row.try_get("kind")?;
    let text = |name: &str| -> Result<String, StoreError> {
        Ok(row
            .try_get::<Option<Uuid>, _>(name)?
            .map(|id| id.to_string())
            .unwrap_or_default())
    };
    Ok(MessageDto {
        id: row.try_get::<Uuid, _>("id")?.to_string(),
        kind: if kind == KIND_TEXT {
            String::new()
        } else {
            kind
        },
        conversation_id: row.try_get::<Uuid, _>("conversation_id")?.to_string(),
        thread_id: text("thread_id")?,
        parent_message_id: row
            .try_get::<Option<Uuid>, _>("parent_message_id")?
            .map(|id| id.to_string()),
        is_thread_root: row.try_get("is_thread_root")?,
        seq: row.try_get("seq")?,
        sender_id: row.try_get::<Uuid, _>("sender_id")?.to_string(),
        body,
        created_at: row.try_get("created")?,
        dismissed_by_sender: row.try_get("dismissed")?,
        status: row.try_get("status")?,
        reply_to_id: text("reply_to_id")?,
        deleted_for_all: deleted,
        is_forward: row.try_get("is_forward")?,
        forward_platform: row
            .try_get::<Option<String>, _>("forward_platform")?
            .unwrap_or_default(),
        task_id: text("task_id")?,
    })
}

/// `ConversationDTO`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ConversationDto {
    pub id: String,
    #[serde(rename = "peerId")]
    pub peer_id: String,
    #[serde(rename = "peerUsername")]
    pub peer_username: String,
    #[serde(rename = "peerDisplayName", skip_serializing_if = "String::is_empty")]
    pub peer_display_name: String,
    #[serde(rename = "lastMessage")]
    pub last_message: Option<String>,
    #[serde(rename = "lastMessageAt")]
    pub last_message_at: Option<String>,
    #[serde(
        rename = "lastMessageSenderId",
        skip_serializing_if = "String::is_empty"
    )]
    pub last_message_sender_id: String,
    pub cleared: bool,
    pub unread: i64,
    #[serde(rename = "blockedByMe")]
    pub blocked_by_me: bool,
    #[serde(rename = "blockedByPeer")]
    pub blocked_by_peer: bool,
}

impl Store {
    /// `ListConversations`: the caller's visible conversations, newest first, with peer names, the newest message the
    /// caller can still see as the preview, unread count and both block directions.
    pub async fn list_conversations(
        &self,
        org: Uuid,
        caller: Uuid,
    ) -> Result<Vec<ConversationDto>, StoreError> {
        let mut tx = self.begin_org(org).await?;
        let sql = format!(
            "SELECT c.id, \
                    CASE WHEN c.user_low = $2 THEN c.user_high ELSE c.user_low END AS peer_id, \
                    COALESCE(up.username, '') AS peer_username, COALESCE(up.display_name, '') AS peer_display_name, \
                    lm.body, lm.body_enc, {last_at} AS last_at, \
                    (lm.body IS NULL AND lm.body_enc IS NULL AND c.last_msg_at IS NOT NULL) AS cleared, \
                    COALESCE((SELECT count(*) FROM messages m2 WHERE m2.conversation_id = c.id AND m2.sender_id <> $2 \
                               AND m2.seq > cm.last_read_seq \
                               AND NOT EXISTS (SELECT 1 FROM message_hides h WHERE h.message_id = m2.id AND h.user_id = $2)), 0) AS unread, \
                    COALESCE(cm.blocked, false) AS blocked_by_me, COALESCE(pm.blocked, false) AS blocked_by_peer, \
                    lm.sender_id AS last_sender \
               FROM conversations c \
               JOIN conversation_members cm ON cm.conversation_id = c.id AND cm.user_id = $2 \
               LEFT JOIN conversation_members pm ON pm.conversation_id = c.id \
                    AND pm.user_id = (CASE WHEN c.user_low = $2 THEN c.user_high ELSE c.user_low END) \
               LEFT JOIN LATERAL (SELECT body, body_enc, sender_id FROM messages m \
                                   WHERE m.conversation_id = c.id AND m.deleted_for_all_at IS NULL \
                                     AND NOT EXISTS (SELECT 1 FROM message_hides h WHERE h.message_id = m.id AND h.user_id = $2) \
                                   ORDER BY m.seq DESC LIMIT 1) lm ON true \
               LEFT JOIN user_projection up ON up.user_id = (CASE WHEN c.user_low = $2 THEN c.user_high ELSE c.user_low END) \
              WHERE c.org_id = $1 AND cm.visible = true \
              ORDER BY c.last_msg_at DESC NULLS LAST",
            last_at = iso("c.last_msg_at")
        );
        let rows = sqlx::query(&sql)
            .bind(org)
            .bind(caller)
            .fetch_all(tx.conn())
            .await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in &rows {
            let enc: Option<Vec<u8>> = row.try_get("body_enc")?;
            let plain: Option<String> = row.try_get("body")?;
            let last_message = match enc {
                Some(blob) => Some(
                    crypto_boundary::decrypt_column(
                        &self.cryptor,
                        &mut tx,
                        &org.to_string(),
                        Some(blob.as_slice()),
                        None,
                    )
                    .await?,
                ),
                None => plain,
            };
            out.push(ConversationDto {
                id: row.try_get::<Uuid, _>("id")?.to_string(),
                peer_id: row.try_get::<Uuid, _>("peer_id")?.to_string(),
                peer_username: row.try_get("peer_username")?,
                peer_display_name: row.try_get("peer_display_name")?,
                last_message,
                last_message_at: row.try_get("last_at")?,
                last_message_sender_id: row
                    .try_get::<Option<Uuid>, _>("last_sender")?
                    .map(|id| id.to_string())
                    .unwrap_or_default(),
                cleared: row.try_get("cleared")?,
                unread: row.try_get("unread")?,
                blocked_by_me: row.try_get("blocked_by_me")?,
                blocked_by_peer: row.try_get("blocked_by_peer")?,
            });
        }
        tx.commit().await?;
        Ok(out)
    }

    /// `ListMessages`: a page strictly before `before_seq`, oldest first within the page. Hidden-for-me messages and the
    /// caller's own dismissed ones are omitted; `status` is kept only on the caller's own messages.
    pub async fn list_messages(
        &self,
        org: Uuid,
        caller: Uuid,
        conversation: Uuid,
        before_seq: i64,
        limit: i64,
    ) -> Result<Vec<MessageDto>, StoreError> {
        let limit = clamp_message_page(limit);
        let before = before_seq_or_newest(before_seq);
        let mut tx = self.begin_org(org).await?;
        conversation_members(&mut tx, org, conversation, caller).await?;
        let sql = format!(
            "{} WHERE m.conversation_id = $1 AND m.seq < $3 AND (m.sender_id <> $2 OR m.sender_dismissed_at IS NULL) \
               AND NOT EXISTS (SELECT 1 FROM message_hides h WHERE h.message_id = m.id AND h.user_id = $2) \
             ORDER BY m.seq DESC LIMIT $4",
            message_select()
        );
        let rows = sqlx::query(&sql)
            .bind(conversation)
            .bind(caller)
            .bind(before)
            .bind(limit)
            .fetch_all(tx.conn())
            .await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in &rows {
            let mut message = read_message(self, &mut tx, org, row).await?;
            if message.sender_id != caller.to_string() {
                message.status.clear();
            }
            out.push(message);
        }
        out.reverse();
        tx.commit().await?;
        Ok(out)
    }

    /// `MarkRead`: advance the caller's cursor (clamped to the conversation's `seq`), the thread cursors, zero the THREAD
    /// inbox unread, backfill `message_delivery.read_at` for the newly read range and tell the peer (`message.read`).
    pub async fn mark_read(
        &self,
        org: Uuid,
        caller: Uuid,
        conversation: Uuid,
        up_to_seq: i64,
    ) -> Result<(), StoreError> {
        retry(|| async move {
            let mut tx = self.begin_org(org).await?;
            let (low, high, _) = conversation_members(&mut tx, org, conversation, caller).await?;
            let peer = if caller == high { low } else { high };
            let previous: Option<i64> = sqlx::query_scalar(
                "SELECT last_read_seq FROM conversation_members WHERE conversation_id = $1 AND user_id = $2 FOR UPDATE",
            )
            .bind(conversation)
            .bind(caller)
            .fetch_optional(tx.conn())
            .await?;
            let Some(previous) = previous else { return Err(StoreError::Forbidden) };
            let ceiling: Option<i64> = sqlx::query_scalar("SELECT seq_counter FROM conversations WHERE id = $1")
                .bind(conversation)
                .fetch_optional(tx.conn())
                .await?;
            let ceiling = ceiling.ok_or(StoreError::Forbidden)?;
            let up_to = up_to_seq.min(ceiling);
            let previous = previous.min(ceiling);
            sqlx::query(
                "UPDATE conversation_members SET last_read_seq = LEAST(GREATEST(last_read_seq, $3), $4) \
                  WHERE conversation_id = $1 AND user_id = $2",
            )
            .bind(conversation)
            .bind(caller)
            .bind(up_to)
            .bind(ceiling)
            .execute(tx.conn())
            .await?;
            sqlx::query(
                "UPDATE thread_members tm SET last_read_seq = LEAST(GREATEST(tm.last_read_seq, $3), $4) FROM threads t \
                  WHERE tm.thread_id = t.id AND tm.user_id = $2 AND t.conversation_id = $1",
            )
            .bind(conversation)
            .bind(caller)
            .bind(up_to)
            .bind(ceiling)
            .execute(tx.conn())
            .await?;
            sqlx::query(
                "UPDATE inbox_items i SET unread_count = 0, updated_at = now() FROM threads t \
                  WHERE i.owner_user_id = $2 AND i.item_kind = 'THREAD' AND i.ref_id = t.id AND t.conversation_id = $1",
            )
            .bind(conversation)
            .bind(caller)
            .execute(tx.conn())
            .await?;
            sqlx::query(
                "INSERT INTO message_delivery (message_id, recipient_id, delivered_at, read_at) \
                 SELECT m.id, $2, COALESCE(md.delivered_at, now()), now() FROM messages m \
                   LEFT JOIN message_delivery md ON md.message_id = m.id AND md.recipient_id = $2 \
                  WHERE m.conversation_id = $1 AND m.sender_id <> $2 AND m.seq > $4 AND m.seq <= $3 \
                 ON CONFLICT (message_id, recipient_id) DO UPDATE SET \
                    read_at = COALESCE(message_delivery.read_at, EXCLUDED.read_at), \
                    delivered_at = COALESCE(message_delivery.delivered_at, EXCLUDED.delivered_at) \
                  WHERE message_delivery.read_at IS NULL OR message_delivery.delivered_at IS NULL",
            )
            .bind(conversation)
            .bind(caller)
            .bind(up_to)
            .bind(previous)
            .execute(tx.conn())
            .await?;
            let event = MessageRead {
                kind_type: TYPE_MESSAGE_READ.to_owned(),
                event_id: Uuid::now_v7().to_string(),
                org_id: org.to_string(),
                occurred_at: now_iso(),
                conversation_id: conversation.to_string(),
                reader_id: caller.to_string(),
                up_to_seq: up_to,
                recipient_id: peer.to_string(),
                thread_id: None,
            };
            insert_outbox(&mut tx, &conversation.to_string(), &event).await?;
            tx.commit().await?;
            Ok(())
        })
        .await
    }

    /// `Block`: mark the caller's member row blocked (creating the conversation if needed); sends are then refused in
    /// BOTH directions until every member row is unblocked.
    pub async fn block(&self, org: Uuid, caller: Uuid, peer: Uuid) -> Result<(), StoreError> {
        if caller == peer {
            return Err(StoreError::Forbidden);
        }
        let (low, high) = ordered_pair(caller, peer);
        retry(|| async move {
            let mut tx = self.begin_org(org).await?;
            require_same_org_user(&mut tx, org, peer).await?;
            let conversation: Uuid = sqlx::query_scalar(
                "INSERT INTO conversations (id, org_id, user_low, user_high) VALUES ($1, $2, $3, $4) \
                 ON CONFLICT (org_id, user_low, user_high) DO UPDATE SET org_id = EXCLUDED.org_id RETURNING id",
            )
            .bind(Uuid::now_v7())
            .bind(org)
            .bind(low)
            .bind(high)
            .fetch_one(tx.conn())
            .await?;
            sqlx::query(
                "INSERT INTO conversation_members (conversation_id, org_id, user_id, blocked) VALUES ($1, $2, $3, true) \
                 ON CONFLICT (conversation_id, user_id) DO UPDATE SET blocked = true",
            )
            .bind(conversation)
            .bind(org)
            .bind(caller)
            .execute(tx.conn())
            .await?;
            let event = ConversationBlocked {
                kind_type: TYPE_CONVERSATION_BLOCKED.to_owned(),
                event_id: Uuid::now_v7().to_string(),
                org_id: org.to_string(),
                occurred_at: now_iso(),
                conversation_id: conversation.to_string(),
                blocked_by: caller.to_string(),
                members: vec![low.to_string(), high.to_string()],
            };
            insert_outbox(&mut tx, &conversation.to_string(), &event).await?;
            tx.commit().await?;
            Ok(())
        })
        .await
    }

    /// `Unblock`: clear the caller's own block (a no-op when there is no conversation yet).
    pub async fn unblock(&self, org: Uuid, caller: Uuid, peer: Uuid) -> Result<(), StoreError> {
        if caller == peer {
            return Err(StoreError::Forbidden);
        }
        let (low, high) = ordered_pair(caller, peer);
        retry(|| async move {
            let mut tx = self.begin_org(org).await?;
            let conversation: Option<Uuid> =
                sqlx::query_scalar("SELECT id FROM conversations WHERE org_id = $1 AND user_low = $2 AND user_high = $3")
                    .bind(org)
                    .bind(low)
                    .bind(high)
                    .fetch_optional(tx.conn())
                    .await?;
            let Some(conversation) = conversation else {
                tx.commit().await?;
                return Ok(());
            };
            sqlx::query("UPDATE conversation_members SET blocked = false WHERE conversation_id = $1 AND user_id = $2")
                .bind(conversation)
                .bind(caller)
                .execute(tx.conn())
                .await?;
            let event = ConversationUnblocked {
                kind_type: TYPE_CONVERSATION_UNBLOCKED.to_owned(),
                event_id: Uuid::now_v7().to_string(),
                org_id: org.to_string(),
                occurred_at: now_iso(),
                conversation_id: conversation.to_string(),
                unblocked_by: caller.to_string(),
                members: vec![low.to_string(), high.to_string()],
            };
            insert_outbox(&mut tx, &conversation.to_string(), &event).await?;
            tx.commit().await?;
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_clamps_match_go() {
        assert_eq!(clamp_message_page(0), 50);
        assert_eq!(clamp_message_page(-3), 50);
        assert_eq!(clamp_message_page(500), 100);
        assert_eq!(clamp_message_page(7), 7);
        assert_eq!(before_seq_or_newest(0), (1i64 << 62) - 1);
        assert_eq!(before_seq_or_newest(9), 9);
    }

    #[test]
    fn message_dto_omits_defaults_and_keeps_order() {
        let dto = MessageDto {
            id: "i".into(),
            kind: String::new(),
            conversation_id: "c".into(),
            thread_id: "t".into(),
            parent_message_id: None,
            is_thread_root: true,
            seq: 2,
            sender_id: "s".into(),
            body: "b".into(),
            created_at: "x".into(),
            dismissed_by_sender: false,
            status: "SENT".into(),
            reply_to_id: String::new(),
            deleted_for_all: false,
            is_forward: false,
            forward_platform: String::new(),
            task_id: String::new(),
        };
        assert_eq!(
            serde_json::to_string(&dto).unwrap(),
            r#"{"id":"i","conversationId":"c","threadId":"t","isThreadRoot":true,"seq":2,"senderId":"s","body":"b","createdAt":"x","status":"SENT"}"#
        );
    }

    #[test]
    fn conversation_dto_keeps_nulls_for_a_new_conversation() {
        let dto = ConversationDto {
            id: "i".into(),
            peer_id: "p".into(),
            peer_username: "u".into(),
            peer_display_name: String::new(),
            last_message: None,
            last_message_at: None,
            last_message_sender_id: String::new(),
            cleared: false,
            unread: 0,
            blocked_by_me: false,
            blocked_by_peer: false,
        };
        assert_eq!(
            serde_json::to_string(&dto).unwrap(),
            r#"{"id":"i","peerId":"p","peerUsername":"u","lastMessage":null,"lastMessageAt":null,"cleared":false,"unread":0,"blockedByMe":false,"blockedByPeer":false}"#
        );
    }
}
