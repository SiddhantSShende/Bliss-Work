//! Topics, event types, notification kinds, the consumed event shapes and the two produced events.
//! Ported from `services/notification-svc/internal/events/events.go`.
//!
//! Consumed shapes are decoded with Go `json.Unmarshal` leniency (see [`crate::gojson`]): every declared
//! field is type-checked, so a wrongly typed field anywhere makes the message malformed (dead-lettered).
//!
//! STATUS: written without a compiler; never compiled or executed.

use crate::gojson::{self, GoObject, Mismatch};

pub const TOPIC_TASK: &str = "task.events.v1";
pub const TOPIC_NOTIFICATION: &str = "notification.events.v1";
pub const TOPIC_NOTIFICATION_DLQ: &str = "notification.events.v1.dlq";
pub const TOPIC_AUTH: &str = "auth.events";
pub const TOPIC_MESSAGING: &str = "messaging.events.v1";
pub const TOPIC_BILLING: &str = "billing.events.v1";
/// Consumer group and the subscription list (`consumer.New`).
pub const GROUP_ID: &str = "notification-svc";
pub const CONSUMED_TOPICS: [&str; 4] = [TOPIC_TASK, TOPIC_AUTH, TOPIC_MESSAGING, TOPIC_BILLING];

pub const TYPE_TASK_ASSIGNED: &str = "task.assigned";
pub const TYPE_TASK_ACKNOWLEDGED: &str = "task.acknowledged";
pub const TYPE_TASK_COMPLETED: &str = "task.completed";
pub const TYPE_TASK_IGNORED: &str = "task.ignored";
pub const TYPE_TASK_LEFT: &str = "task.left";
pub const TYPE_TASK_WITHDRAWN: &str = "task.withdrawn";
pub const TYPE_NOTIFICATION_CREATED: &str = "notification.created";
pub const TYPE_NOTIFICATION_READ: &str = "notification.read";
pub const TYPE_ORG_DELETED: &str = "org.deleted";
pub const TYPE_ORG_DELETE_REQUESTED: &str = "org.delete_requested";
pub const TYPE_ORG_DELETE_CANCELLED: &str = "org.delete_cancelled";
pub const TYPE_ORG_DELETE_EXPIRING: &str = "org.delete_expiring";
pub const TYPE_BILLING_NOTICE: &str = "billing.notice";
pub const TYPE_CHANNEL_MEMBER_JOINED: &str = "channel.member.joined";
pub const TYPE_CHANNEL_RENAMED: &str = "channel.renamed";
pub const TYPE_MESSAGE_CREATED: &str = "message.created";
pub const TYPE_CHANNEL_MESSAGE_CREATED: &str = "channel.message.created";
pub const TYPE_CALL_SCHEDULED: &str = "call.scheduled";
pub const TYPE_CALL_RING: &str = "call.ring";
pub const TYPE_CALL_STARTED: &str = "call.started";
pub const TYPE_CALL_ENDED: &str = "call.ended";
pub const TYPE_CALL_MISSED: &str = "call.missed";

pub const KIND_TASK_ASSIGNED: &str = "TASK_ASSIGNED";
pub const KIND_TASK_ACKNOWLEDGED: &str = "TASK_ACKNOWLEDGED";
pub const KIND_TASK_COMPLETED: &str = "TASK_COMPLETED";
pub const KIND_TASK_IGNORED: &str = "TASK_IGNORED";
pub const KIND_TASK_LEFT: &str = "TASK_LEFT";
pub const KIND_TASK_WITHDRAWN: &str = "TASK_WITHDRAWN";
pub const KIND_CHANNEL_ADDED: &str = "CHANNEL_ADDED";
pub const KIND_CHANNEL_CREATED: &str = "CHANNEL_CREATED";
/// Push path only: never stored, never sent to clients as a notification row.
pub const KIND_CHANNEL_RENAMED: &str = "CHANNEL_RENAMED";
pub const KIND_DM_MESSAGE: &str = "DM_MESSAGE";
pub const KIND_CHANNEL_MESSAGE: &str = "CHANNEL_MESSAGE";
pub const KIND_MEETING_SCHEDULED: &str = "MEETING_SCHEDULED";
pub const KIND_MEETING_INVITE: &str = "MEETING_INVITATION";
pub const KIND_MEETING_UPDATED: &str = "MEETING_UPDATED";
pub const KIND_MEETING_STARTED: &str = "MEETING_STARTED";
pub const KIND_MEETING_CANCELLED: &str = "MEETING_CANCELLED";
pub const KIND_CALL_ADDED: &str = "CALL_ADDED";
pub const KIND_CALL_MISSED: &str = "CALL_MISSED";
pub const KIND_MEMBERSHIP_GRACE_STARTED: &str = "MEMBERSHIP_GRACE_STARTED";
pub const KIND_MEMBERSHIP_SUSPENDED: &str = "MEMBERSHIP_SUSPENDED";
pub const KIND_MEMBERSHIP_LOW_BALANCE: &str = "MEMBERSHIP_LOW_BALANCE";
pub const KIND_ORG_DELETE_REQUESTED: &str = "ORG_DELETE_REQUESTED";
pub const KIND_ORG_DELETE_CANCELLED: &str = "ORG_DELETE_CANCELLED";
pub const KIND_ORG_DELETE_EXPIRING: &str = "ORG_DELETE_EXPIRING";
pub const KIND_SUBSCRIPTION_NOTICE: &str = "SUBSCRIPTION_NOTICE";

pub const BILLING_KIND_GRACE_STARTED: &str = "membership.grace_started";
pub const BILLING_KIND_SUSPENDED: &str = "membership.suspended";
pub const BILLING_KIND_LOW_BALANCE: &str = "membership.low_balance";

/// Every task event is decoded first (all fields type-checked); the envelope decides routing.
#[derive(Clone, Debug, Default)]
pub struct TaskEvent {
    pub type_: String,
    pub event_id: String,
    pub org_id: String,
    pub task_id: String,
    pub assignee_id: String,
    pub sender_id: String,
    pub assignee_username: String,
    pub sender_username: String,
    pub title: String,
}

impl TaskEvent {
    pub fn decode(bytes: &[u8]) -> Result<Self, Mismatch> {
        let o = GoObject::from_bytes(bytes)?;
        o.string("occurredAt")?;
        o.int("statusVersion")?;
        Ok(Self {
            type_: o.string("type")?,
            event_id: o.string("eventId")?,
            org_id: o.string("orgId")?,
            task_id: o.string("taskId")?,
            assignee_id: o.string("assigneeId")?,
            sender_id: o.string("senderId")?,
            assignee_username: o.string("assigneeUsername")?,
            sender_username: o.string("senderUsername")?,
            title: o.string("title")?,
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct ChannelMemberJoined {
    pub type_: String,
    pub event_id: String,
    pub org_id: String,
    pub channel_id: String,
    pub channel_name: String,
    pub user_id: String,
    pub actor_id: String,
    pub actor_display_name: String,
}

impl ChannelMemberJoined {
    pub fn decode(bytes: &[u8]) -> Result<Self, Mismatch> {
        let o = GoObject::from_bytes(bytes)?;
        o.string("occurredAt")?;
        Ok(Self {
            type_: o.string("type")?,
            event_id: o.string("eventId")?,
            org_id: o.string("orgId")?,
            channel_id: o.string("channelId")?,
            channel_name: o.string("channelName")?,
            user_id: o.string("userId")?,
            actor_id: o.string("actorId")?,
            actor_display_name: o.string("actorDisplayName")?,
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct ChannelRenamed {
    pub type_: String,
    pub event_id: String,
    pub org_id: String,
    pub channel_id: String,
    pub old_name: String,
    pub new_name: String,
    pub actor_id: String,
    pub actor_display_name: String,
    pub members: Vec<String>,
}

impl ChannelRenamed {
    pub fn decode(bytes: &[u8]) -> Result<Self, Mismatch> {
        let o = GoObject::from_bytes(bytes)?;
        Ok(Self {
            type_: o.string("type")?,
            event_id: o.string("eventId")?,
            org_id: o.string("orgId")?,
            channel_id: o.string("channelId")?,
            old_name: o.string("oldName")?,
            new_name: o.string("newName")?,
            actor_id: o.string("actorId")?,
            actor_display_name: o.string("actorDisplayName")?,
            members: o.string_list("members")?,
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct MessageCreated {
    pub type_: String,
    pub event_id: String,
    pub org_id: String,
    pub conversation_id: String,
    pub message_id: String,
    pub sender_id: String,
    pub recipient_id: String,
    pub body: String,
    pub kind: String,
    pub origin: String,
    pub sender_display_name: String,
    pub sender_username: String,
}

impl MessageCreated {
    pub fn decode(bytes: &[u8]) -> Result<Self, Mismatch> {
        let o = GoObject::from_bytes(bytes)?;
        Ok(Self {
            type_: o.string("type")?,
            event_id: o.string("eventId")?,
            org_id: o.string("orgId")?,
            conversation_id: o.string("conversationId")?,
            message_id: o.string("messageId")?,
            sender_id: o.string("senderId")?,
            recipient_id: o.string("recipientId")?,
            body: o.string("body")?,
            kind: o.string("kind")?,
            origin: o.string("origin")?,
            sender_display_name: o.string("senderDisplayName")?,
            sender_username: o.string("senderUsername")?,
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct ChannelMessageCreated {
    pub type_: String,
    pub event_id: String,
    pub org_id: String,
    pub channel_id: String,
    pub message_id: String,
    pub sender_id: String,
    pub sender_username: String,
    pub sender_display_name: String,
    pub channel_name: String,
    pub body: String,
    pub kind: String,
    pub members: Vec<String>,
}

impl ChannelMessageCreated {
    pub fn decode(bytes: &[u8]) -> Result<Self, Mismatch> {
        let o = GoObject::from_bytes(bytes)?;
        Ok(Self {
            type_: o.string("type")?,
            event_id: o.string("eventId")?,
            org_id: o.string("orgId")?,
            channel_id: o.string("channelId")?,
            message_id: o.string("messageId")?,
            sender_id: o.string("senderId")?,
            sender_username: o.string("senderUsername")?,
            sender_display_name: o.string("senderDisplayName")?,
            channel_name: o.string("channelName")?,
            body: o.string("body")?,
            kind: o.string("kind")?,
            members: o.string_list("members")?,
        })
    }
}

#[derive(Clone, Debug, Default)]
pub struct CallLifecycle {
    pub type_: String,
    pub event_id: String,
    pub org_id: String,
    pub call_id: String,
    pub kind: String,
    pub title: String,
    pub scheduled_at: String,
    pub actor_id: String,
    pub actor_name: String,
    pub participant_count: i64,
    pub members: Vec<String>,
    pub status: String,
    pub change: String,
}

impl CallLifecycle {
    pub fn decode(bytes: &[u8]) -> Result<Self, Mismatch> {
        let o = GoObject::from_bytes(bytes)?;
        o.string("occurredAt")?;
        Ok(Self {
            type_: o.string("type")?,
            event_id: o.string("eventId")?,
            org_id: o.string("orgId")?,
            call_id: o.string("callId")?,
            kind: o.string("kind")?,
            title: o.string("title")?,
            scheduled_at: o.string("scheduledAt")?,
            actor_id: o.string("actorId")?,
            actor_name: o.string("actorName")?,
            participant_count: o.int("participantCount")?,
            members: o.string_list("members")?,
            status: o.string("status")?,
            change: o.string("change")?,
        })
    }
}

/// billing-svc's `billing.events.v1` payload: discriminated by `kind`, no `type`, no `eventId`.
#[derive(Clone, Debug, Default)]
pub struct BillingEvent {
    pub kind: String,
    pub org_id: String,
    pub user_id: String,
    pub balance: i64,
    pub threshold_credits: i64,
}

impl BillingEvent {
    pub fn decode(bytes: &[u8]) -> Result<Self, Mismatch> {
        let o = GoObject::from_bytes(bytes)?;
        o.string("periodStart")?;
        o.string("occurredAt")?;
        Ok(Self {
            kind: o.string("kind")?,
            org_id: o.string("orgId")?,
            user_id: o.string("userId")?,
            balance: o.int("balance")?,
            threshold_credits: o.int("thresholdCredits")?,
        })
    }
}

/// auth-svc's `billing.notice` (one event per recipient).
#[derive(Clone, Debug, Default)]
pub struct BillingNoticeEvent {
    pub type_: String,
    pub event_id: String,
    pub org_id: String,
    pub org_name: String,
    pub kind: String,
    pub recipient_user_id: String,
    pub period_end: String,
    pub trial_ends_at: String,
    pub suspend_at: String,
    pub delete_at: String,
    pub renewal: bool,
}

impl BillingNoticeEvent {
    pub fn decode(bytes: &[u8]) -> Result<Self, Mismatch> {
        let o = GoObject::from_bytes(bytes)?;
        o.opt_int("memberLimit")?;
        Ok(Self {
            type_: o.string("type")?,
            event_id: o.string("eventId")?,
            org_id: o.string("orgId")?,
            org_name: o.string("orgName")?,
            kind: o.string("kind")?,
            recipient_user_id: o.string("recipientUserId")?,
            period_end: o.string("periodEnd")?,
            trial_ends_at: o.string("trialEndsAt")?,
            suspend_at: o.string("suspendAt")?,
            delete_at: o.string("deleteAt")?,
            renewal: o.boolean("renewal")?,
        })
    }
}

/// auth-svc's `org.delete_requested` / `_cancelled` / `_expiring`.
#[derive(Clone, Debug, Default)]
pub struct OrgDeleteEvent {
    pub type_: String,
    pub event_id: String,
    pub org_id: String,
    pub owner_user_id: String,
    pub org_name: String,
    pub purge_after: String,
}

impl OrgDeleteEvent {
    pub fn decode(bytes: &[u8]) -> Result<Self, Mismatch> {
        let o = GoObject::from_bytes(bytes)?;
        Ok(Self {
            type_: o.string("type")?,
            event_id: o.string("eventId")?,
            org_id: o.string("orgId")?,
            owner_user_id: o.string("ownerUserId")?,
            org_name: o.string("orgName")?,
            purge_after: o.string("purgeAfter")?,
        })
    }
}

/// Optional ids of a notification (all `*string` on the Go side; `omitempty` in the event).
#[derive(Clone, Debug, Default)]
pub struct Links {
    pub task_id: Option<String>,
    pub channel_id: Option<String>,
    pub conversation_id: Option<String>,
    pub message_id: Option<String>,
    pub call_id: Option<String>,
}

fn field(out: &mut String, name: &str, value: &str) {
    out.push(',');
    out.push_str(&gojson::string(name));
    out.push(':');
    out.push_str(&gojson::string(value));
}

/// `events.NotificationCreated` as `json.Marshal` writes it: this field order, optional ids omitted
/// when absent.
pub fn notification_created_json(
    event_id: &str,
    org_id: &str,
    occurred_at: &str,
    notification_id: &str,
    recipient_id: &str,
    kind: &str,
    text: &str,
    links: &Links,
) -> String {
    let mut out = format!("{{\"type\":{}", gojson::string(TYPE_NOTIFICATION_CREATED));
    field(&mut out, "eventId", event_id);
    field(&mut out, "orgId", org_id);
    field(&mut out, "occurredAt", occurred_at);
    field(&mut out, "notificationId", notification_id);
    field(&mut out, "recipientId", recipient_id);
    field(&mut out, "kind", kind);
    field(&mut out, "text", text);
    for (name, value) in [
        ("taskId", &links.task_id),
        ("channelId", &links.channel_id),
        ("conversationId", &links.conversation_id),
        ("messageId", &links.message_id),
        ("callId", &links.call_id),
    ] {
        if let Some(v) = value {
            field(&mut out, name, v);
        }
    }
    out.push('}');
    out
}

/// `events.NotificationRead`; `notificationId` is omitted for a bulk mark-read.
pub fn notification_read_json(
    event_id: &str,
    org_id: &str,
    occurred_at: &str,
    recipient_id: &str,
    notification_id: Option<&str>,
) -> String {
    let mut out = format!("{{\"type\":{}", gojson::string(TYPE_NOTIFICATION_READ));
    field(&mut out, "eventId", event_id);
    field(&mut out, "orgId", org_id);
    field(&mut out, "occurredAt", occurred_at);
    field(&mut out, "recipientId", recipient_id);
    if let Some(id) = notification_id {
        field(&mut out, "notificationId", id);
    }
    out.push('}');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn created_event_has_the_canonical_field_order_and_omits_absent_links() {
        let links = Links {
            task_id: Some("t".to_owned()),
            ..Links::default()
        };
        let json = notification_created_json(
            "e",
            "o",
            "2026-11-23T10:00:00.000Z",
            "n",
            "r",
            "TASK_ASSIGNED",
            "x<y",
            &links,
        );
        assert_eq!(
            json,
            "{\"type\":\"notification.created\",\"eventId\":\"e\",\"orgId\":\"o\",\"occurredAt\":\"2026-11-23T10:00:00.000Z\",\"notificationId\":\"n\",\"recipientId\":\"r\",\"kind\":\"TASK_ASSIGNED\",\"text\":\"x\\u003cy\",\"taskId\":\"t\"}"
        );
    }

    #[test]
    fn read_event_omits_the_id_for_a_bulk_read() {
        assert_eq!(
            notification_read_json("e", "o", "t", "r", None),
            "{\"type\":\"notification.read\",\"eventId\":\"e\",\"orgId\":\"o\",\"occurredAt\":\"t\",\"recipientId\":\"r\"}"
        );
        assert!(
            notification_read_json("e", "o", "t", "r", Some("n"))
                .ends_with(",\"notificationId\":\"n\"}")
        );
    }

    #[test]
    fn a_task_event_with_a_wrongly_typed_field_is_malformed() {
        assert!(TaskEvent::decode(br#"{"type":"task.assigned","statusVersion":"x"}"#).is_err());
        assert!(TaskEvent::decode(br#"{"type":"task.assigned","statusVersion":3}"#).is_ok());
        assert!(TaskEvent::decode(b"not json").is_err());
        assert_eq!(TaskEvent::decode(b"null").unwrap().type_, "");
    }
}
