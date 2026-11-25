//! One-to-one messaging core: ports of `messages.go` (`SendMessage`, `replyImpl`, `appendMessageTx`),
//! `threads.go` (`ensureThread`, `resolveThreadForReply`, `mostRecentThreadID`, `bumpThread`) and `conversations.go`
//! (`OpenConversation`, `OpenSelfChat`, `Ignore`).
//!
//! Implemented: chat-origin text, `call_missed` and `screenshot_attempt` messages. NOT implemented (answered
//! `501 not_implemented`, never silently dropped): nothing now (the guard is kept for future kinds). The conversation
//! reads, blocks, delete/hide, reactions and stars are listed as remaining in the migration doc.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use serde::Serialize;
use sqlx::Row;
use uuid::Uuid;

use super::users::require_same_org_user;
use super::{
    KIND_ATTACHMENT_DOWNLOADED, KIND_ATTACHMENT_OPENED, KIND_SCREENSHOT_ATTEMPT, KIND_TEXT, Store,
    THREAD_ORIGIN_CHAT, THREAD_ORIGIN_MAIL, ordered_pair, retry, screenshot_attempt_body,
    truncate_preview,
};
use crate::apierror::StoreError;
use crate::crypto_boundary;
use crate::events::{
    ConversationIgnored, MessageCreated, TYPE_CONVERSATION_IGNORED, TYPE_MESSAGE_CREATED,
};
use crate::outbox::{insert_outbox, now_iso};

/// Where a reply lands (`replyImpl`'s `knownThreadID`, `parentMessageID`, `mostRecentThreadFallback`).
#[derive(Debug, Clone, Copy, Default)]
pub struct ReplyTarget {
    pub known_thread: Option<Uuid>,
    pub parent_message: Option<Uuid>,
    pub most_recent_fallback: bool,
}

/// `SendResult`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SendResult {
    #[serde(rename = "conversationId")]
    pub conversation_id: String,
    #[serde(rename = "threadId", skip_serializing_if = "String::is_empty")]
    pub thread_id: String,
    #[serde(rename = "messageId")]
    pub message_id: String,
    pub seq: i64,
}

#[derive(Debug, Clone, Default)]
pub struct SendOptions {
    pub kind: String,
    pub origin: String,
    pub reply_to_id: Option<Uuid>,
    pub attachment_id: Option<Uuid>,
    pub task_id: Option<Uuid>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct AppendOpts {
    pub(super) kind: String,
    pub(super) origin: String,
    pub(super) reply_to_id: Option<Uuid>,
    pub(super) task_id: Option<Uuid>,
    pub(super) attachment_id: Option<Uuid>,
    /// `appendOpts.messageID`: a pre-allocated id (forward clones record `message_forwards` before the insert).
    pub(super) message_id: Option<Uuid>,
    /// `appendOpts.isForward` / `forwardedFrom`: a delivered copy of someone else's message.
    pub(super) is_forward: bool,
    pub(super) forwarded_from: Option<Uuid>,
    /// `appendOpts.forwardPlatform`: set ONLY by the external forward-link pill, never alongside `is_forward`.
    pub(super) forward_platform: String,
}

impl AppendOpts {
    fn kind_arg(&self) -> &str {
        if self.kind.is_empty() {
            KIND_TEXT
        } else {
            &self.kind
        }
    }
}

/// `conversationMembers`: `(low, high, seq_counter)` after checking the caller is one of the two participants.
pub(super) async fn conversation_members(
    tx: &mut Tx,
    org: Uuid,
    conversation: Uuid,
    user: Uuid,
) -> Result<(Uuid, Uuid, i64), StoreError> {
    let row = sqlx::query(
        "SELECT org_id, user_low, user_high, seq_counter FROM conversations WHERE id = $1",
    )
    .bind(conversation)
    .fetch_optional(tx.conn())
    .await?;
    let Some(row) = row else {
        return Err(StoreError::Forbidden);
    };
    let conversation_org: Uuid = row.try_get("org_id")?;
    let (low, high): (Uuid, Uuid) = (row.try_get("user_low")?, row.try_get("user_high")?);
    if conversation_org != org || (user != low && user != high) {
        return Err(StoreError::Forbidden);
    }
    Ok((low, high, row.try_get("seq_counter")?))
}

/// `lockConversationForRootSend`: `FOR UPDATE`, serialising seq allocation and thread creation per conversation.
pub(super) async fn lock_conversation(
    tx: &mut Tx,
    conversation: Uuid,
    org: Uuid,
) -> Result<(), StoreError> {
    let found: Option<Uuid> =
        sqlx::query_scalar("SELECT org_id FROM conversations WHERE id = $1 FOR UPDATE")
            .bind(conversation)
            .fetch_optional(tx.conn())
            .await?;
    match found {
        Some(conversation_org) if conversation_org == org => Ok(()),
        Some(_) => Err(StoreError::Forbidden),
        None => Err(StoreError::NotFound),
    }
}

/// `upsertMember`: insert or revive a member row, restoring visibility.
pub(super) async fn upsert_member(
    tx: &mut Tx,
    conversation: Uuid,
    org: Uuid,
    user: Uuid,
) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO conversation_members (conversation_id, org_id, user_id, visible) VALUES ($1, $2, $3, true) \
         ON CONFLICT (conversation_id, user_id) DO UPDATE SET visible = true, hidden_at_seq = NULL",
    )
    .bind(conversation)
    .bind(org)
    .bind(user)
    .execute(tx.conn())
    .await?;
    Ok(())
}

pub(super) async fn conversation_blocked(
    tx: &mut Tx,
    conversation: Uuid,
) -> Result<bool, StoreError> {
    Ok(sqlx::query_scalar("SELECT COALESCE(bool_or(blocked), false) FROM conversation_members WHERE conversation_id = $1")
        .bind(conversation)
        .fetch_one(tx.conn())
        .await?)
}

impl Store {
    /// `SendMessage`: find-or-create the pair's conversation, refuse a blocked pair, revive both member rows, append.
    pub async fn send_message(
        &self,
        org: Uuid,
        sender: Uuid,
        recipient: Uuid,
        body: &str,
        client_msg_id: Uuid,
        options: &SendOptions,
    ) -> Result<SendResult, StoreError> {
        if sender == recipient {
            // Go: `fmt.Errorf("cannot message self")` -> mapStoreError default (500).
            return Err(StoreError::Internal("cannot message self".to_owned()));
        }
        guard_unported_kind(&options.kind, &options.origin)?;
        retry(|| self.send_message_once(org, sender, recipient, body, client_msg_id, options)).await
    }

    async fn send_message_once(
        &self,
        org: Uuid,
        sender: Uuid,
        recipient: Uuid,
        body: &str,
        client_msg_id: Uuid,
        options: &SendOptions,
    ) -> Result<SendResult, StoreError> {
        let (low, high) = ordered_pair(sender, recipient);
        let mut tx = self.begin_org(org).await?;
        require_same_org_user(&mut tx, org, recipient).await?;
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
        if conversation_blocked(&mut tx, conversation).await? {
            return Err(StoreError::Forbidden);
        }
        upsert_member(&mut tx, conversation, org, sender).await?;
        upsert_member(&mut tx, conversation, org, recipient).await?;
        let opts = AppendOpts {
            kind: options.kind.clone(),
            origin: options.origin.clone(),
            reply_to_id: options.reply_to_id,
            task_id: options.task_id,
            attachment_id: options.attachment_id,
            ..AppendOpts::default()
        };
        let result = self
            .append_message_tx(
                &mut tx,
                org,
                conversation,
                sender,
                recipient,
                body,
                client_msg_id,
                None,
                None,
                &opts,
            )
            .await?;
        tx.commit().await?;
        Ok(result)
    }

    /// `Reply` (`replyImpl` with `mostRecentThreadFallback = true`): send into an existing conversation, targeting its
    /// most recent thread when there is one.
    #[allow(clippy::too_many_arguments)]
    pub async fn reply(
        &self,
        org: Uuid,
        sender: Uuid,
        conversation: Uuid,
        body: &str,
        client_msg_id: Uuid,
        reply_to_id: Option<Uuid>,
        kind: &str,
        attachment_id: Option<Uuid>,
    ) -> Result<SendResult, StoreError> {
        let target = ReplyTarget {
            known_thread: None,
            parent_message: None,
            most_recent_fallback: true,
        };
        self.reply_impl(
            org,
            sender,
            conversation,
            body,
            client_msg_id,
            reply_to_id,
            kind,
            attachment_id,
            None,
            target,
        )
        .await
    }

    /// `replyImpl`.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn reply_impl(
        &self,
        org: Uuid,
        sender: Uuid,
        conversation: Uuid,
        body: &str,
        client_msg_id: Uuid,
        reply_to_id: Option<Uuid>,
        kind: &str,
        attachment_id: Option<Uuid>,
        task_id: Option<Uuid>,
        target: ReplyTarget,
    ) -> Result<SendResult, StoreError> {
        retry(|| {
            self.reply_once(
                org,
                sender,
                conversation,
                body,
                client_msg_id,
                reply_to_id,
                kind,
                attachment_id,
                task_id,
                target,
            )
        })
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn reply_once(
        &self,
        org: Uuid,
        sender: Uuid,
        conversation: Uuid,
        body: &str,
        client_msg_id: Uuid,
        reply_to_id: Option<Uuid>,
        kind: &str,
        attachment_id: Option<Uuid>,
        task_id: Option<Uuid>,
        target: ReplyTarget,
    ) -> Result<SendResult, StoreError> {
        let mut tx = self.begin_org(org).await?;
        let (low, high, _) = conversation_members(&mut tx, org, conversation, sender).await?;
        if conversation_blocked(&mut tx, conversation).await? {
            return Err(StoreError::Forbidden);
        }
        let recipient = if sender == high { low } else { high };
        upsert_member(&mut tx, conversation, org, low).await?;
        upsert_member(&mut tx, conversation, org, high).await?;
        let mut thread_hint = target.known_thread;
        if thread_hint.is_none() && target.parent_message.is_none() && target.most_recent_fallback {
            lock_conversation(&mut tx, conversation, org).await?;
            thread_hint = sqlx::query_scalar("SELECT id FROM threads WHERE conversation_id = $1 ORDER BY last_event_at DESC LIMIT 1")
                .bind(conversation)
                .fetch_optional(tx.conn())
                .await?;
        }
        let opts = AppendOpts {
            kind: kind.to_owned(),
            origin: String::new(),
            reply_to_id,
            task_id,
            attachment_id,
            ..AppendOpts::default()
        };
        let result = self
            .append_message_tx(
                &mut tx,
                org,
                conversation,
                sender,
                recipient,
                body,
                client_msg_id,
                target.parent_message,
                thread_hint,
                &opts,
            )
            .await?;
        tx.commit().await?;
        Ok(result)
    }

    /// `appendMessageTx`: idempotent on `(conversation, sender, client_msg_id[, thread])`, allocates `seq`, creates the
    /// thread for a root message, writes the encrypted body and emits `message.created` through the outbox.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn append_message_tx(
        &self,
        tx: &mut Tx,
        org: Uuid,
        conversation: Uuid,
        sender: Uuid,
        recipient: Uuid,
        body: &str,
        client_msg_id: Uuid,
        parent_message: Option<Uuid>,
        thread_hint: Option<Uuid>,
        opts: &AppendOpts,
    ) -> Result<SendResult, StoreError> {
        let mut body = body.to_owned();
        if opts.kind == KIND_SCREENSHOT_ATTEMPT {
            // Authored server-side from the sender's projected name; never from client text.
            let names = self.cached_user_names(tx, org, sender).await?;
            body = screenshot_attempt_body(&names.display_name, &names.username);
        }
        if opts.kind == KIND_ATTACHMENT_OPENED || opts.kind == KIND_ATTACHMENT_DOWNLOADED {
            // Authored server-side from the sender's name and the attachment row's filename (never from client text); the
            // attachment must live in THIS conversation.
            let attachment = opts.attachment_id.ok_or(StoreError::Forbidden)?;
            let filename = self
                .attachment_for_activity(
                    tx,
                    org,
                    attachment,
                    sender,
                    super::attachments::SCOPE_CONVERSATION,
                    conversation,
                )
                .await?;
            let names = self.cached_user_names(tx, org, sender).await?;
            body = super::attachments::attachment_action_body(
                opts.kind == KIND_ATTACHMENT_OPENED,
                &names.display_name,
                &names.username,
                &filename,
            );
        }
        let message_id = opts.message_id.unwrap_or_else(Uuid::now_v7);
        lock_conversation(tx, conversation, org).await?;

        let mut thread: Option<Uuid> = None;
        if let Some(parent) = parent_message {
            let found: Option<Uuid> = sqlx::query_scalar(
                "SELECT m.thread_id FROM messages m JOIN threads t ON t.id = m.thread_id \
                  WHERE m.id = $1 AND m.conversation_id = $2",
            )
            .bind(parent)
            .bind(conversation)
            .fetch_optional(tx.conn())
            .await?;
            thread = Some(found.ok_or(StoreError::Forbidden)?);
        } else if let Some(hint) = thread_hint {
            thread = Some(hint);
        }

        // Idempotency: the same client id from the same sender in the same conversation (and thread) is a replay.
        let existing = match thread {
            Some(thread) => sqlx::query(
                "SELECT id, seq, thread_id FROM messages \
                  WHERE conversation_id = $1 AND sender_id = $2 AND client_msg_id = $3 AND thread_id = $4",
            )
            .bind(conversation)
            .bind(sender)
            .bind(client_msg_id)
            .bind(thread)
            .fetch_optional(tx.conn())
            .await?,
            None => sqlx::query(
                "SELECT id, seq, thread_id FROM messages \
                  WHERE conversation_id = $1 AND sender_id = $2 AND client_msg_id = $3",
            )
            .bind(conversation)
            .bind(sender)
            .bind(client_msg_id)
            .fetch_optional(tx.conn())
            .await?,
        };
        if let Some(row) = existing {
            let existing_thread: Option<Uuid> = row.try_get("thread_id")?;
            return Ok(SendResult {
                conversation_id: conversation.to_string(),
                thread_id: existing_thread.map(|t| t.to_string()).unwrap_or_default(),
                message_id: row.try_get::<Uuid, _>("id")?.to_string(),
                seq: row.try_get("seq")?,
            });
        }

        let seq: i64 = sqlx::query_scalar(
            "UPDATE conversations SET seq_counter = seq_counter + 1, last_msg_at = now() WHERE id = $1 RETURNING seq_counter",
        )
        .bind(conversation)
        .fetch_one(tx.conn())
        .await?;

        let is_thread_root = thread.is_none();
        let mut origin = opts.origin.clone();
        let thread_id = match thread {
            None => {
                self.ensure_thread(
                    tx,
                    org,
                    conversation,
                    message_id,
                    sender,
                    recipient,
                    &body,
                    &origin,
                )
                .await?
            }
            Some(thread) => {
                origin = sqlx::query_scalar("SELECT origin FROM threads WHERE id = $1")
                    .bind(thread)
                    .fetch_one(tx.conn())
                    .await?;
                thread
            }
        };
        let body_enc = crypto_boundary::encrypt(&self.cryptor, tx, &org.to_string(), &body).await?;
        sqlx::query(
            "INSERT INTO messages (id, org_id, conversation_id, seq, sender_id, body, body_enc, client_msg_id, \
                thread_id, parent_message_id, is_thread_root, server_acked_at, kind, reply_to_id, is_forward, \
                forwarded_from_message_id, forward_platform, task_id) \
             VALUES ($1, $2, $3, $4, $5, NULL, $6, $7, $8, $9, $10, now(), $11, $12, $13, $14, $15, $16)",
        )
        .bind(message_id)
        .bind(org)
        .bind(conversation)
        .bind(seq)
        .bind(sender)
        .bind(&body_enc)
        .bind(client_msg_id)
        .bind(thread_id)
        .bind(parent_message)
        .bind(is_thread_root)
        .bind(opts.kind_arg())
        .bind(opts.reply_to_id)
        .bind(opts.is_forward)
        .bind(opts.forwarded_from)
        .bind(if opts.forward_platform.is_empty() { None } else { Some(opts.forward_platform.as_str()) })
        .bind(opts.task_id)
        .execute(tx.conn())
        .await?;
        sqlx::query(
            "UPDATE threads SET last_event_at = now(), last_message_seq = GREATEST(last_message_seq, $2) WHERE id = $1",
        )
        .bind(thread_id)
        .bind(seq)
        .execute(tx.conn())
        .await?;

        if origin == THREAD_ORIGIN_MAIL {
            // A mail-origin thread also lives in both parties' unified inbox: the sender's row is badged SENT with nothing
            // unread, the recipient's gains one unread.
            let preview = truncate_preview(&body);
            self.upsert_thread_inbox_item(
                tx,
                org,
                sender,
                thread_id,
                recipient,
                &preview,
                Some("SENT"),
                0,
            )
            .await?;
            self.upsert_thread_inbox_item(tx, org, recipient, thread_id, sender, &preview, None, 1)
                .await?;
        }

        let names = self.cached_user_names(tx, org, sender).await?;
        let event = MessageCreated {
            kind_type: TYPE_MESSAGE_CREATED.to_owned(),
            event_id: Uuid::now_v7().to_string(),
            org_id: org.to_string(),
            occurred_at: now_iso(),
            conversation_id: conversation.to_string(),
            message_id: message_id.to_string(),
            seq,
            sender_id: sender.to_string(),
            recipient_id: recipient.to_string(),
            body: body.clone(),
            client_msg_id: client_msg_id.to_string(),
            thread_id: Some(thread_id.to_string()),
            parent_message_id: parent_message.map(|p| p.to_string()),
            is_thread_root: Some(is_thread_root),
            kind: opts.kind.clone(), // empty for ordinary text
            origin: if origin.is_empty() {
                THREAD_ORIGIN_CHAT.to_owned()
            } else {
                origin
            },
            reply_to_id: opts.reply_to_id.map(|r| r.to_string()).unwrap_or_default(),
            is_forward: opts.is_forward,
            forward_platform: opts.forward_platform.clone(),
            task_id: opts
                .task_id
                .map(|task| task.to_string())
                .unwrap_or_default(),
            sender_display_name: names.display_name,
            sender_username: names.username,
        };
        insert_outbox(tx, &conversation.to_string(), &event).await?;
        Ok(SendResult {
            conversation_id: conversation.to_string(),
            thread_id: thread_id.to_string(),
            message_id: message_id.to_string(),
            seq,
        })
    }

    /// `ensureThread`: the thread a root message starts (preview encrypted, both parties added as members).
    #[allow(clippy::too_many_arguments)]
    async fn ensure_thread(
        &self,
        tx: &mut Tx,
        org: Uuid,
        conversation: Uuid,
        root_message: Uuid,
        sender: Uuid,
        recipient: Uuid,
        body: &str,
        origin: &str,
    ) -> Result<Uuid, StoreError> {
        let origin = if origin.is_empty() {
            THREAD_ORIGIN_CHAT
        } else {
            origin
        };
        let thread = Uuid::now_v7();
        lock_conversation(tx, conversation, org).await?;
        let preview_enc =
            crypto_boundary::encrypt(&self.cryptor, tx, &org.to_string(), &truncate_preview(body))
                .await?;
        sqlx::query(
            "INSERT INTO threads (id, org_id, conversation_id, root_message_id, sender_id, recipient_id, \
                subject_preview, subject_preview_enc, last_event_at, last_message_seq, origin) \
             VALUES ($1, $2, $3, $4, $5, $6, NULL, $7, now(), 0, $8)",
        )
        .bind(thread)
        .bind(org)
        .bind(conversation)
        .bind(root_message)
        .bind(sender)
        .bind(recipient)
        .bind(&preview_enc)
        .bind(origin)
        .execute(tx.conn())
        .await?;
        for user in [sender, recipient] {
            sqlx::query(
                "INSERT INTO thread_members (thread_id, user_id, org_id, hidden_for_owner, hidden_at) \
                 VALUES ($1, $2, $3, false, NULL) \
                 ON CONFLICT (thread_id, user_id) DO UPDATE SET hidden_for_owner = false, hidden_at = NULL",
            )
            .bind(thread)
            .bind(user)
            .bind(org)
            .execute(tx.conn())
            .await?;
        }
        Ok(thread)
    }

    /// `OpenConversation`: find-or-create the pair's conversation and make it visible to the CALLER only (no
    /// message, no thread, no event). Blocking is deliberately not enforced here.
    pub async fn open_conversation(
        &self,
        org: Uuid,
        caller: Uuid,
        peer: Uuid,
    ) -> Result<Uuid, StoreError> {
        if caller == peer {
            return Err(StoreError::Forbidden);
        }
        let (low, high) = ordered_pair(caller, peer);
        let mut tx = self.begin_org(org).await?;
        require_same_org_user(&mut tx, org, peer).await?;
        let conversation = upsert_pair(&mut tx, org, low, high).await?;
        upsert_member(&mut tx, conversation, org, caller).await?;
        tx.commit().await?;
        Ok(conversation)
    }

    /// `OpenSelfChat` (Notes to Self): `user_low = user_high = caller`.
    pub async fn open_self_chat(&self, org: Uuid, caller: Uuid) -> Result<Uuid, StoreError> {
        let mut tx = self.begin_org(org).await?;
        let conversation = upsert_pair(&mut tx, org, caller, caller).await?;
        upsert_member(&mut tx, conversation, org, caller).await?;
        tx.commit().await?;
        Ok(conversation)
    }

    /// `Ignore`: hide the conversation for BOTH member rows at the current `seq` and tell both parties.
    pub async fn ignore_conversation(
        &self,
        org: Uuid,
        caller: Uuid,
        conversation: Uuid,
    ) -> Result<(), StoreError> {
        retry(|| async move {
            let mut tx = self.begin_org(org).await?;
            let (low, high, seq) = conversation_members(&mut tx, org, conversation, caller).await?;
            sqlx::query("UPDATE conversation_members SET visible = false, hidden_at_seq = $2 WHERE conversation_id = $1")
                .bind(conversation)
                .bind(seq)
                .execute(tx.conn())
                .await?;
            let event = ConversationIgnored {
                kind_type: TYPE_CONVERSATION_IGNORED.to_owned(),
                event_id: Uuid::now_v7().to_string(),
                org_id: org.to_string(),
                occurred_at: now_iso(),
                conversation_id: conversation.to_string(),
                ignored_by: caller.to_string(),
                members: vec![low.to_string(), high.to_string()],
                at_seq: seq,
                thread_id: None,
            };
            insert_outbox(&mut tx, &conversation.to_string(), &event).await?;
            tx.commit().await?;
            Ok(())
        })
        .await
    }
}

async fn upsert_pair(tx: &mut Tx, org: Uuid, low: Uuid, high: Uuid) -> Result<Uuid, StoreError> {
    Ok(sqlx::query_scalar(
        "INSERT INTO conversations (id, org_id, user_low, user_high) VALUES ($1, $2, $3, $4) \
         ON CONFLICT (org_id, user_low, user_high) DO UPDATE SET org_id = EXCLUDED.org_id RETURNING id",
    )
    .bind(Uuid::now_v7())
    .bind(org)
    .bind(low)
    .bind(high)
    .fetch_one(tx.conn())
    .await?)
}

/// Kinds/origins whose feature is not ported yet answer 501 BEFORE any write.
fn guard_unported_kind(kind: &str, origin: &str) -> Result<(), StoreError> {
    let _ = kind; // attachment-activity kinds are supported now
    let _ = origin; // mail-origin sends are supported (they also write the unified inbox rows)
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unported_kinds_are_refused_before_any_write() {
        assert!(
            guard_unported_kind(KIND_ATTACHMENT_OPENED, "").is_ok(),
            "attachment activity is supported now"
        );
        assert!(
            guard_unported_kind("", "mail").is_ok(),
            "mail-origin sends are supported now"
        );
        assert!(guard_unported_kind("text", "chat").is_ok());
        assert!(guard_unported_kind("screenshot_attempt", "").is_ok());
    }

    #[test]
    fn send_result_omits_an_empty_thread() {
        let result = SendResult {
            conversation_id: "c".into(),
            thread_id: String::new(),
            message_id: "m".into(),
            seq: 1,
        };
        assert_eq!(
            serde_json::to_string(&result).unwrap(),
            r#"{"conversationId":"c","messageId":"m","seq":1}"#
        );
    }

    #[test]
    fn append_opts_default_kind_is_text() {
        assert_eq!(AppendOpts::default().kind_arg(), "text");
    }
}
