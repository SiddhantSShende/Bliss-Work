//! Per-message actions on 1:1 conversations and the cross-cutting reads that go with them: ports of
//! `message_actions.go` (`HideMessage`, `ClearConversation`, `DeleteMessageForAll`, `DeleteMessagesForAll`,
//! `SetReaction`, `ReactionsForConversation`), `threads.go` (`DismissMessage`), `message_stars.go` (`SetMessageStar`,
//! `StarredMessageIDs`) and `unread_counts.go` (`UnreadCounts`).
//!
//! Semantics reproduced: "delete for me" (`message_hides`) is one reader's decision and invisible to the other party;
//! "delete for everyone" only stamps `deleted_for_all_at` / `deleted_by` (the row and its `seq` stay so ordering holds),
//! only the author may do it, and the `message.deleted` event carries the conversation roster in `members`; one reaction
//! per user per message (migration 0044); a star on a deleted message is refused but un-starring is always allowed.
//!
//! NOT ported here: star HISTORY (`GET /stars`, `message_stars_history.go`), `ChannelStarredMessages`.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use serde::Serialize;
use sqlx::Row;
use uuid::Uuid;

use super::channels::require_channel_member;
use super::dm_reads::{before_seq_or_newest, clamp_message_page};
use super::{Store, retry};
use crate::apierror::StoreError;
use crate::events::{
    MessageDeleted, MessageDismissed, MessageReaction, TYPE_MESSAGE_DELETED,
    TYPE_MESSAGE_DISMISSED, TYPE_MESSAGE_REACTION,
};
use crate::outbox::{insert_outbox, insert_outbox_batch, now_iso};

pub const CLEAR_BATCH_SIZE: i64 = 2000;
pub const STAR_LIST_CAP: i64 = 200;
#[allow(
    dead_code,
    reason = "documents the literal [1:50] slice in the reactors SQL (Go maxReactorNames)"
)]
const MAX_REACTOR_NAMES: i64 = 50;

/// `ReactionDTO`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ReactionDto {
    #[serde(rename = "messageId")]
    pub message_id: String,
    pub emoji: String,
    pub count: i32,
    pub mine: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reactors: Vec<String>,
}

/// `UnreadCounts`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct UnreadCounts {
    pub conversations: i64,
    pub channels: i64,
    #[serde(rename = "inboxPeers")]
    pub inbox_peers: i64,
}

/// `BulkDeleteResult` (`deleted` / `skipped` are always arrays).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct BulkDeleteResult {
    pub deleted: Vec<String>,
    pub skipped: Vec<String>,
}

async fn conversation_member_ids(tx: &mut Tx, conversation: Uuid) -> Result<Vec<Uuid>, StoreError> {
    Ok(
        sqlx::query_scalar("SELECT user_id FROM conversation_members WHERE conversation_id = $1")
            .bind(conversation)
            .fetch_all(tx.conn())
            .await?,
    )
}

async fn is_conversation_member(
    tx: &mut Tx,
    conversation: Uuid,
    user: Uuid,
) -> Result<bool, StoreError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM conversation_members WHERE conversation_id = $1 AND user_id = $2)",
    )
    .bind(conversation)
    .bind(user)
    .fetch_one(tx.conn())
    .await?)
}

/// The conversation of a message the caller is a member of (`messages JOIN conversation_members`), else `Forbidden`.
async fn member_conversation_of(
    tx: &mut Tx,
    org: Uuid,
    caller: Uuid,
    message: Uuid,
) -> Result<Uuid, StoreError> {
    let found: Option<Uuid> = sqlx::query_scalar(
        "SELECT m.conversation_id FROM messages m \
           JOIN conversation_members cm ON cm.conversation_id = m.conversation_id AND cm.user_id = $2 \
          WHERE m.id = $1 AND m.org_id = $3",
    )
    .bind(message)
    .bind(caller)
    .bind(org)
    .fetch_optional(tx.conn())
    .await?;
    found.ok_or(StoreError::Forbidden)
}

pub(super) const REACTION_COLUMNS: &str = "r.message_id, r.emoji, count(*)::int AS cnt, bool_or(r.user_id = $2) AS mine, \
    (array_agg(COALESCE(NULLIF(up.display_name, ''), up.username, '') ORDER BY r.created_at))[1:50] AS reactors";
pub(super) const REACTION_JOIN: &str = " LEFT JOIN user_projection up ON up.user_id = r.user_id";
pub(super) const REACTION_GROUPING: &str =
    " GROUP BY r.message_id, r.emoji ORDER BY r.message_id, count(*) DESC, r.emoji ASC";

pub(super) fn read_reactions(
    rows: &[sqlx::postgres::PgRow],
) -> Result<Vec<ReactionDto>, StoreError> {
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        out.push(ReactionDto {
            message_id: row.try_get::<Uuid, _>("message_id")?.to_string(),
            emoji: row.try_get("emoji")?,
            count: row.try_get("cnt")?,
            mine: row.try_get("mine")?,
            reactors: row
                .try_get::<Option<Vec<String>>, _>("reactors")?
                .unwrap_or_default(),
        });
    }
    Ok(out)
}

impl Store {
    /// `HideMessage` ("delete for me"): idempotent, invisible to the other party.
    pub async fn hide_message(
        &self,
        org: Uuid,
        caller: Uuid,
        message: Uuid,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_org(org).await?;
        member_conversation_of(&mut tx, org, caller, message).await?;
        sqlx::query("INSERT INTO message_hides (message_id, user_id, org_id) VALUES ($1, $2, $3) ON CONFLICT (message_id, user_id) DO NOTHING")
            .bind(message)
            .bind(caller)
            .bind(org)
            .execute(tx.conn())
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// `ClearConversation`: hide every message for the caller only, in batches of 2 000 (one short transaction each).
    pub async fn clear_conversation(
        &self,
        org: Uuid,
        caller: Uuid,
        conversation: Uuid,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_org(org).await?;
        let member = is_conversation_member(&mut tx, conversation, caller).await?;
        tx.commit().await?;
        if !member {
            return Err(StoreError::Forbidden);
        }
        loop {
            let mut tx = self.begin_org(org).await?;
            let candidates: i64 = sqlx::query_scalar(
                "WITH batch AS (SELECT id FROM messages WHERE conversation_id = $1 \
                                   AND NOT EXISTS (SELECT 1 FROM message_hides h WHERE h.message_id = messages.id AND h.user_id = $2) \
                                 LIMIT $4), \
                      ins AS (INSERT INTO message_hides (message_id, user_id, org_id) SELECT id, $2, $3 FROM batch \
                              ON CONFLICT (message_id, user_id) DO NOTHING RETURNING 1) \
                 SELECT (SELECT count(*) FROM batch)",
            )
            .bind(conversation)
            .bind(caller)
            .bind(org)
            .bind(CLEAR_BATCH_SIZE)
            .fetch_one(tx.conn())
            .await?;
            tx.commit().await?;
            if candidates < CLEAR_BATCH_SIZE {
                return Ok(());
            }
        }
    }

    /// `DismissMessage`: the sender-only "hide from my inbox" (`sender_dismissed_at`), refreshes the sender's THREAD
    /// row and emits `message.dismissed`.
    pub async fn dismiss_message(
        &self,
        org: Uuid,
        caller: Uuid,
        message: Uuid,
    ) -> Result<(), StoreError> {
        retry(|| async move {
            let mut tx = self.begin_org(org).await?;
            let row = sqlx::query("SELECT org_id, sender_id, conversation_id, thread_id FROM messages WHERE id = $1")
                .bind(message)
                .fetch_optional(tx.conn())
                .await?;
            let Some(row) = row else { return Err(StoreError::Forbidden) };
            let (message_org, sender, conversation): (Uuid, Uuid, Uuid) =
                (row.try_get("org_id")?, row.try_get("sender_id")?, row.try_get("conversation_id")?);
            let thread: Option<Uuid> = row.try_get("thread_id")?;
            if message_org != org || sender != caller {
                return Err(StoreError::Forbidden);
            }
            sqlx::query("UPDATE messages SET sender_dismissed_at = now() WHERE id = $1 AND sender_dismissed_at IS NULL")
                .bind(message)
                .execute(tx.conn())
                .await?;
            if let Some(thread) = thread {
                sqlx::query(
                    "UPDATE inbox_items i SET last_event_at = COALESCE((SELECT max(m.created_at) FROM messages m \
                        WHERE m.thread_id = $1 AND (m.sender_id <> $2 OR m.sender_dismissed_at IS NULL)), i.last_event_at), \
                        updated_at = now() \
                      WHERE i.owner_user_id = $2 AND i.item_kind = 'THREAD' AND i.ref_id = $1",
                )
                .bind(thread)
                .bind(caller)
                .execute(tx.conn())
                .await?;
            }
            let event = MessageDismissed {
                kind_type: TYPE_MESSAGE_DISMISSED.to_owned(),
                event_id: Uuid::now_v7().to_string(),
                org_id: org.to_string(),
                occurred_at: now_iso(),
                conversation_id: conversation.to_string(),
                thread_id: thread.map(|t| t.to_string()),
                message_id: message.to_string(),
                dismissed_by: caller.to_string(),
            };
            insert_outbox(&mut tx, &conversation.to_string(), &event).await?;
            tx.commit().await?;
            Ok(())
        })
        .await
    }

    /// `DeleteMessageForAll`: author only; tombstones the message for everyone and blanks the THREAD inbox previews.
    pub async fn delete_message_for_all(
        &self,
        org: Uuid,
        caller: Uuid,
        message: Uuid,
    ) -> Result<(), StoreError> {
        retry(|| async move {
            let mut tx = self.begin_org(org).await?;
            let row = sqlx::query("SELECT conversation_id, sender_id, thread_id FROM messages WHERE id = $1 AND org_id = $2")
                .bind(message)
                .bind(org)
                .fetch_optional(tx.conn())
                .await?;
            let Some(row) = row else { return Err(StoreError::Forbidden) };
            let (conversation, sender): (Uuid, Uuid) = (row.try_get("conversation_id")?, row.try_get("sender_id")?);
            let thread: Option<Uuid> = row.try_get("thread_id")?;
            if sender != caller {
                return Err(StoreError::Forbidden);
            }
            sqlx::query(
                "UPDATE messages SET deleted_for_all_at = COALESCE(deleted_for_all_at, now()), \
                        deleted_by = COALESCE(deleted_by, $2) WHERE id = $1",
            )
            .bind(message)
            .bind(caller)
            .execute(tx.conn())
            .await?;
            let members = conversation_member_ids(&mut tx, conversation).await?;
            if let Some(thread) = thread {
                sqlx::query(
                    "UPDATE inbox_items SET preview = '', preview_enc = NULL, updated_at = now() \
                      WHERE owner_user_id = ANY($2::uuid[]) AND item_kind = 'THREAD' AND ref_id = $1",
                )
                .bind(thread)
                .bind(&members)
                .execute(tx.conn())
                .await?;
            }
            let event = MessageDeleted {
                kind_type: TYPE_MESSAGE_DELETED.to_owned(),
                event_id: Uuid::now_v7().to_string(),
                org_id: org.to_string(),
                occurred_at: now_iso(),
                conversation_id: conversation.to_string(),
                thread_id: thread.map(|t| t.to_string()),
                message_id: message.to_string(),
                deleted_by: caller.to_string(),
                members: members.iter().map(Uuid::to_string).collect(),
            };
            insert_outbox(&mut tx, &conversation.to_string(), &event).await?;
            tx.commit().await?;
            Ok(())
        })
        .await
    }

    /// `DeleteMessagesForAll`: bulk form scoped to one conversation (membership and roster resolved once). `deleted` are
    /// the caller's own messages found (an already-deleted one stays in the list but emits no second event); `skipped` is
    /// everything else, so a hostile id is indistinguishable from a missing one. Order of the request is preserved.
    pub async fn delete_messages_for_all(
        &self,
        org: Uuid,
        caller: Uuid,
        conversation: Uuid,
        ids: &[Uuid],
    ) -> Result<BulkDeleteResult, StoreError> {
        retry(|| async move {
            let mut tx = self.begin_org(org).await?;
            if !is_conversation_member(&mut tx, conversation, caller).await? {
                return Err(StoreError::Forbidden);
            }
            let rows = sqlx::query(
                "WITH target AS (SELECT id, thread_id, (deleted_for_all_at IS NOT NULL) AS was_deleted FROM messages \
                                  WHERE id = ANY($1::uuid[]) AND conversation_id = $2 AND org_id = $4 AND sender_id = $3 FOR UPDATE), \
                      upd AS (UPDATE messages m SET deleted_for_all_at = COALESCE(m.deleted_for_all_at, now()), \
                                     deleted_by = COALESCE(m.deleted_by, $3) FROM target t WHERE m.id = t.id) \
                 SELECT t.id, t.thread_id, t.was_deleted FROM target t",
            )
            .bind(ids)
            .bind(conversation)
            .bind(caller)
            .bind(org)
            .fetch_all(tx.conn())
            .await?;
            let mut found: Vec<(Uuid, Option<Uuid>, bool)> = Vec::with_capacity(rows.len());
            for row in &rows {
                found.push((row.try_get("id")?, row.try_get("thread_id")?, row.try_get("was_deleted")?));
            }
            let (mut deleted, mut skipped) = (Vec::new(), Vec::new());
            for id in ids {
                if found.iter().any(|(found_id, _, _)| found_id == id) {
                    deleted.push(id.to_string());
                } else {
                    skipped.push(id.to_string());
                }
            }
            let members = conversation_member_ids(&mut tx, conversation).await?;
            let threads: Vec<Uuid> = found.iter().filter(|(_, _, was)| !was).filter_map(|(_, thread, _)| *thread).collect();
            if !threads.is_empty() {
                sqlx::query(
                    "UPDATE inbox_items SET preview = '', preview_enc = NULL, updated_at = now() \
                      WHERE owner_user_id = ANY($2::uuid[]) AND item_kind = 'THREAD' AND ref_id = ANY($1::uuid[])",
                )
                .bind(&threads)
                .bind(&members)
                .execute(tx.conn())
                .await?;
            }
            let events: Vec<MessageDeleted> = found
                .iter()
                .filter(|(_, _, was)| !was)
                .map(|(id, thread, _)| MessageDeleted {
                    kind_type: TYPE_MESSAGE_DELETED.to_owned(),
                    event_id: Uuid::now_v7().to_string(),
                    org_id: org.to_string(),
                    occurred_at: now_iso(),
                    conversation_id: conversation.to_string(),
                    thread_id: thread.map(|t| t.to_string()),
                    message_id: id.to_string(),
                    deleted_by: caller.to_string(),
                    members: members.iter().map(Uuid::to_string).collect(),
                })
                .collect();
            insert_outbox_batch(&mut tx, &conversation.to_string(), &events).await?;
            tx.commit().await?;
            Ok(BulkDeleteResult { deleted, skipped })
        })
        .await
    }

    /// `SetReaction`: PUT sets the caller's single reaction (replacing a different emoji), DELETE removes it. The event
    /// carries no counts (they are per-viewer); the response is the message's tally from the caller's point of view.
    pub async fn set_reaction(
        &self,
        org: Uuid,
        caller: Uuid,
        message: Uuid,
        emoji: &str,
        on: bool,
    ) -> Result<Vec<ReactionDto>, StoreError> {
        let mut tx = self.begin_org(org).await?;
        let conversation = member_conversation_of(&mut tx, org, caller, message).await?;
        if on {
            sqlx::query(
                "INSERT INTO message_reactions (message_id, user_id, org_id, emoji) VALUES ($1, $2, $3, $4) \
                 ON CONFLICT (message_id, user_id) DO UPDATE SET emoji = EXCLUDED.emoji, created_at = now() \
                  WHERE message_reactions.emoji IS DISTINCT FROM EXCLUDED.emoji",
            )
            .bind(message)
            .bind(caller)
            .bind(org)
            .bind(emoji)
            .execute(tx.conn())
            .await?;
        } else {
            sqlx::query("DELETE FROM message_reactions WHERE message_id = $1 AND user_id = $2 AND emoji = $3")
                .bind(message)
                .bind(caller)
                .bind(emoji)
                .execute(tx.conn())
                .await?;
        }
        let members = conversation_member_ids(&mut tx, conversation).await?;
        let event = MessageReaction {
            kind_type: TYPE_MESSAGE_REACTION.to_owned(),
            event_id: Uuid::now_v7().to_string(),
            org_id: org.to_string(),
            occurred_at: now_iso(),
            conversation_id: conversation.to_string(),
            message_id: message.to_string(),
            actor_id: caller.to_string(),
            members: members.iter().map(Uuid::to_string).collect(),
        };
        insert_outbox(&mut tx, &conversation.to_string(), &event).await?;
        let sql = format!(
            "SELECT {REACTION_COLUMNS} FROM message_reactions r{REACTION_JOIN} WHERE r.message_id = ANY($1){REACTION_GROUPING}"
        );
        let rows = sqlx::query(&sql)
            .bind(vec![message])
            .bind(caller)
            .fetch_all(tx.conn())
            .await?;
        let out = read_reactions(&rows)?;
        tx.commit().await?;
        Ok(out)
    }

    /// `ReactionsForConversation`: the tallies of one message page (same paging as the messages endpoint).
    pub async fn reactions_for_conversation(
        &self,
        org: Uuid,
        caller: Uuid,
        conversation: Uuid,
        before_seq: i64,
        limit: i64,
    ) -> Result<Vec<ReactionDto>, StoreError> {
        let limit = clamp_message_page(limit);
        let before = before_seq_or_newest(before_seq);
        let mut tx = self.begin_org(org).await?;
        if !is_conversation_member(&mut tx, conversation, caller).await? {
            return Err(StoreError::Forbidden);
        }
        let sql = format!(
            "WITH page AS (SELECT m.id FROM messages m WHERE m.conversation_id = $1 AND m.seq < $3 ORDER BY m.seq DESC LIMIT $4) \
             SELECT {REACTION_COLUMNS} FROM message_reactions r JOIN page p ON p.id = r.message_id{REACTION_JOIN}{REACTION_GROUPING}"
        );
        let rows = sqlx::query(&sql)
            .bind(conversation)
            .bind(caller)
            .bind(before)
            .bind(limit)
            .fetch_all(tx.conn())
            .await?;
        let out = read_reactions(&rows)?;
        tx.commit().await?;
        Ok(out)
    }

    /// `SetMessageStar` (`channel` selects `channel_messages` + channel membership).
    pub async fn set_message_star(
        &self,
        org: Uuid,
        caller: Uuid,
        message: Uuid,
        channel: bool,
        on: bool,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_org(org).await?;
        let sql = if channel {
            "SELECT m.deleted_for_all_at IS NOT NULL FROM channel_messages m \
               JOIN channel_members cm ON cm.channel_id = m.channel_id AND cm.user_id = $2 \
              WHERE m.id = $1 AND m.org_id = $3"
        } else {
            "SELECT m.deleted_for_all_at IS NOT NULL FROM messages m \
               JOIN conversation_members cm ON cm.conversation_id = m.conversation_id AND cm.user_id = $2 \
              WHERE m.id = $1 AND m.org_id = $3"
        };
        let deleted: Option<bool> = sqlx::query_scalar(sql)
            .bind(message)
            .bind(caller)
            .bind(org)
            .fetch_optional(tx.conn())
            .await?;
        let Some(deleted) = deleted else {
            return Err(StoreError::Forbidden);
        };
        if !on {
            sqlx::query("DELETE FROM message_stars WHERE message_id = $1 AND user_id = $2")
                .bind(message)
                .bind(caller)
                .execute(tx.conn())
                .await?;
        } else {
            if deleted {
                return Err(StoreError::Forbidden);
            }
            sqlx::query(
                "INSERT INTO message_stars (message_id, user_id, org_id) VALUES ($1, $2, $3) \
                 ON CONFLICT (message_id, user_id) DO NOTHING",
            )
            .bind(message)
            .bind(caller)
            .bind(org)
            .execute(tx.conn())
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// `StarredMessageIDs`: the caller's starred message ids in one conversation or channel, newest star first, cap 200.
    pub async fn starred_message_ids(
        &self,
        org: Uuid,
        caller: Uuid,
        scope: Uuid,
        channel: bool,
    ) -> Result<Vec<Uuid>, StoreError> {
        let mut tx = self.begin_org(org).await?;
        let ids = if channel {
            require_channel_member(&mut tx, org, scope, caller).await?;
            sqlx::query_scalar(
                "SELECT st.message_id FROM message_stars st JOIN channel_messages m ON m.id = st.message_id \
                  WHERE st.user_id = $1 AND m.channel_id = $2 ORDER BY st.created_at DESC LIMIT $3",
            )
            .bind(caller)
            .bind(scope)
            .bind(STAR_LIST_CAP)
            .fetch_all(tx.conn())
            .await?
        } else {
            let member: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM conversation_members cm JOIN conversations c ON c.id = cm.conversation_id \
                  WHERE cm.conversation_id = $1 AND cm.user_id = $2 AND c.org_id = $3)",
            )
            .bind(scope)
            .bind(caller)
            .bind(org)
            .fetch_one(tx.conn())
            .await?;
            if !member {
                return Err(StoreError::Forbidden);
            }
            sqlx::query_scalar(
                "SELECT st.message_id FROM message_stars st JOIN messages m ON m.id = st.message_id \
                  WHERE st.user_id = $1 AND m.conversation_id = $2 ORDER BY st.created_at DESC LIMIT $3",
            )
            .bind(caller)
            .bind(scope)
            .bind(STAR_LIST_CAP)
            .fetch_all(tx.conn())
            .await?
        };
        tx.commit().await?;
        Ok(ids)
    }

    /// `UnreadCounts`: the sidebar badges (conversation and channel unread plus unread inbox rows that have a peer).
    pub async fn unread_counts(&self, org: Uuid, user: Uuid) -> Result<UnreadCounts, StoreError> {
        let mut tx = self.begin_org(org).await?;
        let conversations: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM((SELECT count(*) FROM messages m2 WHERE m2.conversation_id = c.id AND m2.sender_id <> $2 \
                       AND m2.seq > cm.last_read_seq \
                       AND NOT EXISTS (SELECT 1 FROM message_hides h WHERE h.message_id = m2.id AND h.user_id = $2))), 0)::bigint \
               FROM conversations c JOIN conversation_members cm ON cm.conversation_id = c.id AND cm.user_id = $2 \
              WHERE c.org_id = $1 AND cm.visible = true",
        )
        .bind(org)
        .bind(user)
        .fetch_one(tx.conn())
        .await?;
        let channels: i64 = sqlx::query_scalar(
            "WITH mine AS (SELECT channel_id, last_read_seq FROM channel_members WHERE user_id = $2) \
             SELECT COALESCE(SUM((SELECT count(*) FROM channel_messages m2 WHERE m2.channel_id = c.id AND m2.sender_id <> $2 \
                       AND m2.seq > mine.last_read_seq \
                       AND NOT EXISTS (SELECT 1 FROM message_hides h WHERE h.message_id = m2.id AND h.user_id = $2))), 0)::bigint \
               FROM channels c JOIN mine ON mine.channel_id = c.id WHERE c.org_id = $1",
        )
        .bind(org)
        .bind(user)
        .fetch_one(tx.conn())
        .await?;
        let inbox_peers: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(unread_count), 0)::bigint FROM inbox_items \
              WHERE owner_user_id = $1 AND org_id = $2 AND NOT hidden_for_owner AND NOT deleted_for_owner \
                AND peer_user_id IS NOT NULL AND item_kind = ANY($3::text[])",
        )
        .bind(user)
        .bind(org)
        .bind(vec!["MAIL".to_owned(), "THREAD".to_owned()])
        .fetch_one(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(UnreadCounts {
            conversations,
            channels,
            inbox_peers,
        })
    }
}

/// `validEmoji`: 1..=64 bytes, valid UTF-8 (a Rust `&str` always is), no C0/C1 controls and no bidi overrides.
pub fn valid_emoji(emoji: &str) -> bool {
    if emoji.is_empty() || emoji.len() > 64 {
        return false;
    }
    emoji.chars().all(|c| {
        let code = c as u32;
        !(code < 0x20 || (0x7f..=0x9f).contains(&code) || (0x202a..=0x202e).contains(&code))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emoji_validation_matches_go() {
        assert!(valid_emoji("👍"));
        assert!(valid_emoji("a"));
        assert!(!valid_emoji(""));
        assert!(!valid_emoji(&"x".repeat(65)));
        assert!(!valid_emoji("a\u{7}"));
        assert!(!valid_emoji("a\u{202e}"));
        assert!(!valid_emoji("\u{85}"));
    }

    #[test]
    fn reaction_json_omits_an_empty_reactor_list() {
        let dto = ReactionDto {
            message_id: "m".into(),
            emoji: "👍".into(),
            count: 2,
            mine: true,
            reactors: vec![],
        };
        assert_eq!(
            serde_json::to_string(&dto).unwrap(),
            r#"{"messageId":"m","emoji":"👍","count":2,"mine":true}"#
        );
    }

    #[test]
    fn unread_counts_json_keys() {
        let counts = UnreadCounts {
            conversations: 1,
            channels: 2,
            inbox_peers: 3,
        };
        assert_eq!(
            serde_json::to_string(&counts).unwrap(),
            r#"{"conversations":1,"channels":2,"inboxPeers":3}"#
        );
    }
}
