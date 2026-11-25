//! Channel reads: ports of `channels_read.go` (`ListChannels`, `ChannelMessages`).
//!
//! Quirk reproduced on purpose: a deleted-for-everyone channel message is returned as a tombstone WITHOUT its `kind`
//! (the Go code `continue`s before assigning it), unlike the 1:1 reader.
//!
//! NOT ported: `/channels/open`, `/channels/mine`, rename/delete, roster/roles, receipts, pins, stars, reactions, clear.
//!
//! STATUS: written without a compiler; never compiled or executed.

use serde::Serialize;
use sqlx::Row;
use uuid::Uuid;

use super::channels::require_channel_member;
use super::dm_reads::{before_seq_or_newest, clamp_message_page};
use super::{KIND_TEXT, Store};
use crate::apierror::StoreError;
use crate::crypto_boundary;

fn iso(column: &str) -> String {
    format!("to_char({column} AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')")
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// `ChannelDTO` (declaration order and omit rules of `store.go`).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ChannelDto {
    pub id: String,
    pub name: String,
    #[serde(rename = "memberCount")]
    pub member_count: i64,
    #[serde(rename = "lastMessage")]
    pub last_message: Option<String>,
    #[serde(rename = "lastMessageAt")]
    pub last_message_at: Option<String>,
    #[serde(rename = "lastMessageSender", skip_serializing_if = "String::is_empty")]
    pub last_message_sender: String,
    #[serde(
        rename = "lastMessageSenderId",
        skip_serializing_if = "String::is_empty"
    )]
    pub last_message_sender_id: String,
    pub cleared: bool,
    pub unread: i64,
    #[serde(rename = "isLocked")]
    pub is_locked: bool,
    #[serde(rename = "iAmMember")]
    pub i_am_member: bool,
    #[serde(rename = "createdBy")]
    pub created_by: String,
    #[serde(rename = "myRole")]
    pub my_role: String,
}

/// `ChannelMessageDTO`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ChannelMessageDto {
    pub id: String,
    #[serde(rename = "channelId")]
    pub channel_id: String,
    pub seq: i64,
    #[serde(rename = "senderId")]
    pub sender_id: String,
    #[serde(rename = "senderUsername")]
    pub sender_username: String,
    #[serde(rename = "senderDisplayName", skip_serializing_if = "String::is_empty")]
    pub sender_display_name: String,
    pub body: String,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[serde(rename = "isForward", skip_serializing_if = "is_false")]
    pub is_forward: bool,
    #[serde(rename = "forwardPlatform", skip_serializing_if = "String::is_empty")]
    pub forward_platform: String,
    #[serde(rename = "deletedForAll", skip_serializing_if = "is_false")]
    pub deleted_for_all: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub pinned: bool,
    #[serde(rename = "replyToId", skip_serializing_if = "String::is_empty")]
    pub reply_to_id: String,
    #[serde(rename = "taskId", skip_serializing_if = "String::is_empty")]
    pub task_id: String,
}

impl Store {
    /// `ListChannels`: the channels the caller belongs to, newest activity first, with member count, the preview of the
    /// newest message the caller can still see, unread count and the caller's role.
    pub async fn list_channels(
        &self,
        org: Uuid,
        caller: Uuid,
    ) -> Result<Vec<ChannelDto>, StoreError> {
        let mut tx = self.begin_org(org).await?;
        let sql = format!(
            "WITH mine AS (SELECT channel_id, role, last_read_seq FROM channel_members WHERE user_id = $2), \
                  counts AS (SELECT cm.channel_id, count(*) AS n FROM channel_members cm \
                               JOIN mine ON mine.channel_id = cm.channel_id GROUP BY cm.channel_id) \
             SELECT c.id, c.name, COALESCE(counts.n, 0) AS member_count, lm.body, lm.body_enc, {last_at} AS last_at, \
                    COALESCE(NULLIF(up.display_name, ''), up.username, '') AS last_sender, \
                    (lm.body IS NULL AND lm.body_enc IS NULL AND c.last_msg_at IS NOT NULL) AS cleared, \
                    c.is_locked, c.created_by, mine.role, \
                    COALESCE((SELECT count(*) FROM channel_messages m2 WHERE m2.channel_id = c.id AND m2.sender_id <> $2 \
                               AND m2.seq > mine.last_read_seq \
                               AND NOT EXISTS (SELECT 1 FROM message_hides h WHERE h.message_id = m2.id AND h.user_id = $2)), 0) AS unread, \
                    lm.sender_id AS last_sender_id \
               FROM channels c \
               JOIN mine ON mine.channel_id = c.id \
               LEFT JOIN counts ON counts.channel_id = c.id \
               LEFT JOIN LATERAL (SELECT body, body_enc, sender_id FROM channel_messages m \
                                   WHERE m.channel_id = c.id AND m.deleted_for_all_at IS NULL \
                                     AND NOT EXISTS (SELECT 1 FROM message_hides h WHERE h.message_id = m.id AND h.user_id = $2) \
                                   ORDER BY m.seq DESC LIMIT 1) lm ON true \
               LEFT JOIN user_projection up ON up.user_id = lm.sender_id \
              WHERE c.org_id = $1 \
              ORDER BY c.last_msg_at DESC NULLS LAST, c.created_at DESC",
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
                unread: row.try_get("unread")?,
                is_locked: row.try_get("is_locked")?,
                i_am_member: true,
                created_by: row
                    .try_get::<Option<Uuid>, _>("created_by")?
                    .map(|id| id.to_string())
                    .unwrap_or_default(),
                my_role: row
                    .try_get::<Option<String>, _>("role")?
                    .unwrap_or_default(),
            });
        }
        tx.commit().await?;
        Ok(out)
    }

    /// `ChannelMessages`: a page strictly before `before_seq`, oldest first; messages the caller hid are omitted.
    pub async fn channel_messages(
        &self,
        org: Uuid,
        channel: Uuid,
        caller: Uuid,
        before_seq: i64,
        limit: i64,
    ) -> Result<Vec<ChannelMessageDto>, StoreError> {
        let limit = clamp_message_page(limit);
        let before = before_seq_or_newest(before_seq);
        super::retry(|| async move {
            let mut tx = self.begin_org(org).await?;
            require_channel_member(&mut tx, org, channel, caller).await?;
            let sql = format!(
                "SELECT m.id, m.channel_id, m.seq, m.sender_id, COALESCE(up.username, '') AS username, \
                        COALESCE(up.display_name, '') AS display_name, m.body, m.body_enc, {created} AS created, m.kind, \
                        m.is_forward, m.forward_platform, (m.deleted_for_all_at IS NOT NULL) AS deleted, \
                        (m.pinned_at IS NOT NULL) AS pinned, m.reply_to_id, m.task_id \
                   FROM channel_messages m LEFT JOIN user_projection up ON up.user_id = m.sender_id \
                  WHERE m.channel_id = $1 AND m.seq < $2 \
                    AND NOT EXISTS (SELECT 1 FROM message_hides h WHERE h.message_id = m.id AND h.user_id = $4) \
                  ORDER BY m.seq DESC LIMIT $3",
                created = iso("m.created_at")
            );
            let rows = sqlx::query(&sql).bind(channel).bind(before).bind(limit).bind(caller).fetch_all(tx.conn()).await?;
            let mut out = Vec::with_capacity(rows.len());
            for row in &rows {
                let deleted: bool = row.try_get("deleted")?;
                let kind: String = row.try_get("kind")?;
                let body = if deleted {
                    String::new()
                } else {
                    let enc: Option<Vec<u8>> = row.try_get("body_enc")?;
                    let plain: Option<String> = row.try_get("body")?;
                    crypto_boundary::decrypt_column(&self.cryptor, &mut tx, &org.to_string(), enc.as_deref(), plain).await?
                };
                let optional = |name: &str| -> Result<String, StoreError> {
                    Ok(row.try_get::<Option<Uuid>, _>(name)?.map(|id| id.to_string()).unwrap_or_default())
                };
                out.push(ChannelMessageDto {
                    id: row.try_get::<Uuid, _>("id")?.to_string(),
                    channel_id: row.try_get::<Uuid, _>("channel_id")?.to_string(),
                    seq: row.try_get("seq")?,
                    sender_id: row.try_get::<Uuid, _>("sender_id")?.to_string(),
                    sender_username: row.try_get("username")?,
                    sender_display_name: row.try_get("display_name")?,
                    body,
                    created_at: row.try_get("created")?,
                    // The Go reader assigns `kind` only on the non-tombstone path.
                    kind: if deleted || kind == KIND_TEXT { String::new() } else { kind },
                    is_forward: row.try_get("is_forward")?,
                    forward_platform: row.try_get::<Option<String>, _>("forward_platform")?.unwrap_or_default(),
                    deleted_for_all: deleted,
                    pinned: row.try_get("pinned")?,
                    reply_to_id: optional("reply_to_id")?,
                    task_id: optional("task_id")?,
                });
            }
            out.reverse();
            tx.commit().await?;
            Ok(out)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_message_json_omits_defaults() {
        let dto = ChannelMessageDto {
            id: "i".into(),
            channel_id: "c".into(),
            seq: 1,
            sender_id: "s".into(),
            sender_username: "u".into(),
            sender_display_name: String::new(),
            body: "b".into(),
            created_at: "t".into(),
            kind: String::new(),
            is_forward: false,
            forward_platform: String::new(),
            deleted_for_all: false,
            pinned: false,
            reply_to_id: String::new(),
            task_id: String::new(),
        };
        assert_eq!(
            serde_json::to_string(&dto).unwrap(),
            r#"{"id":"i","channelId":"c","seq":1,"senderId":"s","senderUsername":"u","body":"b","createdAt":"t"}"#
        );
    }

    #[test]
    fn channel_dto_keeps_nulls_and_empty_strings_like_go() {
        let dto = ChannelDto {
            id: "i".into(),
            name: "n".into(),
            member_count: 2,
            last_message: None,
            last_message_at: None,
            last_message_sender: String::new(),
            last_message_sender_id: String::new(),
            cleared: false,
            unread: 0,
            is_locked: false,
            i_am_member: true,
            created_by: "u".into(),
            my_role: "member".into(),
        };
        assert_eq!(
            serde_json::to_string(&dto).unwrap(),
            r#"{"id":"i","name":"n","memberCount":2,"lastMessage":null,"lastMessageAt":null,"cleared":false,"unread":0,"isLocked":false,"iAmMember":true,"createdBy":"u","myRole":"member"}"#
        );
    }
}
