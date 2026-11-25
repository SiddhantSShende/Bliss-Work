//! Channel management and per-message actions: ports of `channels_membership.go` (`ListOpenChannels`),
//! `channels.go` (`RenameChannel`, `DeleteChannel`), `channels_message_actions.go` (`HideChannelMessage`, `ClearChannel`,
//! `DeleteChannelMessageForAll`, `SetChannelMessagePin`, `SetChannelReaction`, `ReactionsForChannel`) and
//! `channels_receipts.go` (`MarkChannelRead`).
//!
//! Authorization reproduced: moderation (rename, delete, pin, delete someone else's message) needs the channel's
//! `owner`/`admin` role or an `org_admin` claim; server-authored notices (`channel_created`, `channel_member_added`, ...)
//! can never be retracted, not even by their author (they are the complement of the client kinds); unknown, other-org and
//! non-member are ONE answer (`Forbidden`).
//!
//! DIFFERENCES: `ListOpenChannels` reads the primary (Go routes it to the optional replica); `DeleteChannel` returns the
//! now-unreferenced blob hashes and the HTTP layer unlinks them from the fs backend.
//!
//! NOT ported: roster, kick, role changes, channel blocks (`channels_moderation.go`), receipts / seen-by / seen counts,
//! bulk channel delete, `/channels/mine` (`channels_picker.go`), channel star list.
//!
//! STATUS: written without a compiler; never compiled or executed.

use serde::Serialize;
use sqlx::Row;
use uuid::Uuid;

use super::channel_reads::ChannelDto;
use super::channels::{channel_member_ids, require_channel_manager, require_channel_member};
use super::message_actions::{
    REACTION_COLUMNS, REACTION_GROUPING, REACTION_JOIN, ReactionDto, read_reactions,
};
use super::{Store, retry, valid_message_kind};
use crate::apierror::StoreError;
use crate::crypto_boundary;
use crate::events::{
    ChannelMessageDeleted, ChannelMessagePinned, ChannelMessageReaction, ChannelRenamed,
    TYPE_CHANNEL_MESSAGE_DELETED, TYPE_CHANNEL_MESSAGE_PINNED, TYPE_CHANNEL_MESSAGE_REACTION,
    TYPE_CHANNEL_RENAMED,
};
use crate::outbox::{insert_outbox, now_iso};

pub const DEFAULT_CHANNEL_PAGE: i64 = 50;
pub const MAX_CHANNEL_PAGE: i64 = 200;

/// `clampChannelPage`.
pub fn clamp_channel_page(limit: i64) -> i64 {
    if limit <= 0 {
        DEFAULT_CHANNEL_PAGE
    } else {
        limit.min(MAX_CHANNEL_PAGE)
    }
}

/// `clampOffset`.
pub fn clamp_offset(offset: i64) -> i64 {
    offset.max(0)
}

fn last_at() -> &'static str {
    "to_char(c.last_msg_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')"
}

/// The channel of a message the caller belongs to (`channelForMessage`), else `Forbidden`.
async fn channel_for_message(
    tx: &mut bliss_db::Tx,
    org: Uuid,
    message: Uuid,
    caller: Uuid,
) -> Result<Uuid, StoreError> {
    let found: Option<Uuid> = sqlx::query_scalar(
        "SELECT m.channel_id FROM channel_messages m \
           JOIN channel_members cm ON cm.channel_id = m.channel_id AND cm.user_id = $2 \
          WHERE m.id = $1 AND m.org_id = $3",
    )
    .bind(message)
    .bind(caller)
    .bind(org)
    .fetch_optional(tx.conn())
    .await?;
    found.ok_or(StoreError::Forbidden)
}

/// What `DELETE /channels/{id}` hands the HTTP layer: blobs no attachment row references any more.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DeletedChannel {
    pub unreferenced_shas: Vec<String>,
}

impl Store {
    /// `ListOpenChannels` (`GET /channels/open`): unlocked channels the caller is neither in nor blocked from, a TOTAL
    /// order (`id` breaks ties) so a paged reader never skips or repeats a row.
    pub async fn list_open_channels(
        &self,
        org: Uuid,
        caller: Uuid,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<ChannelDto>, StoreError> {
        let (limit, offset) = (clamp_channel_page(limit), clamp_offset(offset));
        let mut tx = self.begin_org(org).await?;
        let sql = format!(
            "WITH candidates AS (SELECT c.id FROM channels c WHERE c.org_id = $1 AND c.is_locked = false \
                    AND NOT EXISTS (SELECT 1 FROM channel_members cm WHERE cm.channel_id = c.id AND cm.user_id = $2) \
                    AND NOT EXISTS (SELECT 1 FROM channel_blocks cb WHERE cb.channel_id = c.id AND cb.user_id = $2)), \
                  counts AS (SELECT cm.channel_id, count(*) AS n FROM channel_members cm \
                               JOIN candidates ON candidates.id = cm.channel_id GROUP BY cm.channel_id) \
             SELECT c.id, c.name, COALESCE(counts.n, 0) AS member_count, lm.body, lm.body_enc, {last_at} AS last_at, \
                    COALESCE(NULLIF(up.display_name, ''), up.username, '') AS last_sender, \
                    (lm.body IS NULL AND lm.body_enc IS NULL AND c.last_msg_at IS NOT NULL) AS cleared, \
                    c.is_locked, c.created_by, lm.sender_id AS last_sender_id \
               FROM channels c JOIN candidates ON candidates.id = c.id \
               LEFT JOIN counts ON counts.channel_id = c.id \
               LEFT JOIN LATERAL (SELECT body, body_enc, sender_id FROM channel_messages m \
                                   WHERE m.channel_id = c.id AND m.deleted_for_all_at IS NULL \
                                     AND NOT EXISTS (SELECT 1 FROM message_hides h WHERE h.message_id = m.id AND h.user_id = $2) \
                                   ORDER BY m.seq DESC LIMIT 1) lm ON true \
               LEFT JOIN user_projection up ON up.user_id = lm.sender_id \
              ORDER BY c.last_msg_at DESC NULLS LAST, c.created_at DESC, c.id DESC LIMIT $3 OFFSET $4",
            last_at = last_at()
        );
        let rows = sqlx::query(&sql)
            .bind(org)
            .bind(caller)
            .bind(limit)
            .bind(offset)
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
            out.push(ChannelDto {
                id: row.try_get::<Uuid, _>("id")?.to_string(),
                name: row.try_get("name")?,
                member_count: row.try_get("member_count")?,
                last_message,
                last_message_at: row.try_get("last_at")?,
                last_message_sender: row.try_get("last_sender")?,
                last_message_sender_id: row
                    .try_get::<Option<Uuid>, _>("last_sender_id")?
                    .map(|id| id.to_string())
                    .unwrap_or_default(),
                cleared: row.try_get("cleared")?,
                unread: 0,
                is_locked: row.try_get("is_locked")?,
                i_am_member: false,
                created_by: row
                    .try_get::<Option<Uuid>, _>("created_by")?
                    .map(|id| id.to_string())
                    .unwrap_or_default(),
                my_role: String::new(),
            });
        }
        tx.commit().await?;
        Ok(out)
    }

    /// `RenameChannel`: a rename is metadata, not conversation, so it appends NO message; `channel.renamed` goes to the
    /// roster and notification-svc pushes everyone except the actor. An unchanged name is a no-op.
    pub async fn rename_channel(
        &self,
        org: Uuid,
        channel: Uuid,
        caller: Uuid,
        roles: &[String],
        name: &str,
    ) -> Result<ChannelDto, StoreError> {
        let mut tx = self.begin_org(org).await?;
        require_channel_manager(&mut tx, org, channel, caller, roles).await?;
        let old: String = sqlx::query_scalar("SELECT name FROM channels WHERE id = $1 FOR UPDATE")
            .bind(channel)
            .fetch_optional(tx.conn())
            .await?
            .ok_or(StoreError::NotFound)?;
        if old != name {
            sqlx::query("UPDATE channels SET name = $2 WHERE id = $1")
                .bind(channel)
                .bind(name)
                .execute(tx.conn())
                .await?;
            let names = self.cached_user_names(&mut tx, org, caller).await?;
            let display = if names.display_name.is_empty() {
                names.username
            } else {
                names.display_name
            };
            let members = channel_member_ids(&mut tx, channel).await?;
            let event = ChannelRenamed {
                kind_type: TYPE_CHANNEL_RENAMED.to_owned(),
                event_id: Uuid::now_v7().to_string(),
                org_id: org.to_string(),
                occurred_at: now_iso(),
                channel_id: channel.to_string(),
                old_name: old,
                new_name: name.to_owned(),
                actor_id: caller.to_string(),
                actor_display_name: display,
                members: members.iter().map(Uuid::to_string).collect(),
            };
            insert_outbox(&mut tx, &channel.to_string(), &event).await?;
        }
        let row = sqlx::query(
            "SELECT id, name, (SELECT count(*) FROM channel_members WHERE channel_id = $1) AS members, is_locked, created_by \
               FROM channels WHERE id = $1",
        )
        .bind(channel)
        .fetch_one(tx.conn())
        .await?;
        let dto = ChannelDto {
            id: row.try_get::<Uuid, _>("id")?.to_string(),
            name: row.try_get("name")?,
            member_count: row.try_get("members")?,
            last_message: None,
            last_message_at: None,
            last_message_sender: String::new(),
            last_message_sender_id: String::new(),
            cleared: false,
            unread: 0,
            is_locked: row.try_get("is_locked")?,
            i_am_member: false,
            created_by: row
                .try_get::<Option<Uuid>, _>("created_by")?
                .map(|id| id.to_string())
                .unwrap_or_default(),
            my_role: String::new(),
        };
        tx.commit().await?;
        Ok(dto)
    }

    /// `DeleteChannel`: manager only. Removes reactions/hides/stars of its messages, its attachment rows, member
    /// history, blocks, members, messages and the channel, in that order, and reports blobs no other attachment of the org
    /// still references.
    pub async fn delete_channel(
        &self,
        org: Uuid,
        channel: Uuid,
        caller: Uuid,
        roles: &[String],
    ) -> Result<DeletedChannel, StoreError> {
        let mut tx = self.begin_org(org).await?;
        require_channel_manager(&mut tx, org, channel, caller, roles).await?;
        for table in ["message_reactions", "message_hides", "message_stars"] {
            // Fixed table names from this array, never input.
            sqlx::query(&format!(
                "DELETE FROM {table} WHERE message_id IN (SELECT id FROM channel_messages WHERE channel_id = $1)"
            ))
            .bind(channel)
            .execute(tx.conn())
            .await?;
        }
        let deleted: Vec<String> = sqlx::query_scalar(
            "DELETE FROM attachments WHERE scope = 'channel' AND scope_id = $1 RETURNING sha256",
        )
        .bind(channel)
        .fetch_all(tx.conn())
        .await?;
        let mut unique: Vec<String> = Vec::new();
        for sha in deleted {
            if !unique.contains(&sha) {
                unique.push(sha);
            }
        }
        let mut unreferenced = Vec::new();
        for sha in unique {
            let still: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM attachments WHERE org_id = $1 AND sha256 = $2)",
            )
            .bind(org)
            .bind(&sha)
            .fetch_one(tx.conn())
            .await?;
            if !still {
                unreferenced.push(sha);
            }
        }
        for table in [
            "channel_member_history",
            "channel_blocks",
            "channel_members",
            "channel_messages",
        ] {
            sqlx::query(&format!("DELETE FROM {table} WHERE channel_id = $1"))
                .bind(channel)
                .execute(tx.conn())
                .await?;
        }
        sqlx::query("DELETE FROM channels WHERE id = $1 AND org_id = $2")
            .bind(channel)
            .bind(org)
            .execute(tx.conn())
            .await?;
        tx.commit().await?;
        Ok(DeletedChannel {
            unreferenced_shas: unreferenced,
        })
    }

    /// `ClearChannel`: hide every message for the caller only.
    pub async fn clear_channel(
        &self,
        org: Uuid,
        channel: Uuid,
        caller: Uuid,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_org(org).await?;
        require_channel_member(&mut tx, org, channel, caller).await?;
        sqlx::query(
            "INSERT INTO message_hides (message_id, user_id, org_id) SELECT id, $2, $3 FROM channel_messages WHERE channel_id = $1 \
             ON CONFLICT (message_id, user_id) DO NOTHING",
        )
        .bind(channel)
        .bind(caller)
        .bind(org)
        .execute(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// `MarkChannelRead`: advance the caller's cursor, clamped to the channel's `seq` (no event: receipts are pulled).
    pub async fn mark_channel_read(
        &self,
        org: Uuid,
        channel: Uuid,
        caller: Uuid,
        up_to_seq: i64,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_org(org).await?;
        require_channel_member(&mut tx, org, channel, caller).await?;
        let ceiling: i64 = sqlx::query_scalar("SELECT seq_counter FROM channels WHERE id = $1")
            .bind(channel)
            .fetch_optional(tx.conn())
            .await?
            .ok_or(StoreError::Forbidden)?;
        sqlx::query(
            "UPDATE channel_members SET last_read_seq = LEAST(GREATEST(last_read_seq, $3), $4), last_read_at = now() \
              WHERE channel_id = $1 AND user_id = $2",
        )
        .bind(channel)
        .bind(caller)
        .bind(up_to_seq)
        .bind(ceiling)
        .execute(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// `HideChannelMessage` ("delete for me").
    pub async fn hide_channel_message(
        &self,
        org: Uuid,
        caller: Uuid,
        message: Uuid,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_org(org).await?;
        channel_for_message(&mut tx, org, message, caller).await?;
        sqlx::query("INSERT INTO message_hides (message_id, user_id, org_id) VALUES ($1, $2, $3) ON CONFLICT (message_id, user_id) DO NOTHING")
            .bind(message)
            .bind(caller)
            .bind(org)
            .execute(tx.conn())
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// `DeleteChannelMessageForAll`: the author, or a channel manager / `org_admin` moderating someone else's message.
    /// Server-authored kinds can never be retracted. Deleting also un-pins.
    pub async fn delete_channel_message_for_all(
        &self,
        org: Uuid,
        caller: Uuid,
        message: Uuid,
        roles: &[String],
    ) -> Result<(), StoreError> {
        retry(|| async move {
            let mut tx = self.begin_org(org).await?;
            let row = sqlx::query("SELECT channel_id, sender_id, kind FROM channel_messages WHERE id = $1 AND org_id = $2")
                .bind(message)
                .bind(org)
                .fetch_optional(tx.conn())
                .await?;
            let Some(row) = row else { return Err(StoreError::Forbidden) };
            let (channel, sender): (Uuid, Uuid) = (row.try_get("channel_id")?, row.try_get("sender_id")?);
            let kind: String = row.try_get("kind")?;
            if !valid_message_kind(&kind) {
                return Err(StoreError::Forbidden);
            }
            if sender != caller {
                require_channel_manager(&mut tx, org, channel, caller, roles).await?;
            }
            sqlx::query(
                "UPDATE channel_messages SET deleted_for_all_at = COALESCE(deleted_for_all_at, now()), \
                        deleted_by = COALESCE(deleted_by, $2) WHERE id = $1",
            )
            .bind(message)
            .bind(caller)
            .execute(tx.conn())
            .await?;
            sqlx::query("UPDATE channel_messages SET pinned_at = NULL, pinned_by = NULL WHERE id = $1")
                .bind(message)
                .execute(tx.conn())
                .await?;
            let members = channel_member_ids(&mut tx, channel).await?;
            let event = ChannelMessageDeleted {
                kind_type: TYPE_CHANNEL_MESSAGE_DELETED.to_owned(),
                event_id: Uuid::now_v7().to_string(),
                org_id: org.to_string(),
                occurred_at: now_iso(),
                channel_id: channel.to_string(),
                message_id: message.to_string(),
                deleted_by: caller.to_string(),
                members: members.iter().map(Uuid::to_string).collect(),
            };
            insert_outbox(&mut tx, &channel.to_string(), &event).await?;
            tx.commit().await?;
            Ok(())
        })
        .await
    }

    /// `SetChannelMessagePin`: manager only; a deleted message cannot be pinned (it can always be un-pinned).
    pub async fn set_channel_message_pin(
        &self,
        org: Uuid,
        caller: Uuid,
        message: Uuid,
        on: bool,
        roles: &[String],
    ) -> Result<(), StoreError> {
        retry(|| async move {
            let mut tx = self.begin_org(org).await?;
            let row = sqlx::query("SELECT channel_id, (deleted_for_all_at IS NOT NULL) AS deleted FROM channel_messages WHERE id = $1 AND org_id = $2")
                .bind(message)
                .bind(org)
                .fetch_optional(tx.conn())
                .await?;
            let Some(row) = row else { return Err(StoreError::Forbidden) };
            let channel: Uuid = row.try_get("channel_id")?;
            let deleted: bool = row.try_get("deleted")?;
            require_channel_manager(&mut tx, org, channel, caller, roles).await?;
            if on && deleted {
                return Err(StoreError::Forbidden);
            }
            if on {
                sqlx::query("UPDATE channel_messages SET pinned_at = COALESCE(pinned_at, now()), pinned_by = COALESCE(pinned_by, $2) WHERE id = $1")
                    .bind(message)
                    .bind(caller)
                    .execute(tx.conn())
                    .await?;
            } else {
                sqlx::query("UPDATE channel_messages SET pinned_at = NULL, pinned_by = NULL WHERE id = $1")
                    .bind(message)
                    .execute(tx.conn())
                    .await?;
            }
            let members = channel_member_ids(&mut tx, channel).await?;
            let event = ChannelMessagePinned {
                kind_type: TYPE_CHANNEL_MESSAGE_PINNED.to_owned(),
                event_id: Uuid::now_v7().to_string(),
                org_id: org.to_string(),
                occurred_at: now_iso(),
                channel_id: channel.to_string(),
                message_id: message.to_string(),
                pinned: on,
                actor_id: caller.to_string(),
                members: members.iter().map(Uuid::to_string).collect(),
            };
            insert_outbox(&mut tx, &channel.to_string(), &event).await?;
            tx.commit().await?;
            Ok(())
        })
        .await
    }

    /// `SetChannelReaction`: same single-reaction rule as 1:1 chat; the event carries no counts.
    pub async fn set_channel_reaction(
        &self,
        org: Uuid,
        caller: Uuid,
        message: Uuid,
        emoji: &str,
        on: bool,
    ) -> Result<Vec<ReactionDto>, StoreError> {
        let mut tx = self.begin_org(org).await?;
        let channel = channel_for_message(&mut tx, org, message, caller).await?;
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
        let members = channel_member_ids(&mut tx, channel).await?;
        let event = ChannelMessageReaction {
            kind_type: TYPE_CHANNEL_MESSAGE_REACTION.to_owned(),
            event_id: Uuid::now_v7().to_string(),
            org_id: org.to_string(),
            occurred_at: now_iso(),
            channel_id: channel.to_string(),
            message_id: message.to_string(),
            actor_id: caller.to_string(),
            members: members.iter().map(Uuid::to_string).collect(),
        };
        insert_outbox(&mut tx, &channel.to_string(), &event).await?;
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

    /// `ReactionsForChannel`: tallies of one message page.
    pub async fn reactions_for_channel(
        &self,
        org: Uuid,
        caller: Uuid,
        channel: Uuid,
        before_seq: i64,
        limit: i64,
    ) -> Result<Vec<ReactionDto>, StoreError> {
        let limit = super::dm_reads::clamp_message_page(limit);
        let before = super::dm_reads::before_seq_or_newest(before_seq);
        let mut tx = self.begin_org(org).await?;
        require_channel_member(&mut tx, org, channel, caller).await?;
        let ids: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM channel_messages WHERE channel_id = $1 AND seq < $2 ORDER BY seq DESC LIMIT $3")
                .bind(channel)
                .bind(before)
                .bind(limit)
                .fetch_all(tx.conn())
                .await?;
        let out = if ids.is_empty() {
            Vec::new()
        } else {
            let sql = format!(
                "SELECT {REACTION_COLUMNS} FROM message_reactions r{REACTION_JOIN} WHERE r.message_id = ANY($1){REACTION_GROUPING}"
            );
            let rows = sqlx::query(&sql)
                .bind(&ids)
                .bind(caller)
                .fetch_all(tx.conn())
                .await?;
            read_reactions(&rows)?
        };
        tx.commit().await?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_page_clamps_match_go() {
        assert_eq!(clamp_channel_page(0), 50);
        assert_eq!(clamp_channel_page(1000), 200);
        assert_eq!(clamp_channel_page(7), 7);
        assert_eq!(clamp_offset(-5), 0);
        assert_eq!(clamp_offset(9), 9);
    }
}
