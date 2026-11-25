//! The ws-gateway-facing store operations: `MarkDelivered` (`receipts.go`), `HydrateMessages` (`hydrate.go`) and
//! `IsBlockedPair` (`messages.go`). All three are trusted internal paths that resolve the org FROM the row, so they run
//! in the BYPASS scope exactly like Go's `setBypassGUC`.
//!
//! DIFFERENCE: the Go hydrate warms DEK versions and decrypts AFTER releasing the pooled connection; here the bodies
//! are decrypted inside the same transaction (holds one connection a little longer; same results).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Serialize;
use sqlx::Row;
use uuid::Uuid;

use super::{Store, ordered_pair, retry};
use crate::apierror::StoreError;
use crate::crypto_boundary;
use crate::events::{MessageDelivered, TYPE_MESSAGE_DELIVERED};
use crate::metrics::DELIVERY_ACK_LATENCY;
use crate::outbox::{insert_outbox_batch, now_iso};

const TS_FORMAT: &str = "to_char({col} AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')";

/// `HydratedMessage` as ws-gateway reads it (`internal_hydrate.go` `hydrateMessageResp`): field order and omit rules.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct HydratedMessage {
    #[serde(rename = "orgId")]
    pub org_id: String,
    #[serde(rename = "clientMsgId")]
    pub client_msg_id: String,
    #[serde(rename = "messageId")]
    pub message_id: String,
    #[serde(rename = "conversationId")]
    pub conversation_id: String,
    #[serde(rename = "threadId", skip_serializing_if = "String::is_empty")]
    pub thread_id: String,
    #[serde(rename = "parentMessageId", skip_serializing_if = "String::is_empty")]
    pub parent_message_id: String,
    #[serde(rename = "isThreadRoot")]
    pub is_thread_root: bool,
    pub seq: i64,
    #[serde(rename = "senderId")]
    pub sender_id: String,
    #[serde(rename = "recipientId")]
    pub recipient_id: String,
    pub body: String,
    #[serde(rename = "occurredAt")]
    pub occurred_at: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub origin: String,
    #[serde(rename = "replyToId", skip_serializing_if = "String::is_empty")]
    pub reply_to_id: String,
    #[serde(rename = "isForward", skip_serializing_if = "std::ops::Not::not")]
    pub is_forward: bool,
    #[serde(rename = "forwardPlatform", skip_serializing_if = "String::is_empty")]
    pub forward_platform: String,
}

struct Candidate {
    message_id: Uuid,
    org_id: Uuid,
    conversation_id: Uuid,
    sender_id: Uuid,
    thread_id: Option<Uuid>,
    age_seconds: f64,
}

impl Store {
    /// `MarkDelivered`: idempotently upsert `message_delivery` for the recipient's messages and emit one
    /// `message.delivered` per newly delivered message (outbox, key = conversation). Self-deliveries, messages the
    /// recipient is not a participant of, and unknown ids are silently ignored.
    pub async fn mark_delivered(
        &self,
        recipient: Uuid,
        message_ids: &[Uuid],
    ) -> Result<(), StoreError> {
        if message_ids.is_empty() {
            return Ok(());
        }
        retry(|| self.mark_delivered_once(recipient, message_ids)).await
    }

    async fn mark_delivered_once(
        &self,
        recipient: Uuid,
        message_ids: &[Uuid],
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_bypass().await?;
        let rows = sqlx::query(
            "SELECT id, org_id, conversation_id, sender_id, thread_id, \
                    EXTRACT(EPOCH FROM (now() - created_at))::float8 AS age \
               FROM messages WHERE id = ANY($1)",
        )
        .bind(message_ids)
        .fetch_all(tx.conn())
        .await?;
        let mut candidates = Vec::with_capacity(rows.len());
        for row in &rows {
            candidates.push(Candidate {
                message_id: row.try_get("id")?,
                org_id: row.try_get("org_id")?,
                conversation_id: row.try_get("conversation_id")?,
                sender_id: row.try_get("sender_id")?,
                thread_id: row.try_get("thread_id")?,
                age_seconds: row.try_get("age")?,
            });
        }

        // filterDeliverableTx: the recipient must be a participant (conversation) or thread member of the SAME org.
        let mut conv_ids: Vec<Uuid> = Vec::new();
        let mut thread_ids: Vec<Uuid> = Vec::new();
        for candidate in &candidates {
            if candidate.sender_id == recipient {
                continue;
            }
            match candidate.thread_id {
                Some(thread) if !thread_ids.contains(&thread) => thread_ids.push(thread),
                Some(_) => {}
                None if !conv_ids.contains(&candidate.conversation_id) => {
                    conv_ids.push(candidate.conversation_id)
                }
                None => {}
            }
        }
        let mut conv_orgs: HashMap<Uuid, Uuid> = HashMap::new();
        if !conv_ids.is_empty() {
            for row in sqlx::query(
                "SELECT id, org_id, user_low, user_high FROM conversations WHERE id = ANY($1)",
            )
            .bind(&conv_ids)
            .fetch_all(tx.conn())
            .await?
            {
                let (low, high): (Uuid, Uuid) =
                    (row.try_get("user_low")?, row.try_get("user_high")?);
                if recipient == low || recipient == high {
                    conv_orgs.insert(row.try_get("id")?, row.try_get("org_id")?);
                }
            }
        }
        let mut thread_orgs: HashMap<Uuid, Uuid> = HashMap::new();
        if !thread_ids.is_empty() {
            for row in sqlx::query(
                "SELECT t.id, t.org_id FROM threads t \
                   JOIN thread_members tm ON tm.thread_id = t.id AND tm.user_id = $2 \
                  WHERE t.id = ANY($1)",
            )
            .bind(&thread_ids)
            .bind(recipient)
            .fetch_all(tx.conn())
            .await?
            {
                thread_orgs.insert(row.try_get("id")?, row.try_get("org_id")?);
            }
        }
        let deliverable: Vec<&Candidate> = candidates
            .iter()
            .filter(|c| c.sender_id != recipient)
            .filter(|c| match c.thread_id {
                Some(thread) => thread_orgs.get(&thread) == Some(&c.org_id),
                None => conv_orgs.get(&c.conversation_id) == Some(&c.org_id),
            })
            .collect();
        if deliverable.is_empty() {
            tx.commit().await?;
            return Ok(());
        }

        // claimDeliveryTx: only rows whose delivered_at was NULL come back.
        let ids: Vec<Uuid> = deliverable.iter().map(|c| c.message_id).collect();
        let claimed: HashSet<Uuid> = sqlx::query_scalar(
            "INSERT INTO message_delivery (message_id, recipient_id, delivered_at) \
             SELECT unnest($1::uuid[]), $2, now() \
             ON CONFLICT (message_id, recipient_id) \
             DO UPDATE SET delivered_at = COALESCE(message_delivery.delivered_at, now()) \
              WHERE message_delivery.delivered_at IS NULL \
             RETURNING message_id",
        )
        .bind(&ids)
        .bind(recipient)
        .fetch_all(tx.conn())
        .await?
        .into_iter()
        .collect();
        if claimed.is_empty() {
            tx.commit().await?;
            return Ok(());
        }

        // emitDeliveredEventsTx: one batch per conversation, in first-seen order.
        let mut order: Vec<Uuid> = Vec::new();
        let mut by_conversation: HashMap<Uuid, Vec<MessageDelivered>> = HashMap::new();
        for candidate in deliverable
            .iter()
            .filter(|c| claimed.contains(&c.message_id))
        {
            let now = now_iso();
            if !by_conversation.contains_key(&candidate.conversation_id) {
                order.push(candidate.conversation_id);
            }
            by_conversation
                .entry(candidate.conversation_id)
                .or_default()
                .push(MessageDelivered {
                    kind_type: TYPE_MESSAGE_DELIVERED.to_owned(),
                    event_id: Uuid::now_v7().to_string(),
                    org_id: candidate.org_id.to_string(),
                    occurred_at: now.clone(),
                    conversation_id: candidate.conversation_id.to_string(),
                    thread_id: candidate.thread_id.map(|t| t.to_string()),
                    message_id: candidate.message_id.to_string(),
                    sender_id: candidate.sender_id.to_string(),
                    recipient_id: recipient.to_string(),
                    delivered_at: now,
                });
        }
        for conversation in order {
            if let Some(events) = by_conversation.get(&conversation) {
                insert_outbox_batch(&mut tx, &conversation.to_string(), events).await?;
            }
        }
        tx.commit().await?;
        for candidate in deliverable
            .iter()
            .filter(|c| claimed.contains(&c.message_id))
        {
            metrics::histogram!(DELIVERY_ACK_LATENCY).record(candidate.age_seconds.max(0.0));
        }
        Ok(())
    }

    /// `HydrateMessages`: full `message.created` content for compact `{eventId, messageId}` replay references. An id
    /// that is unknown is absent from the result; a deleted-for-all message is returned with an EMPTY body.
    pub async fn hydrate_messages(
        &self,
        ids: &[Uuid],
    ) -> Result<BTreeMap<String, HydratedMessage>, StoreError> {
        if ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        retry(|| self.hydrate_once(ids)).await
    }

    async fn hydrate_once(
        &self,
        ids: &[Uuid],
    ) -> Result<BTreeMap<String, HydratedMessage>, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let created = TS_FORMAT.replace("{col}", "m.created_at");
        let sql = format!(
            "SELECT m.id, m.org_id, m.client_msg_id, m.conversation_id, m.thread_id, m.parent_message_id, \
                    m.is_thread_root, m.seq, m.sender_id, m.body, m.body_enc, {created} AS created, m.kind, \
                    m.reply_to_id, (m.deleted_for_all_at IS NOT NULL) AS deleted, m.is_forward, m.forward_platform \
               FROM messages m WHERE m.id = ANY($1)"
        );
        let rows = sqlx::query(&sql).bind(ids).fetch_all(tx.conn()).await?;
        let thread_ids: Vec<Uuid> = {
            let mut seen = Vec::new();
            for row in &rows {
                if let Some(thread) = row.try_get::<Option<Uuid>, _>("thread_id")?
                    && !seen.contains(&thread)
                {
                    seen.push(thread);
                }
            }
            seen
        };
        let mut threads: HashMap<Uuid, (String, Uuid, Uuid)> = HashMap::new();
        if !thread_ids.is_empty() {
            for row in sqlx::query(
                "SELECT id, origin, sender_id, recipient_id FROM threads WHERE id = ANY($1)",
            )
            .bind(&thread_ids)
            .fetch_all(tx.conn())
            .await?
            {
                threads.insert(
                    row.try_get("id")?,
                    (
                        row.try_get("origin")?,
                        row.try_get("sender_id")?,
                        row.try_get("recipient_id")?,
                    ),
                );
            }
        }
        let mut out = BTreeMap::new();
        for row in &rows {
            let id: Uuid = row.try_get("id")?;
            let org: Uuid = row.try_get("org_id")?;
            let sender: Uuid = row.try_get("sender_id")?;
            let thread: Option<Uuid> = row.try_get("thread_id")?;
            let deleted: bool = row.try_get("deleted")?;
            let body = if deleted {
                String::new()
            } else {
                let enc: Option<Vec<u8>> = row.try_get("body_enc")?;
                let plain: Option<String> = row.try_get("body")?;
                crypto_boundary::decrypt_column(
                    &self.cryptor,
                    &mut tx,
                    &org.to_string(),
                    enc.as_deref(),
                    plain,
                )
                .await?
            };
            // threads.recipient_id is the ROOT message's recipient: a reply from the other party goes back the other way.
            let (origin, recipient) = match thread.and_then(|t| threads.get(&t)) {
                Some((origin, root_sender, root_recipient)) => (
                    origin.clone(),
                    if sender != *root_sender {
                        *root_sender
                    } else {
                        *root_recipient
                    },
                ),
                None => (String::new(), Uuid::nil()),
            };
            let kind: String = row.try_get("kind")?;
            out.insert(
                id.to_string(),
                HydratedMessage {
                    org_id: org.to_string(),
                    client_msg_id: row.try_get::<Uuid, _>("client_msg_id")?.to_string(),
                    message_id: id.to_string(),
                    conversation_id: row.try_get::<Uuid, _>("conversation_id")?.to_string(),
                    thread_id: thread.map(|t| t.to_string()).unwrap_or_default(),
                    parent_message_id: row
                        .try_get::<Option<Uuid>, _>("parent_message_id")?
                        .map(|p| p.to_string())
                        .unwrap_or_default(),
                    is_thread_root: row.try_get("is_thread_root")?,
                    seq: row.try_get("seq")?,
                    sender_id: sender.to_string(),
                    // Go: an unknown thread leaves both ids "" (the zero hydratedThread).
                    recipient_id: if recipient.is_nil() {
                        String::new()
                    } else {
                        recipient.to_string()
                    },
                    body,
                    occurred_at: row.try_get("created")?,
                    kind: if kind == super::KIND_TEXT {
                        String::new()
                    } else {
                        kind
                    },
                    origin,
                    reply_to_id: row
                        .try_get::<Option<Uuid>, _>("reply_to_id")?
                        .map(|r| r.to_string())
                        .unwrap_or_default(),
                    is_forward: row.try_get("is_forward")?,
                    forward_platform: row
                        .try_get::<Option<String>, _>("forward_platform")?
                        .unwrap_or_default(),
                },
            );
        }
        tx.commit().await?;
        Ok(out)
    }

    /// `IsBlockedPair` / `blockedPairTx`: true when EITHER member row of the pair's conversation is blocked.
    pub async fn is_blocked_pair(&self, org: Uuid, a: Uuid, b: Uuid) -> Result<bool, StoreError> {
        let (low, high) = ordered_pair(a, b);
        let mut tx = self.begin_org(org).await?;
        let blocked: bool = sqlx::query_scalar(
            "SELECT COALESCE(bool_or(cm.blocked), false) FROM conversation_members cm \
               JOIN conversations c ON c.id = cm.conversation_id \
              WHERE c.org_id = $1 AND c.user_low = $2 AND c.user_high = $3",
        )
        .bind(org)
        .bind(low)
        .bind(high)
        .fetch_one(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(blocked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hydrated_message_json_keys_and_omissions() {
        let message = HydratedMessage {
            org_id: "o".into(),
            client_msg_id: "k".into(),
            message_id: "m".into(),
            conversation_id: "c".into(),
            thread_id: String::new(),
            parent_message_id: String::new(),
            is_thread_root: false,
            seq: 3,
            sender_id: "s".into(),
            recipient_id: "r".into(),
            body: "b".into(),
            occurred_at: "t".into(),
            kind: String::new(),
            origin: "chat".into(),
            reply_to_id: String::new(),
            is_forward: false,
            forward_platform: String::new(),
        };
        let value = serde_json::to_value(&message).unwrap();
        let keys: Vec<&String> = value.as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            [
                "orgId",
                "clientMsgId",
                "messageId",
                "conversationId",
                "isThreadRoot",
                "seq",
                "senderId",
                "recipientId",
                "body",
                "occurredAt",
                "origin"
            ]
        );
    }
}
