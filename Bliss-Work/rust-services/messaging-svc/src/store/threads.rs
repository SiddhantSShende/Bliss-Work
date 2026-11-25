//! Threads and task-linked chat: ports of `threads.go` (`GetThread`, `ListThreadMessages`, `IgnoreThread`),
//! `messages.go` (`ReplyToThread`, `replyToThreadForTask`, `ShareTaskToSelfChat`), `receipts.go` (`MarkReadThread`) and
//! `task_discussions.go` (`OpenTaskDiscussion`, `BulkTaskDiscussions`, `SendTaskDiscussionMessage`,
//! `SendChannelTaskMessage`).
//!
//! A task discussion is a pointer row (`task_discussions`) from a task to a DM conversation (and, once a message exists,
//! its thread) or to a channel; messages sent through it are tagged with `task_id` so the task card can show them.
//!
//! STATUS: written without a compiler; never compiled or executed.

use serde::Serialize;
use sqlx::Row;
use uuid::Uuid;

use super::channels::ChannelSendResult;
use super::channels::{channel_member_ids, require_channel_member};
use super::dm::{ReplyTarget, SendOptions, SendResult};
use super::dm_reads::{MessageDto, before_seq_or_newest, message_select, read_message};
use super::{KIND_TEXT, Store, retry};
use crate::apierror::StoreError;
use crate::crypto_boundary;
use crate::events::{
    ChannelMessageCreated, ConversationIgnored, MessageRead, TYPE_CHANNEL_MESSAGE_CREATED,
    TYPE_CONVERSATION_IGNORED, TYPE_MESSAGE_READ,
};
use crate::outbox::{insert_outbox, now_iso};

pub const DEFAULT_THREAD_PAGE: i64 = 12;
pub const MAX_THREAD_PAGE: i64 = 50;

/// `ThreadDTO`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ThreadDto {
    #[serde(rename = "threadId")]
    pub thread_id: String,
    #[serde(rename = "conversationId")]
    pub conversation_id: String,
    #[serde(rename = "rootMessageId")]
    pub root_message_id: String,
    #[serde(rename = "peerId")]
    pub peer_id: String,
    #[serde(rename = "peerUsername")]
    pub peer_username: String,
    #[serde(rename = "peerDisplayName", skip_serializing_if = "String::is_empty")]
    pub peer_display_name: String,
    #[serde(rename = "subjectPreview")]
    pub subject_preview: String,
    #[serde(rename = "lastEventAt")]
    pub last_event_at: String,
    #[serde(rename = "lastMessageSeq")]
    pub last_message_seq: i64,
    #[serde(rename = "unreadCount")]
    pub unread_count: i64,
    #[serde(rename = "myLastReadSeq")]
    pub my_last_read_seq: i64,
}

/// `TaskDiscussionDTO` (+ `unreadCount` for the bulk summary, which Go embeds FIRST then appends).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TaskDiscussionDto {
    pub id: String,
    #[serde(rename = "taskId")]
    pub task_id: String,
    pub kind: String,
    #[serde(rename = "conversationId", skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    #[serde(rename = "threadId", skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(rename = "channelId", skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<String>,
    #[serde(rename = "unreadCount", skip_serializing_if = "Option::is_none")]
    pub unread_count: Option<i64>,
}

/// `ErrTaskDiscussionTargetRequired`.
pub fn target_required() -> StoreError {
    StoreError::Validation("exactly one of peerId or channelId is required".to_owned())
}

impl Store {
    /// `GetThread`: a thread the caller is a member of, from the caller's point of view.
    pub async fn get_thread(
        &self,
        org: Uuid,
        caller: Uuid,
        thread: Uuid,
    ) -> Result<ThreadDto, StoreError> {
        let mut tx = self.begin_org(org).await?;
        let row = sqlx::query(
            "SELECT t.id, t.conversation_id, t.root_message_id, t.subject_preview, t.subject_preview_enc, \
                    to_char(t.last_event_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS last_at, \
                    t.last_message_seq, CASE WHEN t.sender_id = $2 THEN t.recipient_id ELSE t.sender_id END AS peer_id, \
                    COALESCE(up.username, '') AS peer_username, COALESCE(up.display_name, '') AS peer_display, \
                    COALESCE(tm.last_read_seq, 0) AS my_read \
               FROM threads t JOIN thread_members tm ON tm.thread_id = t.id AND tm.user_id = $2 \
               LEFT JOIN user_projection up ON up.user_id = (CASE WHEN t.sender_id = $2 THEN t.recipient_id ELSE t.sender_id END) \
              WHERE t.id = $1 AND t.org_id = $3",
        )
        .bind(thread)
        .bind(caller)
        .bind(org)
        .fetch_optional(tx.conn())
        .await?;
        let Some(row) = row else {
            return Err(StoreError::Forbidden);
        };
        let enc: Option<Vec<u8>> = row.try_get("subject_preview_enc")?;
        let plain: Option<String> = row.try_get("subject_preview")?;
        let subject = match (&enc, plain) {
            (Some(blob), _) => {
                crypto_boundary::decrypt_column(
                    &self.cryptor,
                    &mut tx,
                    &org.to_string(),
                    Some(blob.as_slice()),
                    None,
                )
                .await?
            }
            (None, plain) => plain.unwrap_or_default(),
        };
        let my_read: i64 = row.try_get("my_read")?;
        let unread: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM messages m WHERE m.thread_id = $1 AND m.sender_id <> $2 AND m.seq > $3 \
               AND NOT EXISTS (SELECT 1 FROM message_hides h WHERE h.message_id = m.id AND h.user_id = $2)",
        )
        .bind(thread)
        .bind(caller)
        .bind(my_read)
        .fetch_one(tx.conn())
        .await?;
        let dto = ThreadDto {
            thread_id: row.try_get::<Uuid, _>("id")?.to_string(),
            conversation_id: row.try_get::<Uuid, _>("conversation_id")?.to_string(),
            root_message_id: row.try_get::<Uuid, _>("root_message_id")?.to_string(),
            peer_id: row.try_get::<Uuid, _>("peer_id")?.to_string(),
            peer_username: row.try_get("peer_username")?,
            peer_display_name: row.try_get("peer_display")?,
            subject_preview: subject,
            last_event_at: row.try_get("last_at")?,
            last_message_seq: row.try_get("last_message_seq")?,
            unread_count: unread,
            my_last_read_seq: my_read,
        };
        tx.commit().await?;
        Ok(dto)
    }

    /// `ListThreadMessages`: a page strictly before `before_seq`, oldest first (default 12, max 50).
    pub async fn list_thread_messages(
        &self,
        org: Uuid,
        caller: Uuid,
        thread: Uuid,
        before_seq: i64,
        limit: i64,
    ) -> Result<Vec<MessageDto>, StoreError> {
        let limit = if limit <= 0 || limit > MAX_THREAD_PAGE {
            DEFAULT_THREAD_PAGE
        } else {
            limit
        };
        let before = before_seq_or_newest(before_seq);
        let mut tx = self.begin_org(org).await?;
        let present: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM thread_members WHERE thread_id = $1 AND user_id = $2)",
        )
        .bind(thread)
        .bind(caller)
        .fetch_one(tx.conn())
        .await?;
        if !present {
            return Err(StoreError::Forbidden);
        }
        let sql = format!(
            "{} WHERE m.thread_id = $1 AND m.seq < $2 AND (m.sender_id <> $3 OR m.sender_dismissed_at IS NULL) \
               AND NOT EXISTS (SELECT 1 FROM message_hides h WHERE h.message_id = m.id AND h.user_id = $3) \
             ORDER BY m.seq DESC LIMIT $4",
            message_select()
        );
        let rows = sqlx::query(&sql)
            .bind(thread)
            .bind(before)
            .bind(caller)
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
        // Go's ListThreadMessages does NOT reverse (unlike ListMessages): newest first.
        tx.commit().await?;
        Ok(out)
    }

    async fn thread_conversation(&self, org: Uuid, thread: Uuid) -> Result<Uuid, StoreError> {
        let mut tx = self.begin_org(org).await?;
        let found: Option<Uuid> =
            sqlx::query_scalar("SELECT conversation_id FROM threads WHERE id = $1 AND org_id = $2")
                .bind(thread)
                .bind(org)
                .fetch_optional(tx.conn())
                .await?;
        tx.commit().await?;
        found.ok_or(StoreError::Forbidden)
    }

    /// `ReplyToThread`: into a specific thread, optionally under a parent message (no most-recent-thread fallback).
    pub async fn reply_to_thread(
        &self,
        org: Uuid,
        sender: Uuid,
        thread: Uuid,
        parent: Option<Uuid>,
        body: &str,
        client_msg_id: Uuid,
        reply_to_id: Option<Uuid>,
    ) -> Result<SendResult, StoreError> {
        let conversation = self.thread_conversation(org, thread).await?;
        let target = ReplyTarget {
            known_thread: Some(thread),
            parent_message: parent,
            most_recent_fallback: false,
        };
        self.reply_impl(
            org,
            sender,
            conversation,
            body,
            client_msg_id,
            reply_to_id,
            "",
            None,
            None,
            target,
        )
        .await
    }

    /// `ShareTaskToSelfChat`: Notes to Self, tagged with a task id.
    pub async fn share_task_to_self_chat(
        &self,
        org: Uuid,
        caller: Uuid,
        task: Uuid,
        body: &str,
        client_msg_id: Uuid,
        reply_to_id: Option<Uuid>,
    ) -> Result<SendResult, StoreError> {
        let conversation = self.open_self_chat(org, caller).await?;
        let target = ReplyTarget {
            known_thread: None,
            parent_message: None,
            most_recent_fallback: true,
        };
        self.reply_impl(
            org,
            caller,
            conversation,
            body,
            client_msg_id,
            reply_to_id,
            "",
            None,
            Some(task),
            target,
        )
        .await
    }

    /// `IgnoreThread`: hide the thread for both parties and tell them.
    pub async fn ignore_thread(
        &self,
        org: Uuid,
        caller: Uuid,
        thread: Uuid,
    ) -> Result<(), StoreError> {
        retry(|| async move {
            let mut tx = self.begin_org(org).await?;
            let row = sqlx::query(
                "SELECT org_id, conversation_id, sender_id, recipient_id, last_message_seq FROM threads WHERE id = $1",
            )
            .bind(thread)
            .fetch_optional(tx.conn())
            .await?;
            let Some(row) = row else { return Err(StoreError::Forbidden) };
            let (thread_org, conversation, sender, recipient): (Uuid, Uuid, Uuid, Uuid) = (
                row.try_get("org_id")?,
                row.try_get("conversation_id")?,
                row.try_get("sender_id")?,
                row.try_get("recipient_id")?,
            );
            let last_seq: i64 = row.try_get("last_message_seq")?;
            if thread_org != org || (caller != sender && caller != recipient) {
                return Err(StoreError::Forbidden);
            }
            sqlx::query("UPDATE thread_members SET hidden_for_owner = true, hidden_at = now() WHERE thread_id = $1")
                .bind(thread)
                .execute(tx.conn())
                .await?;
            sqlx::query(
                "UPDATE inbox_items SET hidden_for_owner = true, updated_at = now() \
                  WHERE owner_user_id = ANY($2::uuid[]) AND item_kind = 'THREAD' AND ref_id = $1",
            )
            .bind(thread)
            .bind(vec![sender, recipient])
            .execute(tx.conn())
            .await?;
            let event = ConversationIgnored {
                kind_type: TYPE_CONVERSATION_IGNORED.to_owned(),
                event_id: Uuid::now_v7().to_string(),
                org_id: org.to_string(),
                occurred_at: now_iso(),
                conversation_id: conversation.to_string(),
                ignored_by: caller.to_string(),
                members: vec![sender.to_string(), recipient.to_string()],
                at_seq: last_seq,
                thread_id: Some(thread.to_string()),
            };
            insert_outbox(&mut tx, &conversation.to_string(), &event).await?;
            tx.commit().await?;
            Ok(())
        })
        .await
    }

    /// `MarkReadThread`: the thread twin of `mark_read` (thread cursor, THREAD unread to 0, `read_at` backfill, and a
    /// `message.read` that names the thread).
    pub async fn mark_read_thread(
        &self,
        org: Uuid,
        caller: Uuid,
        thread: Uuid,
        up_to_seq: i64,
    ) -> Result<(), StoreError> {
        retry(|| async move {
            let mut tx = self.begin_org(org).await?;
            let row = sqlx::query("SELECT org_id, conversation_id, sender_id, recipient_id FROM threads WHERE id = $1")
                .bind(thread)
                .fetch_optional(tx.conn())
                .await?;
            let Some(row) = row else { return Err(StoreError::Forbidden) };
            let (thread_org, conversation, sender, recipient): (Uuid, Uuid, Uuid, Uuid) = (
                row.try_get("org_id")?,
                row.try_get("conversation_id")?,
                row.try_get("sender_id")?,
                row.try_get("recipient_id")?,
            );
            if thread_org != org || (caller != sender && caller != recipient) {
                return Err(StoreError::Forbidden);
            }
            let peer = if caller == sender { recipient } else { sender };
            let previous: Option<i64> =
                sqlx::query_scalar("SELECT last_read_seq FROM thread_members WHERE thread_id = $1 AND user_id = $2 FOR UPDATE")
                    .bind(thread)
                    .bind(caller)
                    .fetch_optional(tx.conn())
                    .await?;
            let previous = previous.ok_or(StoreError::Forbidden)?;
            let ceiling: i64 = sqlx::query_scalar("SELECT seq_counter FROM conversations WHERE id = $1")
                .bind(conversation)
                .fetch_optional(tx.conn())
                .await?
                .ok_or(StoreError::Forbidden)?;
            let up_to = up_to_seq.min(ceiling);
            let previous = previous.min(ceiling);
            sqlx::query(
                "UPDATE thread_members SET last_read_seq = LEAST(GREATEST(last_read_seq, $3), $4) WHERE thread_id = $1 AND user_id = $2",
            )
            .bind(thread)
            .bind(caller)
            .bind(up_to)
            .bind(ceiling)
            .execute(tx.conn())
            .await?;
            sqlx::query(
                "UPDATE inbox_items SET unread_count = 0, updated_at = now() \
                  WHERE owner_user_id = $1 AND item_kind = 'THREAD' AND ref_id = $2",
            )
            .bind(caller)
            .bind(thread)
            .execute(tx.conn())
            .await?;
            sqlx::query(
                "INSERT INTO message_delivery (message_id, recipient_id, delivered_at, read_at) \
                 SELECT m.id, $2, COALESCE(md.delivered_at, now()), now() FROM messages m \
                   LEFT JOIN message_delivery md ON md.message_id = m.id AND md.recipient_id = $2 \
                  WHERE m.thread_id = $1 AND m.sender_id <> $2 AND m.seq > $4 AND m.seq <= $3 \
                 ON CONFLICT (message_id, recipient_id) DO UPDATE SET \
                    read_at = COALESCE(message_delivery.read_at, EXCLUDED.read_at), \
                    delivered_at = COALESCE(message_delivery.delivered_at, EXCLUDED.delivered_at) \
                  WHERE message_delivery.read_at IS NULL OR message_delivery.delivered_at IS NULL",
            )
            .bind(thread)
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
                thread_id: Some(thread.to_string()),
            };
            insert_outbox(&mut tx, &conversation.to_string(), &event).await?;
            tx.commit().await?;
            Ok(())
        })
        .await
    }

    /// `OpenTaskDiscussion`: exactly one of `peer` / `channel`.
    pub async fn open_task_discussion(
        &self,
        org: Uuid,
        caller: Uuid,
        task: Uuid,
        peer: Option<Uuid>,
        channel: Option<Uuid>,
    ) -> Result<TaskDiscussionDto, StoreError> {
        match (peer, channel) {
            (Some(_), Some(_)) | (None, None) => Err(target_required()),
            (Some(peer), None) => self.open_task_discussion_dm(org, caller, task, peer).await,
            (None, Some(channel)) => {
                self.open_task_discussion_channel(org, caller, task, channel)
                    .await
            }
        }
    }

    async fn open_task_discussion_dm(
        &self,
        org: Uuid,
        caller: Uuid,
        task: Uuid,
        peer: Uuid,
    ) -> Result<TaskDiscussionDto, StoreError> {
        let conversation = self.open_conversation(org, caller, peer).await?;
        let mut tx = self.begin_org(org).await?;
        sqlx::query(
            "INSERT INTO task_discussions (id, org_id, task_id, kind, conversation_id, created_by) VALUES ($1, $2, $3, 'DM', $4, $5) \
             ON CONFLICT (task_id, conversation_id) WHERE kind = 'DM' DO NOTHING",
        )
        .bind(Uuid::now_v7())
        .bind(org)
        .bind(task)
        .bind(conversation)
        .bind(caller)
        .execute(tx.conn())
        .await?;
        let row = sqlx::query("SELECT id, thread_id FROM task_discussions WHERE task_id = $1 AND conversation_id = $2 AND kind = 'DM'")
            .bind(task)
            .bind(conversation)
            .fetch_one(tx.conn())
            .await?;
        let dto = TaskDiscussionDto {
            id: row.try_get::<Uuid, _>("id")?.to_string(),
            task_id: task.to_string(),
            kind: "DM".to_owned(),
            conversation_id: Some(conversation.to_string()),
            thread_id: row
                .try_get::<Option<Uuid>, _>("thread_id")?
                .map(|t| t.to_string()),
            channel_id: None,
            unread_count: None,
        };
        tx.commit().await?;
        Ok(dto)
    }

    async fn open_task_discussion_channel(
        &self,
        org: Uuid,
        caller: Uuid,
        task: Uuid,
        channel: Uuid,
    ) -> Result<TaskDiscussionDto, StoreError> {
        let mut tx = self.begin_org(org).await?;
        require_channel_member(&mut tx, org, channel, caller).await?;
        sqlx::query(
            "INSERT INTO task_discussions (id, org_id, task_id, kind, channel_id, created_by) VALUES ($1, $2, $3, 'CHANNEL', $4, $5) \
             ON CONFLICT (task_id, channel_id) WHERE kind = 'CHANNEL' DO NOTHING",
        )
        .bind(Uuid::now_v7())
        .bind(org)
        .bind(task)
        .bind(channel)
        .bind(caller)
        .execute(tx.conn())
        .await?;
        let id: Uuid = sqlx::query_scalar("SELECT id FROM task_discussions WHERE task_id = $1 AND channel_id = $2 AND kind = 'CHANNEL'")
            .bind(task)
            .bind(channel)
            .fetch_one(tx.conn())
            .await?;
        tx.commit().await?;
        Ok(TaskDiscussionDto {
            id: id.to_string(),
            task_id: task.to_string(),
            kind: "CHANNEL".to_owned(),
            conversation_id: None,
            thread_id: None,
            channel_id: Some(channel.to_string()),
            unread_count: None,
        })
    }

    /// `BulkTaskDiscussions`: unread counts for a list of tasks (DM discussions first, then channel ones).
    pub async fn bulk_task_discussions(
        &self,
        org: Uuid,
        caller: Uuid,
        tasks: &[Uuid],
    ) -> Result<Vec<TaskDiscussionDto>, StoreError> {
        if tasks.is_empty() {
            return Ok(Vec::new());
        }
        let mut tx = self.begin_org(org).await?;
        let mut out = Vec::new();
        for row in sqlx::query(
            "SELECT td.id, td.task_id, td.conversation_id, td.thread_id, \
                    COALESCE((SELECT count(*) FROM messages m WHERE m.thread_id = td.thread_id AND m.sender_id <> $3 \
                               AND m.seq > COALESCE(tm.last_read_seq, 0)), 0) AS unread \
               FROM task_discussions td \
               JOIN conversation_members cm ON cm.conversation_id = td.conversation_id AND cm.user_id = $3 \
               LEFT JOIN thread_members tm ON tm.thread_id = td.thread_id AND tm.user_id = $3 \
              WHERE td.org_id = $1 AND td.kind = 'DM' AND td.task_id = ANY($2::uuid[])",
        )
        .bind(org)
        .bind(tasks)
        .bind(caller)
        .fetch_all(tx.conn())
        .await?
        {
            out.push(TaskDiscussionDto {
                id: row.try_get::<Uuid, _>("id")?.to_string(),
                task_id: row.try_get::<Uuid, _>("task_id")?.to_string(),
                kind: "DM".to_owned(),
                conversation_id: row.try_get::<Option<Uuid>, _>("conversation_id")?.map(|c| c.to_string()),
                thread_id: row.try_get::<Option<Uuid>, _>("thread_id")?.map(|t| t.to_string()),
                channel_id: None,
                unread_count: Some(row.try_get("unread")?),
            });
        }
        for row in sqlx::query(
            "SELECT td.id, td.task_id, td.channel_id, \
                    COALESCE((SELECT count(*) FROM channel_messages cmsg WHERE cmsg.channel_id = td.channel_id \
                               AND cmsg.task_id = td.task_id AND cmsg.sender_id <> $3 AND cmsg.seq > cm.last_read_seq), 0) AS unread \
               FROM task_discussions td JOIN channel_members cm ON cm.channel_id = td.channel_id AND cm.user_id = $3 \
              WHERE td.org_id = $1 AND td.kind = 'CHANNEL' AND td.task_id = ANY($2::uuid[])",
        )
        .bind(org)
        .bind(tasks)
        .bind(caller)
        .fetch_all(tx.conn())
        .await?
        {
            out.push(TaskDiscussionDto {
                id: row.try_get::<Uuid, _>("id")?.to_string(),
                task_id: row.try_get::<Uuid, _>("task_id")?.to_string(),
                kind: "CHANNEL".to_owned(),
                conversation_id: None,
                thread_id: None,
                channel_id: row.try_get::<Option<Uuid>, _>("channel_id")?.map(|c| c.to_string()),
                unread_count: Some(row.try_get("unread")?),
            });
        }
        tx.commit().await?;
        Ok(out)
    }

    /// `SendTaskDiscussionMessage`: through the discussion's thread when it has one, else a fresh send that then records
    /// the thread on the discussion (best effort, like Go).
    pub async fn send_task_discussion_message(
        &self,
        org: Uuid,
        caller: Uuid,
        task: Uuid,
        peer: Uuid,
        body: &str,
        client_msg_id: Uuid,
        reply_to_id: Option<Uuid>,
    ) -> Result<SendResult, StoreError> {
        let discussion = self
            .open_task_discussion_dm(org, caller, task, peer)
            .await?;
        if let Some(thread) = discussion
            .thread_id
            .as_deref()
            .and_then(|t| Uuid::parse_str(t).ok())
        {
            let conversation = self.thread_conversation(org, thread).await?;
            let target = ReplyTarget {
                known_thread: Some(thread),
                parent_message: None,
                most_recent_fallback: false,
            };
            return self
                .reply_impl(
                    org,
                    caller,
                    conversation,
                    body,
                    client_msg_id,
                    reply_to_id,
                    "",
                    None,
                    Some(task),
                    target,
                )
                .await;
        }
        let options = SendOptions {
            reply_to_id,
            task_id: Some(task),
            ..SendOptions::default()
        };
        let result = self
            .send_message(org, caller, peer, body, client_msg_id, &options)
            .await?;
        if let (Ok(thread), Ok(id)) = (
            Uuid::parse_str(&result.thread_id),
            Uuid::parse_str(&discussion.id),
        ) {
            let linked = async {
                let mut tx = self.begin_org(org).await?;
                sqlx::query("UPDATE task_discussions SET thread_id = $2 WHERE id = $1 AND thread_id IS NULL")
                    .bind(id)
                    .bind(thread)
                    .execute(tx.conn())
                    .await?;
                tx.commit().await?;
                Ok::<(), StoreError>(())
            }
            .await;
            let _ = linked; // best effort: the next send finds the thread through the pointer or creates it again
        }
        Ok(result)
    }

    /// `SendChannelTaskMessage`: a plain channel message tagged with `task_id` (never an attachment/screenshot kind).
    pub async fn send_channel_task_message(
        &self,
        org: Uuid,
        caller: Uuid,
        task: Uuid,
        channel: Uuid,
        body: &str,
        client_msg_id: Uuid,
        reply_to_id: Option<Uuid>,
    ) -> Result<ChannelSendResult, StoreError> {
        self.open_task_discussion_channel(org, caller, task, channel)
            .await?;
        retry(|| async move {
            let mut tx = self.begin_org(org).await?;
            require_channel_member(&mut tx, org, channel, caller).await?;
            let blocked: bool =
                sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM channel_blocks WHERE channel_id = $1 AND user_id = $2)")
                    .bind(channel)
                    .bind(caller)
                    .fetch_one(tx.conn())
                    .await?;
            if blocked {
                return Err(StoreError::Forbidden);
            }
            let lookup = "SELECT id, seq FROM channel_messages WHERE channel_id = $1 AND sender_id = $2 AND client_msg_id = $3";
            if let Some(row) = sqlx::query(lookup).bind(channel).bind(caller).bind(client_msg_id).fetch_optional(tx.conn()).await? {
                tx.commit().await?;
                return Ok(ChannelSendResult { message_id: row.try_get::<Uuid, _>("id")?.to_string(), seq: row.try_get("seq")? });
            }
            let seq: i64 = sqlx::query_scalar(
                "UPDATE channels SET seq_counter = seq_counter + 1, last_msg_at = now() WHERE id = $1 RETURNING seq_counter",
            )
            .bind(channel)
            .fetch_one(tx.conn())
            .await?;
            let body_enc = crypto_boundary::encrypt(&self.cryptor, &mut tx, &org.to_string(), body).await?;
            let message_id = Uuid::now_v7();
            let inserted = sqlx::query(
                "INSERT INTO channel_messages (id, org_id, channel_id, seq, sender_id, body, body_enc, client_msg_id, kind, task_id, reply_to_id) \
                 VALUES ($1, $2, $3, $4, $5, NULL, $6, $7, $8, $9, $10) ON CONFLICT (channel_id, sender_id, client_msg_id) DO NOTHING",
            )
            .bind(message_id)
            .bind(org)
            .bind(channel)
            .bind(seq)
            .bind(caller)
            .bind(&body_enc)
            .bind(client_msg_id)
            .bind(KIND_TEXT)
            .bind(task)
            .bind(reply_to_id)
            .execute(tx.conn())
            .await?
            .rows_affected();
            if inserted == 0 {
                let row = sqlx::query(lookup).bind(channel).bind(caller).bind(client_msg_id).fetch_one(tx.conn()).await?;
                tx.commit().await?;
                return Ok(ChannelSendResult { message_id: row.try_get::<Uuid, _>("id")?.to_string(), seq: row.try_get("seq")? });
            }
            let members = channel_member_ids(&mut tx, channel).await?;
            let names = self.cached_user_names(&mut tx, org, caller).await?;
            let channel_name: String = sqlx::query_scalar("SELECT name FROM channels WHERE id = $1").bind(channel).fetch_one(tx.conn()).await?;
            let event = ChannelMessageCreated {
                kind_type: TYPE_CHANNEL_MESSAGE_CREATED.to_owned(),
                event_id: Uuid::now_v7().to_string(),
                org_id: org.to_string(),
                occurred_at: now_iso(),
                channel_id: channel.to_string(),
                message_id: message_id.to_string(),
                seq,
                sender_id: caller.to_string(),
                sender_username: names.username,
                body: body.to_owned(),
                members: members.iter().map(Uuid::to_string).collect(),
                sender_display_name: names.display_name,
                channel_name,
                kind: String::new(),
                is_forward: false,
                forward_platform: String::new(),
                reply_to_id: reply_to_id.map(|r| r.to_string()).unwrap_or_default(),
                task_id: Some(task.to_string()),
            };
            insert_outbox(&mut tx, &channel.to_string(), &event).await?;
            tx.commit().await?;
            Ok(ChannelSendResult { message_id: message_id.to_string(), seq })
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_discussion_json_matches_go_omissions() {
        let dm = TaskDiscussionDto {
            id: "i".into(),
            task_id: "t".into(),
            kind: "DM".into(),
            conversation_id: Some("c".into()),
            thread_id: None,
            channel_id: None,
            unread_count: None,
        };
        assert_eq!(
            serde_json::to_string(&dm).unwrap(),
            r#"{"id":"i","taskId":"t","kind":"DM","conversationId":"c"}"#
        );
        let summary = TaskDiscussionDto {
            unread_count: Some(2),
            ..dm
        };
        assert!(
            serde_json::to_string(&summary)
                .unwrap()
                .ends_with(r#","unreadCount":2}"#)
        );
    }

    #[test]
    fn exactly_one_target_is_required() {
        assert_eq!(
            target_required().to_string(),
            "exactly one of peerId or channelId is required"
        );
    }

    #[test]
    fn thread_page_defaults() {
        assert_eq!((DEFAULT_THREAD_PAGE, MAX_THREAD_PAGE), (12, 50));
    }
}
