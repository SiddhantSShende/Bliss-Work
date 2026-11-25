//! Kafka event payloads of `messaging.events.v1`, copied from `services/messaging-svc/internal/events/events.go`.
//!
//! Wire rules reproduced: camelCase keys, struct FIELD ORDER as declared in Go (serde writes declaration order),
//! Go `omitempty` (empty string / zero / false / `None` omitted; `Members` has NO `omitempty` so it is always
//! present, `[]` when empty). Consumers (ws-gateway `contract`, task-svc, notification-svc, telemetry-svc) rely on
//! `eventId`, `messageId`, `recipientId`, `senderId`, `channelId` and `members`; do not rename or reorder.
//!
//! STATUS: written without a compiler; never compiled or executed.

use serde::Serialize;

pub const TOPIC_MESSAGING: &str = "messaging.events.v1";
pub const TOPIC_TASK: &str = "task.events.v1";
pub const TOPIC_AUTH: &str = "auth.events";
/// `MaxPayloadBytes`: 1 MiB minus 16 KiB for key, headers and record framing.
pub const MAX_PAYLOAD_BYTES: usize = (1 << 20) - (16 << 10);

pub const TYPE_MESSAGE_CREATED: &str = "message.created";
pub const TYPE_CONVERSATION_IGNORED: &str = "conversation.ignored";
pub const TYPE_MESSAGE_READ: &str = "message.read";
pub const TYPE_MESSAGE_DELIVERED: &str = "message.delivered";
pub const TYPE_MESSAGE_DISMISSED: &str = "message.dismissed";
pub const TYPE_MESSAGE_DELETED: &str = "message.deleted";
pub const TYPE_MESSAGE_REACTION: &str = "message.reaction";
pub const TYPE_MESSAGE_FORWARDED: &str = "message.forwarded";
pub const TYPE_CALL_SCHEDULED: &str = "call.scheduled";
pub const TYPE_CALL_RING: &str = "call.ring";
pub const TYPE_CALL_PARTICIPANT_ADDED: &str = "call.participant_added";
pub const TYPE_CALL_ENDED: &str = "call.ended";
pub const TYPE_CALL_PARTICIPANT_LEFT: &str = "call.participant_left";
pub const TYPE_CALL_STARTED: &str = "call.started";
pub const TYPE_CALL_WAITING: &str = "call.waiting";
pub const TYPE_CALL_DECLINED: &str = "call.declined";
pub const TYPE_CALL_NO_ANSWER: &str = "call.no_answer";
pub const TYPE_CALL_MISSED: &str = "call.missed";
pub const TYPE_CALL_SHARE_STARTED: &str = "call.screenshare_started";
pub const TYPE_CALL_SHARE_STOPPED: &str = "call.screenshare_stopped";
/// The "10 minutes left" notice: once per end time, to everyone currently in a LIVE call that has a scheduled end, from the
/// call sweeper. Transient (a toast), never a bell notification.
pub const TYPE_CALL_ENDING_SOON: &str = "call.ending_soon";
pub const TYPE_MAIL_DELIVERED: &str = "mail.delivered";
pub const TYPE_USER_CREATED: &str = "user.created";
pub const TYPE_USER_DEACTIVATED: &str = "user.deactivated";
pub const TYPE_USER_REACTIVATED: &str = "user.reactivated";
pub const TYPE_USER_REMOVED: &str = "user.removed";
pub const TYPE_ORG_DELETED: &str = "org.deleted";
pub const TYPE_CHANNEL_MESSAGE_CREATED: &str = "channel.message.created";
pub const TYPE_CHANNEL_MESSAGE_DELETED: &str = "channel.message.deleted";
pub const TYPE_CHANNEL_MESSAGE_REACTION: &str = "channel.message.reaction";
pub const TYPE_CHANNEL_MESSAGE_PINNED: &str = "channel.message.pinned";
pub const TYPE_CHANNEL_MEMBER_JOINED: &str = "channel.member.joined";
pub const TYPE_CHANNEL_RENAMED: &str = "channel.renamed";
pub const TYPE_CHANNEL_MEMBER_REMOVED: &str = "channel.member.removed";
pub const TYPE_CHANNEL_ROLE_CHANGED: &str = "channel.member.role_changed";
pub const TYPE_CHANNEL_BLOCKED: &str = "channel.blocked";
pub const TYPE_CHANNEL_UNBLOCKED: &str = "channel.unblocked";
pub const TYPE_CONVERSATION_BLOCKED: &str = "conversation.blocked";
pub const TYPE_CONVERSATION_UNBLOCKED: &str = "conversation.unblocked";

fn is_empty_str(value: &str) -> bool {
    value.is_empty()
}
fn is_false(value: &bool) -> bool {
    !*value
}
fn is_zero(value: &usize) -> bool {
    *value == 0
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MessageCreated {
    #[serde(rename = "type")]
    pub kind_type: String,
    #[serde(rename = "eventId")]
    pub event_id: String,
    #[serde(rename = "orgId")]
    pub org_id: String,
    #[serde(rename = "occurredAt")]
    pub occurred_at: String,
    #[serde(rename = "conversationId")]
    pub conversation_id: String,
    #[serde(rename = "messageId")]
    pub message_id: String,
    pub seq: i64,
    #[serde(rename = "senderId")]
    pub sender_id: String,
    #[serde(rename = "recipientId")]
    pub recipient_id: String,
    pub body: String,
    #[serde(rename = "clientMsgId")]
    pub client_msg_id: String,
    #[serde(rename = "threadId", skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(rename = "parentMessageId", skip_serializing_if = "Option::is_none")]
    pub parent_message_id: Option<String>,
    #[serde(rename = "isThreadRoot", skip_serializing_if = "Option::is_none")]
    pub is_thread_root: Option<bool>,
    #[serde(skip_serializing_if = "is_empty_str")]
    pub kind: String,
    #[serde(skip_serializing_if = "is_empty_str")]
    pub origin: String,
    #[serde(rename = "replyToId", skip_serializing_if = "is_empty_str")]
    pub reply_to_id: String,
    #[serde(rename = "isForward", skip_serializing_if = "is_false")]
    pub is_forward: bool,
    #[serde(rename = "forwardPlatform", skip_serializing_if = "is_empty_str")]
    pub forward_platform: String,
    #[serde(rename = "taskId", skip_serializing_if = "is_empty_str")]
    pub task_id: String,
    #[serde(rename = "senderDisplayName", skip_serializing_if = "is_empty_str")]
    pub sender_display_name: String,
    #[serde(rename = "senderUsername", skip_serializing_if = "is_empty_str")]
    pub sender_username: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ConversationIgnored {
    #[serde(rename = "type")]
    pub kind_type: String,
    #[serde(rename = "eventId")]
    pub event_id: String,
    #[serde(rename = "orgId")]
    pub org_id: String,
    #[serde(rename = "occurredAt")]
    pub occurred_at: String,
    #[serde(rename = "conversationId")]
    pub conversation_id: String,
    #[serde(rename = "ignoredBy")]
    pub ignored_by: String,
    pub members: Vec<String>,
    #[serde(rename = "atSeq")]
    pub at_seq: i64,
    #[serde(rename = "threadId", skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ConversationBlocked {
    #[serde(rename = "type")]
    pub kind_type: String,
    #[serde(rename = "eventId")]
    pub event_id: String,
    #[serde(rename = "orgId")]
    pub org_id: String,
    #[serde(rename = "occurredAt")]
    pub occurred_at: String,
    #[serde(rename = "conversationId")]
    pub conversation_id: String,
    #[serde(rename = "blockedBy")]
    pub blocked_by: String,
    pub members: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ConversationUnblocked {
    #[serde(rename = "type")]
    pub kind_type: String,
    #[serde(rename = "eventId")]
    pub event_id: String,
    #[serde(rename = "orgId")]
    pub org_id: String,
    #[serde(rename = "occurredAt")]
    pub occurred_at: String,
    #[serde(rename = "conversationId")]
    pub conversation_id: String,
    #[serde(rename = "unblockedBy")]
    pub unblocked_by: String,
    pub members: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MessageRead {
    #[serde(rename = "type")]
    pub kind_type: String,
    #[serde(rename = "eventId")]
    pub event_id: String,
    #[serde(rename = "orgId")]
    pub org_id: String,
    #[serde(rename = "occurredAt")]
    pub occurred_at: String,
    #[serde(rename = "conversationId")]
    pub conversation_id: String,
    #[serde(rename = "readerId")]
    pub reader_id: String,
    #[serde(rename = "upToSeq")]
    pub up_to_seq: i64,
    #[serde(rename = "recipientId")]
    pub recipient_id: String,
    #[serde(rename = "threadId", skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MessageDelivered {
    #[serde(rename = "type")]
    pub kind_type: String,
    #[serde(rename = "eventId")]
    pub event_id: String,
    #[serde(rename = "orgId")]
    pub org_id: String,
    #[serde(rename = "occurredAt")]
    pub occurred_at: String,
    #[serde(rename = "conversationId")]
    pub conversation_id: String,
    #[serde(rename = "threadId", skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(rename = "messageId")]
    pub message_id: String,
    #[serde(rename = "senderId")]
    pub sender_id: String,
    #[serde(rename = "recipientId")]
    pub recipient_id: String,
    #[serde(rename = "deliveredAt")]
    pub delivered_at: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MessageDismissed {
    #[serde(rename = "type")]
    pub kind_type: String,
    #[serde(rename = "eventId")]
    pub event_id: String,
    #[serde(rename = "orgId")]
    pub org_id: String,
    #[serde(rename = "occurredAt")]
    pub occurred_at: String,
    #[serde(rename = "conversationId")]
    pub conversation_id: String,
    #[serde(rename = "threadId", skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(rename = "messageId")]
    pub message_id: String,
    #[serde(rename = "dismissedBy")]
    pub dismissed_by: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MessageDeleted {
    #[serde(rename = "type")]
    pub kind_type: String,
    #[serde(rename = "eventId")]
    pub event_id: String,
    #[serde(rename = "orgId")]
    pub org_id: String,
    #[serde(rename = "occurredAt")]
    pub occurred_at: String,
    #[serde(rename = "conversationId")]
    pub conversation_id: String,
    #[serde(rename = "threadId", skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(rename = "messageId")]
    pub message_id: String,
    #[serde(rename = "deletedBy")]
    pub deleted_by: String,
    pub members: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MessageReaction {
    #[serde(rename = "type")]
    pub kind_type: String,
    #[serde(rename = "eventId")]
    pub event_id: String,
    #[serde(rename = "orgId")]
    pub org_id: String,
    #[serde(rename = "occurredAt")]
    pub occurred_at: String,
    #[serde(rename = "conversationId")]
    pub conversation_id: String,
    #[serde(rename = "messageId")]
    pub message_id: String,
    #[serde(rename = "actorId")]
    pub actor_id: String,
    pub members: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MessageForwarded {
    #[serde(rename = "type")]
    pub kind_type: String,
    #[serde(rename = "eventId")]
    pub event_id: String,
    #[serde(rename = "orgId")]
    pub org_id: String,
    #[serde(rename = "occurredAt")]
    pub occurred_at: String,
    #[serde(rename = "conversationId")]
    pub conversation_id: String,
    #[serde(rename = "rootMessageId")]
    pub root_message_id: String,
    #[serde(rename = "rootAuthorId")]
    pub root_author_id: String,
    #[serde(rename = "parentMessageId")]
    pub parent_message_id: String,
    #[serde(rename = "forwardedBy")]
    pub forwarded_by: String,
    #[serde(rename = "forwardedToExternal", skip_serializing_if = "is_empty_str")]
    pub forwarded_to_external: String,
    #[serde(rename = "forwardedTo", skip_serializing_if = "is_empty_str")]
    pub forwarded_to: String,
    #[serde(rename = "forwardedToChannelId", skip_serializing_if = "is_empty_str")]
    pub forwarded_to_channel_id: String,
    #[serde(rename = "forwardedMessageId", skip_serializing_if = "is_empty_str")]
    pub forwarded_message_id: String,
    pub platform: String,
    pub depth: i64,
    #[serde(rename = "bodyPreview")]
    pub body_preview: String,
    #[serde(skip_serializing_if = "is_empty_str")]
    pub delivery: String,
    #[serde(rename = "forwardedToName", skip_serializing_if = "is_empty_str")]
    pub forwarded_to_name: String,
    #[serde(rename = "channelId", skip_serializing_if = "is_empty_str")]
    pub channel_id: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ChannelMessageCreated {
    #[serde(rename = "type")]
    pub kind_type: String,
    #[serde(rename = "eventId")]
    pub event_id: String,
    #[serde(rename = "orgId")]
    pub org_id: String,
    #[serde(rename = "occurredAt")]
    pub occurred_at: String,
    #[serde(rename = "channelId")]
    pub channel_id: String,
    #[serde(rename = "messageId")]
    pub message_id: String,
    pub seq: i64,
    #[serde(rename = "senderId")]
    pub sender_id: String,
    #[serde(rename = "senderUsername")]
    pub sender_username: String,
    pub body: String,
    pub members: Vec<String>,
    #[serde(rename = "senderDisplayName", skip_serializing_if = "is_empty_str")]
    pub sender_display_name: String,
    #[serde(rename = "channelName", skip_serializing_if = "is_empty_str")]
    pub channel_name: String,
    #[serde(skip_serializing_if = "is_empty_str")]
    pub kind: String,
    #[serde(rename = "isForward", skip_serializing_if = "is_false")]
    pub is_forward: bool,
    #[serde(rename = "forwardPlatform", skip_serializing_if = "is_empty_str")]
    pub forward_platform: String,
    #[serde(rename = "replyToId", skip_serializing_if = "is_empty_str")]
    pub reply_to_id: String,
    #[serde(rename = "taskId", skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ChannelMessageDeleted {
    #[serde(rename = "type")]
    pub kind_type: String,
    #[serde(rename = "eventId")]
    pub event_id: String,
    #[serde(rename = "orgId")]
    pub org_id: String,
    #[serde(rename = "occurredAt")]
    pub occurred_at: String,
    #[serde(rename = "channelId")]
    pub channel_id: String,
    #[serde(rename = "messageId")]
    pub message_id: String,
    #[serde(rename = "deletedBy")]
    pub deleted_by: String,
    pub members: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ChannelMessageReaction {
    #[serde(rename = "type")]
    pub kind_type: String,
    #[serde(rename = "eventId")]
    pub event_id: String,
    #[serde(rename = "orgId")]
    pub org_id: String,
    #[serde(rename = "occurredAt")]
    pub occurred_at: String,
    #[serde(rename = "channelId")]
    pub channel_id: String,
    #[serde(rename = "messageId")]
    pub message_id: String,
    #[serde(rename = "actorId")]
    pub actor_id: String,
    pub members: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ChannelMessagePinned {
    #[serde(rename = "type")]
    pub kind_type: String,
    #[serde(rename = "eventId")]
    pub event_id: String,
    #[serde(rename = "orgId")]
    pub org_id: String,
    #[serde(rename = "occurredAt")]
    pub occurred_at: String,
    #[serde(rename = "channelId")]
    pub channel_id: String,
    #[serde(rename = "messageId")]
    pub message_id: String,
    pub pinned: bool,
    #[serde(rename = "actorId")]
    pub actor_id: String,
    pub members: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ChannelMemberJoined {
    #[serde(rename = "type")]
    pub kind_type: String,
    #[serde(rename = "eventId")]
    pub event_id: String,
    #[serde(rename = "orgId")]
    pub org_id: String,
    #[serde(rename = "occurredAt")]
    pub occurred_at: String,
    #[serde(rename = "channelId")]
    pub channel_id: String,
    #[serde(rename = "channelName", skip_serializing_if = "is_empty_str")]
    pub channel_name: String,
    #[serde(rename = "userId")]
    pub user_id: String,
    pub username: String,
    #[serde(rename = "actorId", skip_serializing_if = "is_empty_str")]
    pub actor_id: String,
    #[serde(rename = "actorDisplayName", skip_serializing_if = "is_empty_str")]
    pub actor_display_name: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ChannelRenamed {
    #[serde(rename = "type")]
    pub kind_type: String,
    #[serde(rename = "eventId")]
    pub event_id: String,
    #[serde(rename = "orgId")]
    pub org_id: String,
    #[serde(rename = "occurredAt")]
    pub occurred_at: String,
    #[serde(rename = "channelId")]
    pub channel_id: String,
    #[serde(rename = "oldName")]
    pub old_name: String,
    #[serde(rename = "newName")]
    pub new_name: String,
    #[serde(rename = "actorId")]
    pub actor_id: String,
    #[serde(rename = "actorDisplayName", skip_serializing_if = "is_empty_str")]
    pub actor_display_name: String,
    pub members: Vec<String>,
}

/// `ChannelMembershipChanged`: member.removed / role_changed / blocked / unblocked. `members` is the SURVIVING roster.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ChannelMembershipChanged {
    #[serde(rename = "type")]
    pub kind_type: String,
    #[serde(rename = "eventId")]
    pub event_id: String,
    #[serde(rename = "orgId")]
    pub org_id: String,
    #[serde(rename = "occurredAt")]
    pub occurred_at: String,
    #[serde(rename = "channelId")]
    pub channel_id: String,
    #[serde(rename = "userId")]
    pub user_id: String,
    #[serde(rename = "actorId", skip_serializing_if = "is_empty_str")]
    pub actor_id: String,
    pub members: Vec<String>,
}

/// `CallLifecycle` (every `call.*` event); routed by `members`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CallLifecycle {
    #[serde(rename = "type")]
    pub kind_type: String,
    #[serde(rename = "eventId")]
    pub event_id: String,
    #[serde(rename = "orgId")]
    pub org_id: String,
    #[serde(rename = "occurredAt")]
    pub occurred_at: String,
    #[serde(rename = "callId")]
    pub call_id: String,
    pub kind: String,
    #[serde(rename = "channelId", skip_serializing_if = "is_empty_str")]
    pub channel_id: String,
    #[serde(skip_serializing_if = "is_empty_str")]
    pub title: String,
    #[serde(skip_serializing_if = "is_empty_str")]
    pub media: String,
    #[serde(skip_serializing_if = "is_empty_str")]
    pub status: String,
    #[serde(rename = "scheduledAt", skip_serializing_if = "is_empty_str")]
    pub scheduled_at: String,
    /// When the call is scheduled to be over (RFC 3339); absent without a scheduled end. What the `call.ending_soon`
    /// countdown is measured against on the client.
    #[serde(rename = "endsAt", skip_serializing_if = "is_empty_str")]
    pub ends_at: String,
    #[serde(skip_serializing_if = "is_empty_str")]
    pub change: String,
    #[serde(rename = "actorId", skip_serializing_if = "is_empty_str")]
    pub actor_id: String,
    #[serde(rename = "actorName", skip_serializing_if = "is_empty_str")]
    pub actor_name: String,
    #[serde(rename = "participantCount", skip_serializing_if = "is_zero")]
    pub participant_count: usize,
    #[serde(rename = "shareSource", skip_serializing_if = "is_empty_str")]
    pub share_source: String,
    pub members: Vec<String>,
}

/// `MailDelivered`: `senderId` omitted (not `""`) for inbound mail, see the Go comment on the TS contract.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MailDelivered {
    #[serde(rename = "type")]
    pub kind_type: String,
    #[serde(rename = "eventId")]
    pub event_id: String,
    #[serde(rename = "orgId")]
    pub org_id: String,
    #[serde(rename = "occurredAt")]
    pub occurred_at: String,
    #[serde(rename = "mailId")]
    pub mail_id: String,
    #[serde(rename = "senderId", skip_serializing_if = "is_empty_str")]
    pub sender_id: String,
    pub members: Vec<String>,
}

/// `MailOwnerStateChanged`: ONE owner's read/hide on a mail should be mirrored to their own connected mailbox
/// (integrations-svc only; no `members`). Exactly one of `isRead` / `hidden` is set (`*bool` + `omitempty`).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MailOwnerStateChanged {
    #[serde(rename = "type")]
    pub kind_type: String,
    #[serde(rename = "eventId")]
    pub event_id: String,
    #[serde(rename = "orgId")]
    pub org_id: String,
    #[serde(rename = "occurredAt")]
    pub occurred_at: String,
    #[serde(rename = "mailId")]
    pub mail_id: String,
    #[serde(rename = "ownerUserId")]
    pub owner_user_id: String,
    #[serde(rename = "isRead", skip_serializing_if = "Option::is_none")]
    pub is_read: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
}

pub const TYPE_MAIL_OUTBOUND: &str = "mail.outbound";
pub const TYPE_MAIL_ATTACHMENT_DOWNLOADED: &str = "mail.attachment.downloaded";
pub const TYPE_MAIL_OWNER_STATE_CHANGED: &str = "mail.owner_state_changed";

/// `MailOutboundAttachment`: METADATA only (the bytes stay in the blob store; email-worker fetches them over the internal API).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MailOutboundAttachment {
    pub id: String,
    pub filename: String,
    pub mime: String,
    #[serde(rename = "sizeBytes")]
    pub size_bytes: i64,
}

/// `MailOutbound`: ONE copy for ONE external address (keeps Bcc private). `to` / `cc` are Go nil slices when empty, so they
/// serialise as `null` (not `[]`), which email-worker already tolerates; `providerCopy` marks the one copy that owns the send
/// through the author's connected mailbox.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MailOutbound {
    #[serde(rename = "type")]
    pub kind_type: String,
    #[serde(rename = "eventId")]
    pub event_id: String,
    #[serde(rename = "orgId")]
    pub org_id: String,
    #[serde(rename = "occurredAt")]
    pub occurred_at: String,
    #[serde(rename = "mailId")]
    pub mail_id: String,
    pub envelope: String,
    #[serde(rename = "authorId")]
    pub author_id: String,
    #[serde(rename = "fromAddress")]
    pub from_address: String,
    #[serde(rename = "fromName")]
    pub from_name: String,
    pub to: Option<Vec<String>>,
    pub cc: Option<Vec<String>>,
    pub subject: String,
    #[serde(rename = "bodyText")]
    pub body_text: String,
    #[serde(rename = "providerCopy", skip_serializing_if = "is_false")]
    pub provider_copy: bool,
    #[serde(rename = "providerTo", skip_serializing_if = "Vec::is_empty")]
    pub provider_to: Vec<String>,
    #[serde(rename = "providerCc", skip_serializing_if = "Vec::is_empty")]
    pub provider_cc: Vec<String>,
    #[serde(rename = "providerBcc", skip_serializing_if = "Vec::is_empty")]
    pub provider_bcc: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<MailOutboundAttachment>,
}

/// `MailAttachmentDownloaded`: telemetry-svc only (no `members`, nothing is routed to a client).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MailAttachmentDownloaded {
    #[serde(rename = "type")]
    pub kind_type: String,
    #[serde(rename = "eventId")]
    pub event_id: String,
    #[serde(rename = "orgId")]
    pub org_id: String,
    #[serde(rename = "occurredAt")]
    pub occurred_at: String,
    #[serde(rename = "actorId")]
    pub actor_id: String,
    #[serde(rename = "mailId")]
    pub mail_id: String,
    #[serde(rename = "attachmentId")]
    pub attachment_id: String,
    #[serde(skip_serializing_if = "is_empty_str")]
    pub filename: String,
    #[serde(skip_serializing_if = "is_empty_str")]
    pub mime: String,
    #[serde(rename = "sizeBytes")]
    pub size_bytes: i64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn keys(value: &impl Serialize) -> Vec<String> {
        match serde_json::to_value(value).unwrap() {
            Value::Object(map) => map.keys().cloned().collect(),
            _ => vec![],
        }
    }

    fn created() -> MessageCreated {
        MessageCreated {
            kind_type: TYPE_MESSAGE_CREATED.into(),
            event_id: "e".into(),
            org_id: "o".into(),
            occurred_at: "t".into(),
            conversation_id: "c".into(),
            message_id: "m".into(),
            seq: 1,
            sender_id: "s".into(),
            recipient_id: "r".into(),
            body: "b".into(),
            client_msg_id: "k".into(),
            thread_id: Some("th".into()),
            parent_message_id: None,
            is_thread_root: Some(true),
            kind: String::new(),
            origin: "chat".into(),
            reply_to_id: String::new(),
            is_forward: false,
            forward_platform: String::new(),
            task_id: String::new(),
            sender_display_name: String::new(),
            sender_username: "u".into(),
        }
    }

    fn call_event(ends_at: &str) -> CallLifecycle {
        CallLifecycle {
            kind_type: TYPE_CALL_ENDING_SOON.into(),
            event_id: "e".into(),
            org_id: "o".into(),
            occurred_at: "t".into(),
            call_id: "c".into(),
            kind: "MEETING".into(),
            channel_id: String::new(),
            title: "Standup".into(),
            media: "video".into(),
            status: "LIVE".into(),
            scheduled_at: "2030-01-01T00:00:00.000Z".into(),
            ends_at: ends_at.into(),
            change: String::new(),
            actor_id: String::new(),
            actor_name: String::new(),
            participant_count: 0,
            share_source: String::new(),
            members: vec!["u".into()],
        }
    }

    #[test]
    fn call_ending_soon_carries_ends_at_after_scheduled_at_and_omits_it_when_absent() {
        assert_eq!(TYPE_CALL_ENDING_SOON, "call.ending_soon");
        assert_eq!(
            keys(&call_event("2030-01-01T01:00:00.000Z")),
            [
                "type",
                "eventId",
                "orgId",
                "occurredAt",
                "callId",
                "kind",
                "title",
                "media",
                "status",
                "scheduledAt",
                "endsAt",
                "members"
            ]
        );
        assert!(!keys(&call_event("")).contains(&"endsAt".to_owned()));
    }

    #[test]
    fn message_created_key_order_and_omissions_match_go() {
        assert_eq!(
            keys(&created()),
            [
                "type",
                "eventId",
                "orgId",
                "occurredAt",
                "conversationId",
                "messageId",
                "seq",
                "senderId",
                "recipientId",
                "body",
                "clientMsgId",
                "threadId",
                "isThreadRoot",
                "origin",
                "senderUsername"
            ]
        );
    }

    #[test]
    fn a_false_thread_root_pointer_is_kept_but_false_bools_are_omitted() {
        let mut event = created();
        event.is_thread_root = Some(false);
        assert_eq!(
            serde_json::to_value(&event).unwrap()["isThreadRoot"],
            json!(false)
        );
        event.is_forward = true;
        assert_eq!(
            serde_json::to_value(&event).unwrap()["isForward"],
            json!(true)
        );
    }

    #[test]
    fn members_is_never_omitted() {
        let event = ChannelMessageDeleted {
            kind_type: TYPE_CHANNEL_MESSAGE_DELETED.into(),
            event_id: "e".into(),
            org_id: "o".into(),
            occurred_at: "t".into(),
            channel_id: "c".into(),
            message_id: "m".into(),
            deleted_by: "d".into(),
            members: vec![],
        };
        assert_eq!(serde_json::to_value(&event).unwrap()["members"], json!([]));
    }

    #[test]
    fn delivered_has_the_recipient_and_message_ids_ws_gateway_reads() {
        let event = MessageDelivered {
            kind_type: TYPE_MESSAGE_DELIVERED.into(),
            event_id: "e".into(),
            org_id: "o".into(),
            occurred_at: "t".into(),
            conversation_id: "c".into(),
            thread_id: None,
            message_id: "m".into(),
            sender_id: "s".into(),
            recipient_id: "r".into(),
            delivered_at: "d".into(),
        };
        assert_eq!(
            keys(&event),
            [
                "type",
                "eventId",
                "orgId",
                "occurredAt",
                "conversationId",
                "messageId",
                "senderId",
                "recipientId",
                "deliveredAt"
            ]
        );
    }

    #[test]
    fn mail_delivered_omits_an_empty_sender() {
        let event = MailDelivered {
            kind_type: "mail.delivered".into(),
            event_id: "e".into(),
            org_id: "o".into(),
            occurred_at: "t".into(),
            mail_id: "m".into(),
            sender_id: String::new(),
            members: vec!["a".into()],
        };
        assert!(!keys(&event).contains(&"senderId".to_owned()));
    }

    #[test]
    fn payload_cap_is_one_mib_minus_sixteen_kib() {
        assert_eq!(MAX_PAYLOAD_BYTES, 1_032_192);
    }
}
