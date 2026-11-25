//! The Kafka consumer, a port of `internal/consumer/{consumer,billing,billingnotice,orgdelete,poison}.go`.
//!
//! Group `notification-svc` reads `task.events.v1`, `auth.events`, `messaging.events.v1` and
//! `billing.events.v1` (one group, four topics) and projects them into `notifications` rows plus a
//! `notification.created` outbox row (topic `notification.events.v1`), deduplicated through
//! `consumed_events`. `auth.events` is read for `org.deleted` (purge) and the owner's `org.delete_*` and
//! `billing.notice` events; `messaging.events.v1` for channel/DM/call events; `billing.events.v1` for
//! billing-svc's `kind`-discriminated events (no `type`, no `eventId`: dedup hashes the raw bytes).
//!
//! `auto.offset.reset` is `latest` (legacy `StartOffset: LastOffset`): a newly subscribed topic must not
//! replay history as "news".
//!
//! Delivery guarantees (unchanged from the legacy, which this port keeps):
//! * up to 200 messages per batch (25 ms linger), ONE transaction per batch, offsets committed only after it
//!   commits; every event is claimed in `consumed_events` inside that transaction, so a redelivery is a no-op;
//! * a MALFORMED message (unparseable, bad ids, ...) is dead-lettered to `notification.events.v1.dlq` with its
//!   raw bytes and key AFTER the transaction committed, then its offset is committed with the batch (it keeps
//!   whatever it had already written, as in the legacy);
//! * a PERMANENT database error (SQLSTATE class 22, 23502, 23503, 23514) aborts the shared transaction, so the
//!   batch is re-projected one message per SAVEPOINT and only the offending message is dead-lettered;
//! * any other failure (including an auth-svc admins lookup failure) is TRANSIENT: nothing is committed and
//!   every partition is seeked back to the batch start. Legacy instead stopped the whole process
//!   (`c.stop()`) so the restart redelivered; seek-back is the equivalent the shared Rust pattern uses;
//! * mobile pushes are queued during the batch and handed to the dispatcher only AFTER the commit.
//!
//! Subscription: only the topics the broker has ([`crate::topics`]); a dropped topic appearing makes the loop
//! drop its client and re-subscribe (legacy `watchMissingTopics`).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use bliss_kafka::consumer::{Consumer as KafkaConsumer, ReceivedMessage};
use bliss_kafka::producer::{Message as KafkaMessage, Producer};
use bliss_kafka::security::SecurityConfig;
use bliss_kafka::stuck::StuckTracker;
use bliss_observability::time::UtcTime;
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::access::Access;
use crate::events::{self, *};
use crate::orgadmins::OrgAdmins;
use crate::push::{PushHandle, PushNotification};
use crate::repo::{RepoError, Repository, is_permanent};
use crate::text;
use crate::topics::{self, TopicLister};

pub const MAX_BATCH_SIZE: usize = 200;
pub const BATCH_LINGER: Duration = Duration::from_millis(25);
const FETCH_RETRY: Duration = Duration::from_secs(1);
const RECONNECT_BASE: Duration = Duration::from_secs(1);
const RECONNECT_MAX: Duration = Duration::from_secs(30);

/// Why one message could not be projected.
#[derive(Debug)]
pub enum HandleError {
    /// Dead-letter it (and still commit its offset).
    Malformed,
    Db(RepoError),
    /// Redeliver: never dead-letter.
    Transient(String),
}

impl From<RepoError> for HandleError {
    fn from(e: RepoError) -> Self {
        Self::Db(e)
    }
}

impl std::fmt::Display for HandleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed => f.write_str("malformed message"),
            Self::Db(e) => write!(f, "database: {e}"),
            Self::Transient(m) => f.write_str(m),
        }
    }
}

type Tx = bliss_db::Tx;

/// One notification to write plus the outbox event that announces it (legacy `notification`).
#[derive(Clone, Debug, Default)]
pub struct New {
    /// The id of the event that caused this; what the dedup claims when `dedup_event_id` is empty.
    pub source_event_id: String,
    pub dedup_event_id: String,
    pub source_type: String,
    pub org_id: String,
    pub recipient_id: String,
    pub kind: String,
    pub text: String,
    pub links: Links,
    /// Carried only into the push payload, never stored on the row.
    pub sender_id: String,
    pub sender_name: String,
    pub channel_name: String,
    pub preview: String,
    /// Claim the dedup id and push, but write no row and publish no event (channel rename).
    pub push_only: bool,
}

/// `uuid.NewSHA1(uuid.NameSpaceURL, ...)`: the legacy per-recipient dedup id. Needs SHA-1, which ring
/// exposes only as a legacy-digest.
pub fn name_uuid_url(name: &[u8]) -> Uuid {
    // NameSpaceURL = 6ba7b811-9dad-11d1-80b4-00c04fd430c8
    const NAMESPACE_URL: [u8; 16] = [
        0x6b, 0xa7, 0xb8, 0x11, 0x9d, 0xad, 0x11, 0xd1, 0x80, 0xb4, 0x00, 0xc0, 0x4f, 0xd4, 0x30,
        0xc8,
    ];
    let mut input = Vec::with_capacity(16 + name.len());
    input.extend_from_slice(&NAMESPACE_URL);
    input.extend_from_slice(name);
    let digest = ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, &input);
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest.as_ref()[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x50; // version 5 (SHA-1)
    bytes[8] = (bytes[8] & 0x3f) | 0x80; // RFC 4122 variant
    Uuid::from_bytes(bytes)
}

fn dedup_for(event_id: &str, recipient: &str) -> String {
    name_uuid_url(format!("{event_id}:{recipient}").as_bytes()).to_string()
}

/// `perRecipientDedupID`: billing events carry no eventId, so the raw message plus the recipient is hashed.
fn per_recipient_dedup(value: &[u8], recipient: &str) -> String {
    let mut key = Vec::with_capacity(value.len() + 1 + recipient.len());
    key.extend_from_slice(value);
    key.push(b':');
    key.extend_from_slice(recipient.as_bytes());
    name_uuid_url(&key).to_string()
}

fn malformed<T>(warning: &str) -> Result<T, HandleError> {
    tracing::warn!("{warning}");
    Err(HandleError::Malformed)
}

fn parse_id(value: &str, what: &str, event_id: &str) -> Result<Uuid, HandleError> {
    Uuid::parse_str(value).map_err(|_| {
        tracing::warn!(event_id, "invalid {what}, dead-lettering");
        HandleError::Malformed
    })
}

fn parse_opt(
    value: &Option<String>,
    what: &str,
    event_id: &str,
) -> Result<Option<Uuid>, HandleError> {
    value
        .as_deref()
        .map(|v| parse_id(v, what, event_id))
        .transpose()
}

fn some(s: &str) -> Option<String> {
    Some(s.to_owned())
}

/// Projects events onto a caller-owned transaction. Holds no Kafka state, so it is testable on its own.
pub struct Projector {
    pub repo: Repository,
    pub admins: OrgAdmins,
    pub push: Option<PushHandle>,
}

impl Projector {
    /// `handle`: ONE event onto the batch transaction. It never commits.
    pub async fn handle(
        &self,
        tx: &mut Tx,
        pending: &mut Vec<PushNotification>,
        value: &[u8],
    ) -> Result<(), HandleError> {
        let ev = match TaskEvent::decode(value) {
            Ok(ev) => ev,
            Err(_) => return malformed("unparseable task event"),
        };
        // The workspace is gone; its notifications go with it.
        if ev.type_ == TYPE_ORG_DELETED {
            return self.purge_org(tx, &ev.org_id).await;
        }
        if ev.type_ == TYPE_BILLING_NOTICE {
            return self.billing_notice(tx, pending, value).await;
        }
        if matches!(
            ev.type_.as_str(),
            TYPE_ORG_DELETE_REQUESTED | TYPE_ORG_DELETE_CANCELLED | TYPE_ORG_DELETE_EXPIRING
        ) {
            return self.org_delete_notice(tx, pending, value).await;
        }
        if ev.type_ == TYPE_CHANNEL_MEMBER_JOINED {
            return self.channel_member_joined(tx, pending, value).await;
        }
        if ev.type_ == TYPE_CHANNEL_RENAMED {
            return self.channel_renamed(tx, pending, value).await;
        }
        if ev.type_ == TYPE_MESSAGE_CREATED {
            return self.message_created(tx, pending, value).await;
        }
        if ev.type_ == TYPE_CHANNEL_MESSAGE_CREATED {
            return self.channel_message_created(tx, pending, value).await;
        }
        // billing-svc events carry no `type`; an empty one is the only signal to try that shape.
        if ev.type_.is_empty() {
            return self.billing_event(tx, pending, value).await;
        }
        if matches!(
            ev.type_.as_str(),
            TYPE_CALL_SCHEDULED
                | TYPE_CALL_RING
                | TYPE_CALL_STARTED
                | TYPE_CALL_ENDED
                | TYPE_CALL_MISSED
        ) {
            return self.call_notification(tx, pending, value).await;
        }

        let (kind, body) = match ev.type_.as_str() {
            TYPE_TASK_ASSIGNED => (
                KIND_TASK_ASSIGNED,
                text::task_assigned_text(&ev.sender_username, &ev.title),
            ),
            TYPE_TASK_ACKNOWLEDGED => (
                KIND_TASK_ACKNOWLEDGED,
                format!("Task acknowledged by {}", ev.assignee_username),
            ),
            TYPE_TASK_COMPLETED => (
                KIND_TASK_COMPLETED,
                format!("Task completed by {}", ev.assignee_username),
            ),
            TYPE_TASK_IGNORED => (
                KIND_TASK_IGNORED,
                format!("Task ignored by {}", ev.assignee_username),
            ),
            TYPE_TASK_LEFT => (
                KIND_TASK_LEFT,
                format!("Task left by {}", ev.assignee_username),
            ),
            TYPE_TASK_WITHDRAWN => (KIND_TASK_WITHDRAWN, "Task allocation withdrawn".to_owned()),
            _ => return Ok(()), // ignore other event types
        };
        let task_id = if ev.task_id.is_empty() {
            None
        } else {
            some(&ev.task_id)
        };
        let recipient = if matches!(ev.type_.as_str(), TYPE_TASK_ASSIGNED | TYPE_TASK_WITHDRAWN) {
            ev.assignee_id.clone()
        } else {
            ev.sender_id.clone()
        };
        self.create(
            tx,
            pending,
            New {
                source_event_id: ev.event_id,
                source_type: ev.type_,
                org_id: ev.org_id,
                recipient_id: recipient,
                kind: kind.to_owned(),
                text: body,
                links: Links {
                    task_id,
                    ..Links::default()
                },
                ..New::default()
            },
        )
        .await
    }

    async fn channel_member_joined(
        &self,
        tx: &mut Tx,
        pending: &mut Vec<PushNotification>,
        value: &[u8],
    ) -> Result<(), HandleError> {
        let Ok(ev) = ChannelMemberJoined::decode(value) else {
            return malformed("unparseable channel.member.joined");
        };
        // Only "added by someone else" is news; a self-join, or a producer older than `actorId`, is quiet.
        if ev.user_id.is_empty() || ev.actor_id.is_empty() || ev.actor_id == ev.user_id {
            return Ok(());
        }
        self.create(
            tx,
            pending,
            New {
                source_event_id: ev.event_id,
                source_type: ev.type_,
                org_id: ev.org_id,
                recipient_id: ev.user_id,
                kind: KIND_CHANNEL_ADDED.to_owned(),
                text: text::channel_added_text(&ev.actor_display_name, &ev.channel_name),
                links: Links {
                    channel_id: Some(ev.channel_id),
                    ..Links::default()
                },
                ..New::default()
            },
        )
        .await
    }

    /// Push-only: no row, no bell entry, no `notification.created`.
    async fn channel_renamed(
        &self,
        tx: &mut Tx,
        pending: &mut Vec<PushNotification>,
        value: &[u8],
    ) -> Result<(), HandleError> {
        let Ok(ev) = ChannelRenamed::decode(value) else {
            return malformed("unparseable channel.renamed");
        };
        if ev.actor_id.is_empty() || ev.new_name.is_empty() || ev.old_name == ev.new_name {
            return Ok(());
        }
        let body = text::channel_renamed_text(&ev.actor_display_name, &ev.old_name, &ev.new_name);
        for member in &ev.members {
            if member.is_empty() || *member == ev.actor_id {
                continue;
            }
            self.create(
                tx,
                pending,
                New {
                    source_event_id: ev.event_id.clone(),
                    dedup_event_id: dedup_for(&ev.event_id, member),
                    source_type: ev.type_.clone(),
                    org_id: ev.org_id.clone(),
                    recipient_id: member.clone(),
                    kind: KIND_CHANNEL_RENAMED.to_owned(),
                    text: body.clone(),
                    links: Links {
                        channel_id: Some(ev.channel_id.clone()),
                        ..Links::default()
                    },
                    sender_id: ev.actor_id.clone(),
                    sender_name: ev.actor_display_name.clone(),
                    channel_name: ev.new_name.clone(),
                    push_only: true,
                    ..New::default()
                },
            )
            .await?;
        }
        Ok(())
    }

    async fn message_created(
        &self,
        tx: &mut Tx,
        pending: &mut Vec<PushNotification>,
        value: &[u8],
    ) -> Result<(), HandleError> {
        let Ok(ev) = MessageCreated::decode(value) else {
            return malformed("unparseable message.created");
        };
        if ev.origin == "mail"
            || !ev.kind.is_empty()
            || ev.sender_id.is_empty()
            || ev.recipient_id.is_empty()
            || ev.sender_id == ev.recipient_id
        {
            return Ok(());
        }
        let name = if ev.sender_display_name.is_empty() {
            ev.sender_username.clone()
        } else {
            ev.sender_display_name.clone()
        };
        self.create(
            tx,
            pending,
            New {
                source_event_id: ev.event_id,
                source_type: ev.type_,
                org_id: ev.org_id,
                recipient_id: ev.recipient_id,
                kind: KIND_DM_MESSAGE.to_owned(),
                text: text::message_text(&name, &ev.body),
                links: Links {
                    conversation_id: Some(ev.conversation_id),
                    message_id: Some(ev.message_id),
                    ..Links::default()
                },
                sender_id: ev.sender_id,
                sender_name: name,
                preview: text::message_preview(&ev.body),
                ..New::default()
            },
        )
        .await
    }

    async fn channel_message_created(
        &self,
        tx: &mut Tx,
        pending: &mut Vec<PushNotification>,
        value: &[u8],
    ) -> Result<(), HandleError> {
        let Ok(ev) = ChannelMessageCreated::decode(value) else {
            return malformed("unparseable channel.message.created");
        };
        if ev.kind == "channel_created" {
            return self.channel_created(tx, pending, &ev).await;
        }
        if !ev.kind.is_empty() || ev.sender_id.is_empty() {
            return Ok(());
        }
        let name = if ev.sender_display_name.is_empty() {
            ev.sender_username.clone()
        } else {
            ev.sender_display_name.clone()
        };
        let body = text::channel_message_text(&name, &ev.channel_name, &ev.body);
        let preview = text::message_preview(&ev.body);
        for member in &ev.members {
            if member.is_empty() || *member == ev.sender_id {
                continue;
            }
            self.create(
                tx,
                pending,
                New {
                    source_event_id: ev.event_id.clone(),
                    dedup_event_id: dedup_for(&ev.event_id, member),
                    source_type: ev.type_.clone(),
                    org_id: ev.org_id.clone(),
                    recipient_id: member.clone(),
                    kind: KIND_CHANNEL_MESSAGE.to_owned(),
                    text: body.clone(),
                    links: Links {
                        channel_id: Some(ev.channel_id.clone()),
                        message_id: Some(ev.message_id.clone()),
                        ..Links::default()
                    },
                    sender_id: ev.sender_id.clone(),
                    sender_name: name.clone(),
                    channel_name: ev.channel_name.clone(),
                    preview: preview.clone(),
                    ..New::default()
                },
            )
            .await?;
        }
        Ok(())
    }

    /// Every member a channel was created with, other than its creator, once.
    async fn channel_created(
        &self,
        tx: &mut Tx,
        pending: &mut Vec<PushNotification>,
        ev: &ChannelMessageCreated,
    ) -> Result<(), HandleError> {
        if ev.sender_id.is_empty() {
            return Ok(());
        }
        let name = if ev.sender_display_name.is_empty() {
            ev.sender_username.clone()
        } else {
            ev.sender_display_name.clone()
        };
        for member in &ev.members {
            if member.is_empty() || *member == ev.sender_id {
                continue;
            }
            self.create(
                tx,
                pending,
                New {
                    source_event_id: ev.event_id.clone(),
                    dedup_event_id: dedup_for(&ev.event_id, member),
                    source_type: ev.type_.clone(),
                    org_id: ev.org_id.clone(),
                    recipient_id: member.clone(),
                    kind: KIND_CHANNEL_CREATED.to_owned(),
                    text: text::channel_created_text(&name, &ev.channel_name),
                    links: Links {
                        channel_id: Some(ev.channel_id.clone()),
                        message_id: Some(ev.message_id.clone()),
                        ..Links::default()
                    },
                    ..New::default()
                },
            )
            .await?;
        }
        Ok(())
    }

    async fn call_notification(
        &self,
        tx: &mut Tx,
        pending: &mut Vec<PushNotification>,
        value: &[u8],
    ) -> Result<(), HandleError> {
        let Ok(ev) = CallLifecycle::decode(value) else {
            return malformed("unparseable call notification event");
        };
        let (kind, body, links_call) = text::call_notice(&ev);
        if kind.is_empty() {
            return Ok(()); // e.g. a call that ended normally: nothing to tell anyone
        }
        if ev.call_id.is_empty() || ev.kind.is_empty() {
            return Err(HandleError::Malformed);
        }
        let call_id = if links_call {
            Some(ev.call_id.clone())
        } else {
            None
        };
        for recipient in &ev.members {
            if recipient.is_empty() || *recipient == ev.actor_id {
                continue;
            }
            self.create(
                tx,
                pending,
                New {
                    source_event_id: ev.event_id.clone(),
                    dedup_event_id: dedup_for(&ev.event_id, recipient),
                    source_type: ev.type_.clone(),
                    org_id: ev.org_id.clone(),
                    recipient_id: recipient.clone(),
                    kind: kind.to_owned(),
                    text: body.clone(),
                    links: Links {
                        call_id: call_id.clone(),
                        ..Links::default()
                    },
                    ..New::default()
                },
            )
            .await?;
        }
        Ok(())
    }

    /// The owner's deletion notice; an ownerless org informs its admins instead.
    async fn org_delete_notice(
        &self,
        tx: &mut Tx,
        pending: &mut Vec<PushNotification>,
        value: &[u8],
    ) -> Result<(), HandleError> {
        let Ok(ev) = OrgDeleteEvent::decode(value) else {
            return malformed("unparseable org delete notice");
        };
        if Uuid::parse_str(&ev.event_id).is_err() {
            return malformed("org delete notice without a valid eventId, dead-lettering");
        }
        if Uuid::parse_str(&ev.org_id).is_err() {
            return malformed("org delete notice without a valid orgId, dead-lettering");
        }
        let ownerless = ev.owner_user_id.is_empty();
        let recipients = if ownerless {
            let admins = self.lookup_admins(&ev.org_id).await?;
            if admins.is_empty() {
                tracing::warn!(org_id = %ev.org_id, "org delete notice has nobody to tell: no owner and no admins");
                return Ok(());
            }
            admins
        } else {
            vec![ev.owner_user_id.clone()]
        };
        let (kind, body) = text::org_delete_text(&ev, ownerless);
        for recipient in &recipients {
            if recipient.is_empty() {
                continue;
            }
            self.create(
                tx,
                pending,
                New {
                    source_event_id: ev.event_id.clone(),
                    dedup_event_id: dedup_for(&ev.event_id, recipient),
                    source_type: ev.type_.clone(),
                    org_id: ev.org_id.clone(),
                    recipient_id: recipient.clone(),
                    kind: kind.to_owned(),
                    text: body.clone(),
                    ..New::default()
                },
            )
            .await?;
        }
        Ok(())
    }

    /// auth-svc's `billing.notice`: one event per recipient. No `recipientUserId` is a platform alert.
    async fn billing_notice(
        &self,
        tx: &mut Tx,
        pending: &mut Vec<PushNotification>,
        value: &[u8],
    ) -> Result<(), HandleError> {
        let Ok(ev) = BillingNoticeEvent::decode(value) else {
            return malformed("unparseable billing notice");
        };
        if ev.recipient_user_id.is_empty() {
            return Ok(());
        }
        for id in [&ev.event_id, &ev.org_id, &ev.recipient_user_id] {
            if Uuid::parse_str(id).is_err() {
                return malformed("billing notice with an invalid id, dead-lettering");
            }
        }
        self.create(
            tx,
            pending,
            New {
                source_event_id: ev.event_id.clone(),
                dedup_event_id: dedup_for(&ev.event_id, &ev.recipient_user_id),
                source_type: ev.type_.clone(),
                org_id: ev.org_id.clone(),
                recipient_id: ev.recipient_user_id.clone(),
                kind: KIND_SUBSCRIPTION_NOTICE.to_owned(),
                text: text::billing_notice_text(&ev),
                ..New::default()
            },
        )
        .await
    }

    /// billing-svc: grace/suspension go to the affected member AND every admin (one notice if both);
    /// low balance goes to admins only.
    async fn billing_event(
        &self,
        tx: &mut Tx,
        pending: &mut Vec<PushNotification>,
        value: &[u8],
    ) -> Result<(), HandleError> {
        let Ok(ev) = BillingEvent::decode(value) else {
            return malformed("unparseable billing event");
        };
        match ev.kind.as_str() {
            BILLING_KIND_GRACE_STARTED | BILLING_KIND_SUSPENDED => {
                self.billing_membership_notice(tx, pending, value, &ev)
                    .await
            }
            BILLING_KIND_LOW_BALANCE => self.billing_low_balance(tx, pending, value, &ev).await,
            _ => Ok(()),
        }
    }

    async fn billing_membership_notice(
        &self,
        tx: &mut Tx,
        pending: &mut Vec<PushNotification>,
        value: &[u8],
        ev: &BillingEvent,
    ) -> Result<(), HandleError> {
        if ev.org_id.is_empty() || ev.user_id.is_empty() {
            return malformed("billing membership event missing orgId/userId, dead-lettering");
        }
        let (kind, member_text, admin_text) = if ev.kind == BILLING_KIND_GRACE_STARTED {
            (
                KIND_MEMBERSHIP_GRACE_STARTED,
                "Your membership billing is past due. Top up your organization's credits before the grace period ends to avoid suspension.",
                "A membership in your organization is past due. Top up your organization's credits before the grace period ends to avoid suspension.",
            )
        } else {
            (
                KIND_MEMBERSHIP_SUSPENDED,
                "Your membership has been suspended for non-payment. Top up your organization's credits to restore access.",
                "A membership in your organization has been suspended for non-payment. Top up your organization's credits to restore access.",
            )
        };
        let admins = self.lookup_admins(&ev.org_id).await?;
        // A set: the affected member may ALSO be an admin and must get exactly one notification.
        let mut recipients = vec![ev.user_id.clone()];
        for id in admins {
            if !recipients.contains(&id) {
                recipients.push(id);
            }
        }
        for recipient in recipients {
            // The affected member's own copy is phrased about THEM, even if they are also an admin.
            let body = if recipient == ev.user_id {
                member_text
            } else {
                admin_text
            };
            self.create(
                tx,
                pending,
                New {
                    source_event_id: per_recipient_dedup(value, &recipient),
                    source_type: ev.kind.clone(),
                    org_id: ev.org_id.clone(),
                    recipient_id: recipient,
                    kind: kind.to_owned(),
                    text: body.to_owned(),
                    ..New::default()
                },
            )
            .await?;
        }
        Ok(())
    }

    async fn billing_low_balance(
        &self,
        tx: &mut Tx,
        pending: &mut Vec<PushNotification>,
        value: &[u8],
        ev: &BillingEvent,
    ) -> Result<(), HandleError> {
        if ev.org_id.is_empty() {
            return malformed("billing low_balance event missing orgId, dead-lettering");
        }
        let admins = self.lookup_admins(&ev.org_id).await?;
        if admins.is_empty() {
            tracing::info!(org_id = %ev.org_id, "membership.low_balance: org has no admins to notify");
            return Ok(());
        }
        let body = format!(
            "Your organization's credit balance is low ({} credits, threshold {}). Top up to avoid a billing grace period.",
            ev.balance, ev.threshold_credits
        );
        for recipient in admins {
            self.create(
                tx,
                pending,
                New {
                    source_event_id: per_recipient_dedup(value, &recipient),
                    source_type: ev.kind.clone(),
                    org_id: ev.org_id.clone(),
                    recipient_id: recipient,
                    kind: KIND_MEMBERSHIP_LOW_BALANCE.to_owned(),
                    text: body.clone(),
                    ..New::default()
                },
            )
            .await?;
        }
        Ok(())
    }

    /// Every failure is returned as TRANSIENT: never swallowed into an empty list, never dead-lettered.
    async fn lookup_admins(&self, org_id: &str) -> Result<Vec<String>, HandleError> {
        self.admins
            .admin_user_ids(org_id)
            .await
            .map_err(|e| HandleError::Transient(format!("org admins lookup for {org_id}: {e}")))
    }

    /// `purgeOrg`: idempotent and deliberately not dedup-guarded.
    async fn purge_org(&self, tx: &mut Tx, org_id: &str) -> Result<(), HandleError> {
        if org_id.is_empty() {
            tracing::warn!("org.deleted with no orgId");
            return Ok(());
        }
        let org = Uuid::parse_str(org_id).map_err(|e| RepoError::invalid_input(e.to_string()))?;
        let (notifications, outbox) = self.repo.purge_org(tx, org).await?;
        tracing::warn!(org_id, notifications, outbox, "org purged");
        Ok(())
    }

    /// The single choke point every notification passes through, exactly once per source event.
    pub async fn create(
        &self,
        tx: &mut Tx,
        pending: &mut Vec<PushNotification>,
        mut n: New,
    ) -> Result<(), HandleError> {
        n.text = text::sanitize_text(&n.text);
        let event_id = parse_id(&n.source_event_id, "eventId", &n.source_event_id)?;
        let org_id = parse_id(&n.org_id, "orgId", &n.source_event_id)?;
        let recipient_id = parse_id(&n.recipient_id, "recipientId", &n.source_event_id)?;
        let task_id = parse_opt(&n.links.task_id, "taskId", &n.source_event_id)?;
        let channel_id = parse_opt(&n.links.channel_id, "channelId", &n.source_event_id)?;
        let conversation_id = parse_opt(
            &n.links.conversation_id,
            "conversationId",
            &n.source_event_id,
        )?;
        let message_id = parse_opt(&n.links.message_id, "messageId", &n.source_event_id)?;
        let call_id = parse_opt(&n.links.call_id, "callId", &n.source_event_id)?;
        let dedup_id = if n.dedup_event_id.is_empty() {
            event_id
        } else {
            parse_id(&n.dedup_event_id, "dedup event id", &n.source_event_id)?
        };

        // Dedup: claim this event id; a duplicate inside the SAME batch is caught too.
        if !self.repo.claim_event(tx, dedup_id).await? {
            tracing::info!(event_id = %n.source_event_id, "duplicate event skipped");
            return Ok(());
        }
        let notification_id = Uuid::now_v7();
        if n.push_only {
            self.queue_push(pending, &notification_id.to_string(), &n);
            tracing::info!(r#type = %n.source_type, notification_id = %notification_id, recipient_id = %n.recipient_id, "push-only notification queued");
            return Ok(());
        }
        self.repo
            .insert_notification(
                tx,
                notification_id,
                org_id,
                recipient_id,
                &n.kind,
                &n.text,
                task_id,
                channel_id,
                conversation_id,
                message_id,
                call_id,
            )
            .await?;
        let out_id = Uuid::now_v7();
        let payload = events::notification_created_json(
            &out_id.to_string(),
            &n.org_id,
            &UtcTime::now().rfc3339_millis(),
            &notification_id.to_string(),
            &n.recipient_id,
            &n.kind,
            &n.text,
            &n.links,
        );
        self.repo
            .enqueue_outbox(
                tx,
                out_id,
                TOPIC_NOTIFICATION,
                &n.recipient_id,
                org_id,
                &payload,
            )
            .await?;
        self.queue_push(pending, &notification_id.to_string(), &n);
        tracing::info!(r#type = %n.source_type, notification_id = %notification_id, recipient_id = %n.recipient_id, "notification created");
        Ok(())
    }

    fn queue_push(&self, pending: &mut Vec<PushNotification>, id: &str, n: &New) {
        if self.push.is_none() {
            return;
        }
        let get = |o: &Option<String>| o.clone().unwrap_or_default();
        pending.push(PushNotification {
            id: id.to_owned(),
            recipient_id: n.recipient_id.clone(),
            org_id: n.org_id.clone(),
            kind: n.kind.clone(),
            text: n.text.clone(),
            task_id: get(&n.links.task_id),
            channel_id: get(&n.links.channel_id),
            conversation_id: get(&n.links.conversation_id),
            message_id: get(&n.links.message_id),
            call_id: get(&n.links.call_id),
            sender_id: n.sender_id.clone(),
            sender_name: n.sender_name.clone(),
            channel_name: n.channel_name.clone(),
            preview: n.preview.clone(),
        });
    }

    /// `handleIsolated`: `handle` under a savepoint, so a database error aborts only this message's writes.
    async fn handle_isolated(
        &self,
        tx: &mut Tx,
        pending: &mut Vec<PushNotification>,
        value: &[u8],
    ) -> Result<(), HandleError> {
        sqlx::query("SAVEPOINT notification_msg")
            .execute(tx.conn())
            .await
            .map_err(|e| HandleError::Db(e.into()))?;
        let queued = pending.len();
        let result = self.handle(tx, pending, value).await;
        match &result {
            Ok(()) | Err(HandleError::Malformed) => {
                sqlx::query("RELEASE SAVEPOINT notification_msg")
                    .execute(tx.conn())
                    .await
                    .map_err(|e| HandleError::Db(e.into()))?;
            }
            Err(_) => {
                let _ = sqlx::query("ROLLBACK TO SAVEPOINT notification_msg")
                    .execute(tx.conn())
                    .await;
                let _ = sqlx::query("RELEASE SAVEPOINT notification_msg")
                    .execute(tx.conn())
                    .await;
                pending.truncate(queued); // this message's writes were rolled back, so its pushes are dropped too
            }
        }
        result
    }

    /// `projectBatch`: the indices of the messages to dead-letter, or the reason the batch was abandoned.
    pub async fn project_batch(&self, payloads: &[&[u8]]) -> Result<Vec<usize>, String> {
        match self.project_once(payloads, false).await {
            Err(ProjectError::Isolate) => {
                tracing::warn!(
                    batch = payloads.len(),
                    "permanent database error; reprocessing the batch one message at a time"
                );
                self.project_once(payloads, true)
                    .await
                    .map_err(ProjectError::reason)
            }
            other => other.map_err(ProjectError::reason),
        }
    }

    async fn project_once(
        &self,
        payloads: &[&[u8]],
        isolate: bool,
    ) -> Result<Vec<usize>, ProjectError> {
        let mut tx = Access::System
            .begin(self.repo.db())
            .await
            .map_err(|e| ProjectError::Abandon(format!("begin batch tx failed: {e}")))?;
        let mut pending: Vec<PushNotification> = Vec::new();
        let mut poison = Vec::new();
        for (index, value) in payloads.iter().enumerate() {
            let result = if isolate {
                self.handle_isolated(&mut tx, &mut pending, value).await
            } else {
                self.handle(&mut tx, &mut pending, value).await
            };
            match result {
                Ok(()) => {}
                Err(HandleError::Malformed) => poison.push(index),
                Err(HandleError::Db(e)) if is_permanent(&e) => {
                    if !isolate {
                        return Err(ProjectError::Isolate);
                    }
                    tracing::error!(error = %e, index, "permanent database error on one message; dead-lettering it");
                    poison.push(index);
                }
                Err(e) => return Err(ProjectError::Abandon(format!("handle message failed: {e}"))),
            }
        }
        tx.commit()
            .await
            .map_err(|e| ProjectError::Abandon(format!("commit batch tx failed: {e}")))?;
        // Push only what is durably committed. A redelivered event is skipped by the dedup claim, so it
        // never reaches `pending` twice.
        if let Some(handle) = &self.push
            && !pending.is_empty()
        {
            handle.notify(pending);
        }
        Ok(poison)
    }
}

enum ProjectError {
    Isolate,
    Abandon(String),
}

impl ProjectError {
    fn reason(self) -> String {
        match self {
            Self::Isolate => "permanent database error in batch; isolating".to_owned(),
            Self::Abandon(r) => r,
        }
    }
}

// ---- the Kafka loop -----------------------------------------------------------------------------

pub struct KafkaLoop {
    pub projector: Projector,
    pub brokers: Vec<String>,
    pub security: SecurityConfig,
}

fn backoff(attempt: u32) -> Duration {
    RECONNECT_BASE
        .saturating_mul(1u32 << attempt.min(5))
        .min(RECONNECT_MAX)
}

async fn wait_for(shutdown: &mut watch::Receiver<bool>, duration: Duration) -> bool {
    tokio::select! {
        () = tokio::time::sleep(duration) => false,
        _ = shutdown.changed() => *shutdown.borrow(),
    }
}

/// (topic, partition) -> (first offset, last offset) of a batch.
fn offsets(batch: &[ReceivedMessage]) -> BTreeMap<(String, i32), (i64, i64)> {
    let mut out: BTreeMap<(String, i32), (i64, i64)> = BTreeMap::new();
    for m in batch {
        let e = out
            .entry((m.topic.clone(), m.partition))
            .or_insert((m.offset, m.offset));
        e.0 = e.0.min(m.offset);
        e.1 = e.1.max(m.offset);
    }
    out
}

impl KafkaLoop {
    pub fn spawn(self: Arc<Self>, mut shutdown: watch::Receiver<bool>) -> JoinHandle<()> {
        tokio::spawn(async move {
            // ONE tracker across reconnects (the stuck-consumer alert has `for: 30m`); zeroed only on a
            // deliberate stop.
            let mut stuck = StuckTracker::new("notification-svc", GROUP_ID);
            let dlq = Producer::new(
                self.brokers.clone(),
                TOPIC_NOTIFICATION_DLQ,
                self.security.clone(),
            )
            .client_id("notification-svc");
            let lister = topics::broker_lister(self.brokers.clone(), self.security.clone());
            let timing = topics::Timing::default();
            let mut attempt = 0u32;
            while !*shutdown.borrow() {
                // Only topics the broker has (topics.rs): one absent topic must not silence the others.
                let (subscribed, missing) =
                    topics::resolve_subscription(&lister, &CONSUMED_TOPICS, &timing, &mut shutdown)
                        .await;
                if *shutdown.borrow() {
                    break;
                }
                let subscribed_refs: Vec<&str> = subscribed.iter().map(String::as_str).collect();
                let consumer = match KafkaConsumer::with_offset_reset(
                    &self.brokers,
                    GROUP_ID,
                    &subscribed_refs,
                    self.security.clone(),
                    "latest",
                ) {
                    Ok(c) => c,
                    Err(error) => {
                        let delay = backoff(attempt);
                        attempt = attempt.saturating_add(1);
                        tracing::warn!(error = %error, next_delay_s = delay.as_secs(), "kafka_connect_retry");
                        if wait_for(&mut shutdown, delay).await {
                            break;
                        }
                        continue;
                    }
                };
                attempt = 0;
                tracing::info!(topics = ?subscribed, group = GROUP_ID, "consumer_connected");
                // Legacy `Run`: the watcher exists only when something was dropped from the subscription. It
                // wakes `consume` (legacy: `c.stop()`), which returns so this loop re-resolves and reconnects.
                let resubscribe = Arc::new(Notify::new());
                let watcher = if missing.is_empty() {
                    None
                } else {
                    let wake = resubscribe.clone();
                    let lister: TopicLister = lister.clone();
                    Some(tokio::spawn(async move {
                        topics::watch_missing_topics(lister, missing, timing).await;
                        wake.notify_one();
                    }))
                };
                let result = self
                    .consume(&consumer, &dlq, &mut stuck, &mut shutdown, &resubscribe)
                    .await;
                if let Some(watcher) = watcher {
                    watcher.abort();
                }
                if let Err(error) = result {
                    tracing::warn!(error = %error, "consume_loop_error_reconnecting");
                    if wait_for(&mut shutdown, FETCH_RETRY).await {
                        break;
                    }
                }
            }
            stuck.on_shutdown();
            tracing::info!("consumer_stopped");
        })
    }

    fn seek_back(consumer: &KafkaConsumer, batch: &[ReceivedMessage]) {
        for ((topic, partition), (first, _)) in offsets(batch) {
            if let Err(error) = consumer.seek(&topic, partition, first) {
                tracing::error!(error = %error, topic, partition, "seek back failed");
            }
        }
    }

    async fn consume(
        &self,
        consumer: &KafkaConsumer,
        dlq: &Producer,
        stuck: &mut StuckTracker,
        shutdown: &mut watch::Receiver<bool>,
        resubscribe: &Notify,
    ) -> Result<(), String> {
        while !*shutdown.borrow() {
            // The first fetch is unbounded: an idle consumer parks on the broker. Only once there IS work
            // does the linger apply. A dropped topic appearing ends it too (the previous batch is already
            // committed here, so nothing is in flight).
            let first = tokio::select! {
                _ = shutdown.changed() => return Ok(()),
                () = resubscribe.notified() => return Ok(()),
                result = consumer.recv() => result,
            };
            let first = match first {
                Ok(m) => m,
                Err(error) => {
                    tracing::error!(error = %error, "fetch message failed");
                    if wait_for(shutdown, FETCH_RETRY).await {
                        return Ok(());
                    }
                    continue;
                }
            };
            let mut batch = vec![first];
            // A failure here may have swallowed messages; reconnecting resumes from the committed offsets.
            batch.extend(
                consumer
                    .recv_batch(MAX_BATCH_SIZE - 1, BATCH_LINGER)
                    .await
                    .map_err(|e| e.to_string())?,
            );
            stuck.on_batch_fetched(&batch);

            let payloads: Vec<&[u8]> = batch
                .iter()
                .map(|m| m.payload.as_deref().unwrap_or(&[]))
                .collect();
            let poison = match self.projector.project_batch(&payloads).await {
                Ok(p) => p,
                Err(reason) => {
                    tracing::error!(
                        reason,
                        batch = batch.len(),
                        "batch abandoned; seeking back for redelivery"
                    );
                    Self::seek_back(consumer, &batch);
                    if wait_for(shutdown, FETCH_RETRY).await {
                        return Ok(());
                    }
                    continue;
                }
            };
            // Durable now. Dead-letter the poison, and only then advance offsets: if the DLQ produce fails
            // the batch redelivers, which is the safe direction (dedup makes the redo free).
            let mut dead_lettered_all = true;
            for index in poison {
                let m = &batch[index];
                let message = KafkaMessage {
                    key: m.key.clone().unwrap_or_default(),
                    value: m.payload.clone().unwrap_or_default(),
                };
                if let Err(error) = dlq.publish(&[message]).await {
                    tracing::error!(error = %error, "dead-letter produce failed; batch abandoned, seeking back for redelivery");
                    dead_lettered_all = false;
                    break;
                }
                tracing::warn!(
                    topic = TOPIC_NOTIFICATION_DLQ,
                    bytes = m.payload.as_ref().map_or(0, Vec::len),
                    "dlq: poison message dead-lettered"
                );
            }
            if !dead_lettered_all {
                Self::seek_back(consumer, &batch);
                if wait_for(shutdown, FETCH_RETRY).await {
                    return Ok(());
                }
                continue;
            }
            for ((topic, partition), (_, last)) in offsets(&batch) {
                consumer
                    .commit_offset(&topic, partition, last)
                    .map_err(|e| e.to_string())?;
            }
            stuck.on_commit(batch.iter().map(|m| m.topic.as_str()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_per_recipient_dedup_id_is_a_version_5_uuid_over_the_url_namespace() {
        // Only the shape is asserted: no Go-computed reference vector was available (nothing is executed here).
        let id = name_uuid_url(b"abc");
        assert_eq!(id.get_version_num(), 5);
        assert_eq!(id, name_uuid_url(b"abc"));
        assert_ne!(id, name_uuid_url(b"abd"));
        assert_ne!(
            per_recipient_dedup(b"m", "a"),
            per_recipient_dedup(b"m", "b")
        );
        assert_eq!(dedup_for("e", "r"), name_uuid_url(b"e:r").to_string());
    }

    #[test]
    fn offsets_group_by_partition() {
        let m = |t: &str, p: i32, o: i64| ReceivedMessage {
            topic: t.into(),
            partition: p,
            offset: o,
            key: None,
            payload: None,
            headers: vec![],
            timestamp: None,
        };
        let o = offsets(&[m("a", 0, 5), m("a", 0, 3), m("a", 1, 9), m("b", 0, 1)]);
        assert_eq!(o[&("a".to_owned(), 0)], (3, 5));
        assert_eq!(o[&("a".to_owned(), 1)], (9, 9));
        assert_eq!(o.len(), 3);
    }

    #[test]
    fn reconnect_backoff_is_bounded() {
        assert_eq!(backoff(0), Duration::from_secs(1));
        assert_eq!(backoff(5), Duration::from_secs(30));
        assert_eq!(backoff(40), Duration::from_secs(30));
    }
}
