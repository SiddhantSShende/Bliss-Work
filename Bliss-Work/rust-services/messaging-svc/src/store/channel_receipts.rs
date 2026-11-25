//! Channel read receipts, bulk delete and the per-channel starred list: ports of `channels_receipts.go`
//! (`ChannelReadReceipts`, `ChannelSeenCounts`, `fillEmptyAudience`, `ChannelMessageSeenBy`),
//! `channels_message_actions.go` (`DeleteChannelMessagesForAll`) and `message_stars.go` (`ChannelStarredMessages`).
//!
//! Receipts are PULLED (there is no per-read event): a member has "seen" a message when their `channel_members.last_read_seq`
//! reached its `seq`. "Eligible" audience = other members whose projection is active. Seen-by and seen counts are visible
//! only to the message's SENDER (`Forbidden` otherwise); a status other than `seen`/`unseen` is `404`.
//!
//! STATUS: written without a compiler; never compiled or executed.

use serde::Serialize;
use sqlx::Row;
use uuid::Uuid;

use super::channel_actions::{clamp_channel_page, clamp_offset};
use super::channel_reads::ChannelMessageDto;
use super::channels::{channel_member_ids, channel_org_guard, require_channel_member};
use super::message_actions::{BulkDeleteResult, STAR_LIST_CAP};
use super::{KIND_TEXT, Store, retry};
use crate::apierror::StoreError;
use crate::crypto_boundary;
use crate::events::{ChannelMessageDeleted, TYPE_CHANNEL_MESSAGE_DELETED};
use crate::outbox::{insert_outbox_batch, now_iso};

const MS: &str = "'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'";

pub const SEEN: &str = "seen";
pub const UNSEEN: &str = "unseen";

const ELIGIBLE_JOIN: &str = " JOIN channel_members cm ON cm.channel_id = m.channel_id AND cm.user_id <> m.sender_id \
                              LEFT JOIN user_projection up ON up.user_id = cm.user_id";
const ELIGIBLE_WHERE: &str = " AND COALESCE(up.active, true)";

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ReadReceipt {
    #[serde(rename = "messageId")]
    pub message_id: String,
    #[serde(rename = "readerId")]
    pub reader_id: String,
    #[serde(rename = "readerName")]
    pub reader_name: String,
    #[serde(rename = "readAt")]
    pub read_at: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SeenCount {
    #[serde(rename = "messageId")]
    pub message_id: String,
    #[serde(rename = "seenCount")]
    pub seen_count: i64,
    #[serde(rename = "eligibleCount")]
    pub eligible_count: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SeenMember {
    #[serde(rename = "userId")]
    pub user_id: String,
    pub name: String,
    #[serde(rename = "readAt", skip_serializing_if = "String::is_empty")]
    pub read_at: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SeenBy {
    #[serde(rename = "messageId")]
    pub message_id: String,
    pub status: String,
    #[serde(rename = "seenCount")]
    pub seen_count: i64,
    #[serde(rename = "eligibleCount")]
    pub eligible_count: i64,
    pub members: Vec<SeenMember>,
    #[serde(rename = "hasMore")]
    pub has_more: bool,
}

impl Store {
    /// `ChannelReadReceipts`: who has read each of the given messages (for the sender's "Seen" tooltip).
    pub async fn channel_read_receipts(
        &self,
        org: Uuid,
        caller: Uuid,
        channel: Uuid,
        messages: &[Uuid],
    ) -> Result<Vec<ReadReceipt>, StoreError> {
        if messages.is_empty() {
            return Ok(Vec::new());
        }
        let mut tx = self.begin_org(org).await?;
        require_channel_member(&mut tx, org, channel, caller).await?;
        let sql = format!(
            "SELECT m.id, cm.user_id, COALESCE(NULLIF(up.display_name, ''), up.username, '') AS name, \
                    to_char(cm.last_read_at AT TIME ZONE 'UTC', {MS}) AS read_at \
               FROM channel_messages m JOIN channel_members cm ON cm.channel_id = m.channel_id AND cm.last_read_seq >= m.seq \
                    AND cm.user_id <> m.sender_id \
               LEFT JOIN user_projection up ON up.user_id = cm.user_id \
              WHERE m.channel_id = $1 AND m.id = ANY($2) ORDER BY m.id, cm.last_read_at DESC NULLS LAST"
        );
        let rows = sqlx::query(&sql)
            .bind(channel)
            .bind(messages)
            .fetch_all(tx.conn())
            .await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in &rows {
            out.push(ReadReceipt {
                message_id: row.try_get::<Uuid, _>("id")?.to_string(),
                reader_id: row.try_get::<Uuid, _>("user_id")?.to_string(),
                reader_name: row.try_get("name")?,
                read_at: row
                    .try_get::<Option<String>, _>("read_at")?
                    .unwrap_or_default(),
            });
        }
        tx.commit().await?;
        Ok(out)
    }

    /// `ChannelSeenCounts`: `seen/eligible` for the caller's OWN messages among `messages` (a message with an empty
    /// audience is still reported, as `0/0`).
    pub async fn channel_seen_counts(
        &self,
        org: Uuid,
        caller: Uuid,
        channel: Uuid,
        messages: &[Uuid],
    ) -> Result<Vec<SeenCount>, StoreError> {
        if messages.is_empty() {
            return Ok(Vec::new());
        }
        let mut tx = self.begin_org(org).await?;
        require_channel_member(&mut tx, org, channel, caller).await?;
        let sql = format!(
            "SELECT m.id, COUNT(*) FILTER (WHERE cm.last_read_seq >= m.seq) AS seen, COUNT(*) AS eligible \
               FROM channel_messages m{ELIGIBLE_JOIN} \
              WHERE m.channel_id = $1 AND m.id = ANY($2) AND m.sender_id = $3{ELIGIBLE_WHERE} GROUP BY m.id"
        );
        let rows = sqlx::query(&sql)
            .bind(channel)
            .bind(messages)
            .bind(caller)
            .fetch_all(tx.conn())
            .await?;
        let mut out: Vec<SeenCount> = Vec::with_capacity(rows.len());
        for row in &rows {
            out.push(SeenCount {
                message_id: row.try_get::<Uuid, _>("id")?.to_string(),
                seen_count: row.try_get("seen")?,
                eligible_count: row.try_get("eligible")?,
            });
        }
        // fillEmptyAudience: own messages whose audience is empty produce no group row.
        let own: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM channel_messages WHERE channel_id = $1 AND id = ANY($2) AND sender_id = $3")
            .bind(channel)
            .bind(messages)
            .bind(caller)
            .fetch_all(tx.conn())
            .await?;
        for id in own {
            if !out.iter().any(|count| count.message_id == id.to_string()) {
                out.push(SeenCount {
                    message_id: id.to_string(),
                    seen_count: 0,
                    eligible_count: 0,
                });
            }
        }
        tx.commit().await?;
        Ok(out)
    }

    /// `ChannelMessageSeenBy`: a page of who has (`seen`, newest read first) or has not (`unseen`, by name) seen the
    /// caller's message, plus the totals. `has_more` is computed by fetching one extra row.
    pub async fn channel_message_seen_by(
        &self,
        org: Uuid,
        caller: Uuid,
        channel: Uuid,
        message: Uuid,
        status: &str,
        limit: i64,
        offset: i64,
    ) -> Result<SeenBy, StoreError> {
        let (limit, offset) = (clamp_channel_page(limit), clamp_offset(offset));
        if status != SEEN && status != UNSEEN {
            return Err(StoreError::NotFound);
        }
        let mut tx = self.begin_org(org).await?;
        require_channel_member(&mut tx, org, channel, caller).await?;
        let row = sqlx::query(
            "SELECT seq, sender_id FROM channel_messages WHERE id = $1 AND channel_id = $2",
        )
        .bind(message)
        .bind(channel)
        .fetch_optional(tx.conn())
        .await?;
        let Some(row) = row else {
            return Err(StoreError::NotFound);
        };
        let (seq, sender): (i64, Uuid) = (row.try_get("seq")?, row.try_get("sender_id")?);
        if sender != caller {
            return Err(StoreError::Forbidden);
        }
        let totals_sql = format!(
            "SELECT COUNT(*) FILTER (WHERE cm.last_read_seq >= $3) AS seen, COUNT(*) AS eligible \
               FROM channel_messages m{ELIGIBLE_JOIN} WHERE m.id = $1 AND m.channel_id = $2{ELIGIBLE_WHERE}"
        );
        let totals = sqlx::query(&totals_sql)
            .bind(message)
            .bind(channel)
            .bind(seq)
            .fetch_one(tx.conn())
            .await?;
        let (condition, order) = if status == UNSEEN {
            (
                "cm.last_read_seq < $3",
                "lower(COALESCE(NULLIF(up.display_name, ''), up.username, '')), cm.user_id",
            )
        } else {
            (
                "cm.last_read_seq >= $3",
                "cm.last_read_at DESC NULLS LAST, cm.user_id",
            )
        };
        // `condition` and `order` are fixed literals from the two branches above, never input.
        let list_sql = format!(
            "SELECT cm.user_id, COALESCE(NULLIF(up.display_name, ''), up.username, '') AS name, \
                    to_char(cm.last_read_at AT TIME ZONE 'UTC', {MS}) AS read_at \
               FROM channel_messages m{ELIGIBLE_JOIN} WHERE m.id = $1 AND m.channel_id = $2 AND {condition}{ELIGIBLE_WHERE} \
              ORDER BY {order} LIMIT $4 OFFSET $5"
        );
        let rows = sqlx::query(&list_sql)
            .bind(message)
            .bind(channel)
            .bind(seq)
            .bind(limit + 1)
            .bind(offset)
            .fetch_all(tx.conn())
            .await?;
        let mut members = Vec::with_capacity(rows.len());
        for row in &rows {
            let read_at: Option<String> = row.try_get("read_at")?;
            members.push(SeenMember {
                user_id: row.try_get::<Uuid, _>("user_id")?.to_string(),
                name: row.try_get("name")?,
                read_at: if status == SEEN {
                    read_at.unwrap_or_default()
                } else {
                    String::new()
                },
            });
        }
        let has_more = members.len() as i64 > limit;
        members.truncate(limit as usize);
        let out = SeenBy {
            message_id: message.to_string(),
            status: status.to_owned(),
            seen_count: totals.try_get("seen")?,
            eligible_count: totals.try_get("eligible")?,
            members,
            has_more,
        };
        tx.commit().await?;
        Ok(out)
    }

    /// `DeleteChannelMessagesForAll`: bulk delete in one channel. A manager / `org_admin` may delete anyone's client-kind
    /// message, everyone else only their own; server-authored kinds are never deletable (their ids are `skipped`).
    pub async fn delete_channel_messages_for_all(
        &self,
        org: Uuid,
        caller: Uuid,
        channel: Uuid,
        ids: &[Uuid],
        roles: &[String],
    ) -> Result<BulkDeleteResult, StoreError> {
        retry(|| async move {
            let mut tx = self.begin_org(org).await?;
            channel_org_guard(&mut tx, org, channel).await?;
            let is_manager = roles.iter().any(|role| role == "org_admin")
                || matches!(
                    sqlx::query_scalar::<_, String>("SELECT role FROM channel_members WHERE channel_id = $1 AND user_id = $2")
                        .bind(channel)
                        .bind(caller)
                        .fetch_optional(tx.conn())
                        .await?
                        .as_deref(),
                    Some("owner" | "admin")
                );
            let client_kinds: Vec<String> =
                ["text", "call_missed", "screenshot_attempt", "attachment_opened", "attachment_downloaded"].iter().map(|k| (*k).to_owned()).collect();
            let rows = sqlx::query(
                "WITH target AS (SELECT id, (deleted_for_all_at IS NOT NULL) AS was_deleted FROM channel_messages \
                                  WHERE id = ANY($1::uuid[]) AND channel_id = $2 AND org_id = $3 \
                                    AND ($4::boolean OR sender_id = $5) AND kind = ANY($6::text[]) FOR UPDATE), \
                      upd AS (UPDATE channel_messages m SET deleted_for_all_at = COALESCE(m.deleted_for_all_at, now()), \
                                     deleted_by = COALESCE(m.deleted_by, $5), pinned_at = NULL, pinned_by = NULL \
                                FROM target t WHERE m.id = t.id) \
                 SELECT t.id, t.was_deleted FROM target t",
            )
            .bind(ids)
            .bind(channel)
            .bind(org)
            .bind(is_manager)
            .bind(caller)
            .bind(&client_kinds)
            .fetch_all(tx.conn())
            .await?;
            let mut found: Vec<(Uuid, bool)> = Vec::with_capacity(rows.len());
            for row in &rows {
                found.push((row.try_get("id")?, row.try_get("was_deleted")?));
            }
            let (mut deleted, mut skipped) = (Vec::new(), Vec::new());
            for id in ids {
                if found.iter().any(|(found_id, _)| found_id == id) {
                    deleted.push(id.to_string());
                } else {
                    skipped.push(id.to_string());
                }
            }
            let members = channel_member_ids(&mut tx, channel).await?;
            let events: Vec<ChannelMessageDeleted> = found
                .iter()
                .filter(|(_, was)| !was)
                .map(|(id, _)| ChannelMessageDeleted {
                    kind_type: TYPE_CHANNEL_MESSAGE_DELETED.to_owned(),
                    event_id: Uuid::now_v7().to_string(),
                    org_id: org.to_string(),
                    occurred_at: now_iso(),
                    channel_id: channel.to_string(),
                    message_id: id.to_string(),
                    deleted_by: caller.to_string(),
                    members: members.iter().map(Uuid::to_string).collect(),
                })
                .collect();
            insert_outbox_batch(&mut tx, &channel.to_string(), &events).await?;
            tx.commit().await?;
            Ok(BulkDeleteResult { deleted, skipped })
        })
        .await
    }

    /// `ChannelStarredMessages` (`GET /channels/{id}/starred`): the caller's starred, still-visible messages of a channel,
    /// newest star first (cap 200).
    pub async fn channel_starred_messages(
        &self,
        org: Uuid,
        channel: Uuid,
        caller: Uuid,
    ) -> Result<Vec<ChannelMessageDto>, StoreError> {
        let mut tx = self.begin_org(org).await?;
        require_channel_member(&mut tx, org, channel, caller).await?;
        let sql = format!(
            "SELECT m.id, m.channel_id, m.seq, m.sender_id, COALESCE(up.username, '') AS username, \
                    COALESCE(up.display_name, '') AS display_name, m.body, m.body_enc, \
                    to_char(m.created_at AT TIME ZONE 'UTC', {MS}) AS created, m.kind, m.is_forward, m.forward_platform, \
                    (m.pinned_at IS NOT NULL) AS pinned, m.reply_to_id \
               FROM message_stars st JOIN channel_messages m ON m.id = st.message_id \
               LEFT JOIN user_projection up ON up.user_id = m.sender_id \
              WHERE st.user_id = $1 AND m.channel_id = $2 AND m.deleted_for_all_at IS NULL \
                AND NOT EXISTS (SELECT 1 FROM message_hides h WHERE h.message_id = m.id AND h.user_id = $1) \
              ORDER BY st.created_at DESC LIMIT $3"
        );
        let rows = sqlx::query(&sql)
            .bind(caller)
            .bind(channel)
            .bind(STAR_LIST_CAP)
            .fetch_all(tx.conn())
            .await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in &rows {
            let enc: Option<Vec<u8>> = row.try_get("body_enc")?;
            let plain: Option<String> = row.try_get("body")?;
            let body = crypto_boundary::decrypt_column(
                &self.cryptor,
                &mut tx,
                &org.to_string(),
                enc.as_deref(),
                plain,
            )
            .await?;
            let kind: String = row.try_get("kind")?;
            out.push(ChannelMessageDto {
                id: row.try_get::<Uuid, _>("id")?.to_string(),
                channel_id: row.try_get::<Uuid, _>("channel_id")?.to_string(),
                seq: row.try_get("seq")?,
                sender_id: row.try_get::<Uuid, _>("sender_id")?.to_string(),
                sender_username: row.try_get("username")?,
                sender_display_name: row.try_get("display_name")?,
                body,
                created_at: row.try_get("created")?,
                kind: if kind == KIND_TEXT {
                    String::new()
                } else {
                    kind
                },
                is_forward: row.try_get("is_forward")?,
                forward_platform: row
                    .try_get::<Option<String>, _>("forward_platform")?
                    .unwrap_or_default(),
                deleted_for_all: false,
                pinned: row.try_get("pinned")?,
                reply_to_id: row
                    .try_get::<Option<Uuid>, _>("reply_to_id")?
                    .map(|r| r.to_string())
                    .unwrap_or_default(),
                // Go's starred reader does not select task_id.
                task_id: String::new(),
            });
        }
        tx.commit().await?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seen_by_json_shapes() {
        let page = SeenBy {
            message_id: "m".into(),
            status: "unseen".into(),
            seen_count: 1,
            eligible_count: 3,
            members: vec![SeenMember {
                user_id: "u".into(),
                name: "N".into(),
                read_at: String::new(),
            }],
            has_more: false,
        };
        assert_eq!(
            serde_json::to_string(&page).unwrap(),
            r#"{"messageId":"m","status":"unseen","seenCount":1,"eligibleCount":3,"members":[{"userId":"u","name":"N"}],"hasMore":false}"#
        );
    }

    #[test]
    fn seen_count_json_keys() {
        let count = SeenCount {
            message_id: "m".into(),
            seen_count: 0,
            eligible_count: 0,
        };
        assert_eq!(
            serde_json::to_string(&count).unwrap(),
            r#"{"messageId":"m","seenCount":0,"eligibleCount":0}"#
        );
    }
}
