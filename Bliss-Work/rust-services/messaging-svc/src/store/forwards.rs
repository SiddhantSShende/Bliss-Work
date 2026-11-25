//! Forwards: ports of `store/forward_internal.go` (`ForwardMessage`, `forwardToUser`, `forwardToChannel`,
//! `recordInternalForward`, `rescopeForwardBody`), `forward_batch.go` (`ForwardMessages`, `derivedClientMsgID`),
//! `forward_link.go` (`ForwardSourceResolve[s]`, provenance, `linkPillDetail`), `forward_link_write.go`
//! (`ForwardLinkRecord`), `forward_notice.go` (`writeForwardNotices`), `forward_attachments.go`
//! (`cloneAttachmentsInto`) and `chat_envelope.go` (`mediaAttachmentIDs`, `rewriteMediaAttachmentIDs`).
//!
//! Contracts kept byte-for-byte where they are persisted or emitted:
//! * `message_forwards` rows (internal: platform `blisswork`, delivery `confirmed`, `path` = source chain + the clone;
//!   external: platform `whatsapp`, delivery `unconfirmed`, path = the source chain, name encrypted);
//! * `message.forwarded` events (Go field order, keyed by conversation/channel id);
//! * deterministic ids: UUIDv5 over the two Go namespaces (batch client ids, lock-channel notice ids);
//! * the attachment re-scoping rewrite (Go `json.Marshal` of a `map[string]any`: keys sorted, HTML escaped).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use bliss_db::Tx;
use serde_json::{Map, Value};
use sha1::{Digest, Sha1};
use sqlx::Row;
use uuid::Uuid;

use super::attachments::{SCOPE_CHANNEL, SCOPE_CONVERSATION, require_scope_member};
use super::channels::{self, require_channel_member};
use super::dm::{self, AppendOpts as DmAppendOpts};
use super::{
    ENVELOPE_SENTINEL, KIND_CHANNEL_FORWARD_NOTICE, KIND_FORWARD_EXTERNAL, PLATFORM_WHATSAPP,
    Store, ordered_pair, retry, truncate_preview, user_display_name,
};
use crate::apierror::StoreError;
use crate::crypto_boundary;
use crate::events::{MessageForwarded, TYPE_MESSAGE_FORWARDED};
use crate::gojson;
use crate::outbox::{insert_outbox, now_iso};

/// `maxForwardDepth`: a chain deeper than this is refused (`ErrForbidden`).
pub const MAX_FORWARD_DEPTH: i32 = 20;
/// `maxForwardAttachments`: attachments cloned per forwarded body (files first, then thumbnails).
pub const MAX_FORWARD_ATTACHMENTS: usize = 24;

/// `forwardBatchNamespace`.
const FORWARD_BATCH_NAMESPACE: Uuid = Uuid::from_u128(0x3538bc31_9b88_4d71_9b50_e93ed4a1d4f7);
/// `forwardNoticeNamespace`.
const FORWARD_NOTICE_NAMESPACE: Uuid = Uuid::from_u128(0xc0a5a8d4_6a37_4a0e_9d4e_5b7d6a3f2e91);

/// `uuid.NewSHA1(namespace, name)` (RFC 4122 version 5).
pub fn uuid_v5(namespace: &Uuid, name: &[u8]) -> Uuid {
    let mut hasher = Sha1::new();
    hasher.update(namespace.as_bytes());
    hasher.update(name);
    let digest = hasher.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

/// `derivedClientMsgID`: one stable client id per (batch, destination, source message), so a retried batch
/// finds the rows the first attempt wrote. The inputs are the caller's own strings (not re-formatted UUIDs).
pub fn derived_client_msg_id(
    client_batch_id: &str,
    target_kind: &str,
    target_id: &str,
    source_message_id: &str,
) -> Uuid {
    uuid_v5(
        &FORWARD_BATCH_NAMESPACE,
        format!("{client_batch_id}|{target_kind}|{target_id}|{source_message_id}").as_bytes(),
    )
}

/// `derivedForwardNoticeID`.
pub fn derived_forward_notice_id(request_key: &str, channel_id: &Uuid) -> Uuid {
    uuid_v5(
        &FORWARD_NOTICE_NAMESPACE,
        format!("{request_key}|{channel_id}").as_bytes(),
    )
}

// ───────────────────────────── envelope re-scoping (chat_envelope.go) ─────────────────────────────

struct MediaEnvelope {
    raw: Map<String, Value>,
    items: Vec<Map<String, Value>>,
}

/// `decodeMediaEnvelope`: `Some` only for a `kind: "media"` envelope with at least one object item. Anything that
/// does not parse (locations, plain text, garbage) is `None` and is forwarded verbatim.
fn decode_media_envelope(body: &str) -> Option<(String, MediaEnvelope)> {
    let index = body.find(ENVELOPE_SENTINEL)?;
    let prefix = body[..index].to_owned();
    let raw: Map<String, Value> =
        match serde_json::from_str::<Value>(&body[index + ENVELOPE_SENTINEL.len_utf8()..]) {
            Ok(Value::Object(map)) => map,
            _ => return None,
        };
    if raw.get("kind").and_then(Value::as_str) != Some("media") {
        return None;
    }
    let items: Vec<Map<String, Value>> = match raw.get("items") {
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(|entry| match entry {
                Value::Object(item) => Some(item.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    if items.is_empty() {
        return None;
    }
    Some((prefix, MediaEnvelope { raw, items }))
}

/// `mediaAttachmentIDs`: the attachment ids a media body references, files first then thumbnails.
pub fn media_attachment_ids(body: &str) -> Vec<String> {
    let Some((_, envelope)) = decode_media_envelope(body) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    let mut thumbs = Vec::new();
    for item in &envelope.items {
        if let Some(id) = item
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        {
            files.push(id.to_owned());
        }
        if let Some(id) = item
            .get("thumbId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
        {
            thumbs.push(id.to_owned());
        }
    }
    files.extend(thumbs);
    files
}

/// Go marshals a `map[string]any` with its keys sorted; the workspace's `serde_json` keeps insertion order
/// (`preserve_order`), so the map is rebuilt in sorted order before it is written.
fn sorted_like_go(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map
                .into_iter()
                .map(|(key, inner)| (key, sorted_like_go(inner)))
                .collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(entries.into_iter().collect())
        }
        Value::Array(list) => Value::Array(list.into_iter().map(sorted_like_go).collect()),
        other => other,
    }
}

/// `rewriteMediaAttachmentIDs`: every attachment id replaced by its clone; an item with no clone is dropped, a
/// thumbnail with no clone loses only its `thumbId`; nothing surviving forwards the readable prefix alone.
/// `None` means "not a media envelope: forward unchanged".
pub fn rewrite_media_attachment_ids(body: &str, remap: &HashMap<String, String>) -> Option<String> {
    let (prefix, mut envelope) = decode_media_envelope(body)?;
    let mut kept: Vec<Value> = Vec::with_capacity(envelope.items.len());
    for mut item in std::mem::take(&mut envelope.items) {
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let Some(clone) = remap.get(&id) else {
            continue;
        };
        item.insert("id".to_owned(), Value::String(clone.clone()));
        if let Some(thumb) = item
            .get("thumbId")
            .and_then(Value::as_str)
            .map(str::to_owned)
        {
            match remap.get(&thumb) {
                Some(clone_thumb) => {
                    item.insert("thumbId".to_owned(), Value::String(clone_thumb.clone()));
                }
                None => {
                    item.remove("thumbId");
                }
            }
        }
        kept.push(Value::Object(item));
    }
    if kept.is_empty() {
        return Some(prefix);
    }
    envelope.raw.insert("items".to_owned(), Value::Array(kept));
    let payload = gojson::marshal(&sorted_like_go(Value::Object(envelope.raw)));
    let payload = String::from_utf8(payload).unwrap_or_default();
    Some(format!("{prefix}{ENVELOPE_SENTINEL}{payload}"))
}

// ───────────────────────────── types ─────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForwardKind {
    User,
    Channel,
}

impl ForwardKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ForwardKind::User => "user",
            ForwardKind::Channel => "channel",
        }
    }
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "user" => Some(ForwardKind::User),
            "channel" => Some(ForwardKind::Channel),
            _ => None,
        }
    }
}

/// `ForwardTarget`. `raw_id` keeps the caller's own spelling: Go derives ids from, de-duplicates on and echoes the
/// string it was sent.
#[derive(Debug, Clone)]
pub struct ForwardTarget {
    pub kind: ForwardKind,
    pub raw_id: String,
    pub id: Uuid,
}

impl ForwardTarget {
    pub fn new(kind: ForwardKind, raw_id: &str) -> Option<Self> {
        Uuid::parse_str(raw_id).ok().map(|id| Self {
            kind,
            raw_id: raw_id.to_owned(),
            id,
        })
    }
    fn channel_id(&self) -> Option<Uuid> {
        (self.kind == ForwardKind::Channel).then_some(self.id)
    }
}

/// `ForwardResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwardResult {
    pub message_id: String,
    pub conversation_id: String,
    pub channel_id: String,
}

/// `ForwardDestinationResult`.
#[derive(Debug)]
pub struct ForwardDestinationResult {
    pub target: ForwardTarget,
    pub conversation_id: String,
    pub channel_id: String,
    pub message_ids: Vec<String>,
    pub error: Option<StoreError>,
}

/// `LinkForwardResult`.
#[derive(Debug, Clone)]
pub struct LinkForwardResult {
    pub system_message_id: String,
    pub target_phone: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForwardScope {
    Dm,
    Channel,
}

/// `ForwardSourceCtx`: where a source message lives and its provenance chain.
#[derive(Debug, Clone)]
pub struct ForwardSourceCtx {
    pub scope: ForwardScope,
    pub body: String,
    pub source_id: Uuid,
    /// The caller's spelling of the id (used only to derive batch client ids).
    pub source_raw: String,
    pub seq: i64,
    pub conversation_id: Option<Uuid>,
    pub other_user_id: Option<Uuid>,
    pub thread_id: Option<Uuid>,
    pub channel_id: Option<Uuid>,
    pub root_message_id: Uuid,
    pub root_author_id: Uuid,
    pub depth: i32,
    pub path: Vec<Uuid>,
    pub notice_channel_id: Option<Uuid>,
}

fn text(id: Option<Uuid>) -> String {
    id.map(|id| id.to_string()).unwrap_or_default()
}

fn parse_id(raw: &str) -> Result<Uuid, StoreError> {
    Uuid::parse_str(raw).map_err(|_| StoreError::Forbidden)
}

/// `linkPillDetail`.
pub fn link_pill_detail(scope: ForwardScope, name: &str, phone: &str) -> String {
    if !name.is_empty() {
        if scope == ForwardScope::Dm && !phone.is_empty() {
            return format!("to {name} (+{phone})");
        }
        return format!("to {name}");
    }
    if scope == ForwardScope::Dm && !phone.is_empty() {
        return format!("to +{phone}");
    }
    String::new()
}

fn dedupe_strings(input: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    input
        .iter()
        .filter(|value| seen.insert((*value).clone()))
        .cloned()
        .collect()
}

fn dedupe_targets(input: Vec<ForwardTarget>) -> Vec<ForwardTarget> {
    let mut seen = HashSet::new();
    input
        .into_iter()
        .filter(|target| seen.insert(format!("{}|{}", target.kind.as_str(), target.raw_id)))
        .collect()
}

/// A source row's decoded columns, before provenance.
struct SourceRow {
    sender: Uuid,
}

// ───────────────────────────── source resolution ─────────────────────────────

impl Store {
    /// `resolveForwardSource`: the caller must be a participant (DM) or member (channel) and the message must not be
    /// deleted for everyone. Fills `out` and returns the source's sender.
    async fn resolve_forward_source(
        &self,
        tx: &mut Tx,
        org: Uuid,
        forwarder: Uuid,
        source_raw: &str,
    ) -> Result<(ForwardSourceCtx, SourceRow), StoreError> {
        let source = parse_id(source_raw)?;
        let mut out = ForwardSourceCtx {
            scope: ForwardScope::Dm,
            body: String::new(),
            source_id: source,
            source_raw: source_raw.to_owned(),
            seq: 0,
            conversation_id: None,
            other_user_id: None,
            thread_id: None,
            channel_id: None,
            root_message_id: source,
            root_author_id: Uuid::nil(),
            depth: 0,
            path: Vec::new(),
            notice_channel_id: None,
        };
        let dm_row = sqlx::query(
            "SELECT m.sender_id, m.body, m.body_enc, m.conversation_id, m.thread_id, c.user_low, c.user_high, m.seq \
               FROM messages m JOIN conversations c ON c.id = m.conversation_id \
              WHERE m.id = $1 AND m.deleted_for_all_at IS NULL",
        )
        .bind(source)
        .fetch_optional(tx.conn())
        .await?;
        let (sender, body_plain, body_enc): (Uuid, Option<String>, Option<Vec<u8>>);
        if let Some(row) = dm_row {
            let (low, high): (Uuid, Uuid) = (row.try_get("user_low")?, row.try_get("user_high")?);
            if forwarder != low && forwarder != high {
                return Err(StoreError::Forbidden);
            }
            out.scope = ForwardScope::Dm;
            out.conversation_id = Some(row.try_get("conversation_id")?);
            out.thread_id = row.try_get("thread_id")?;
            out.other_user_id = Some(if forwarder == low { high } else { low });
            out.seq = row.try_get("seq")?;
            sender = row.try_get("sender_id")?;
            body_plain = row.try_get("body")?;
            body_enc = row.try_get("body_enc")?;
        } else {
            let row = sqlx::query(
                "SELECT sender_id, body, body_enc, channel_id, seq FROM channel_messages \
                  WHERE id = $1 AND deleted_for_all_at IS NULL",
            )
            .bind(source)
            .fetch_optional(tx.conn())
            .await?;
            let Some(row) = row else {
                return Err(StoreError::Forbidden);
            };
            let channel: Uuid = row.try_get("channel_id")?;
            require_channel_member(tx, org, channel, forwarder).await?;
            out.scope = ForwardScope::Channel;
            out.channel_id = Some(channel);
            out.seq = row.try_get("seq")?;
            sender = row.try_get("sender_id")?;
            body_plain = row.try_get("body")?;
            body_enc = row.try_get("body_enc")?;
        }
        if let Some(blob) = body_enc {
            out.body = crypto_boundary::decrypt_column(
                &self.cryptor,
                tx,
                &org.to_string(),
                Some(blob.as_slice()),
                None,
            )
            .await?;
        } else if let Some(plain) = body_plain {
            out.body = plain;
        }
        Ok((out, SourceRow { sender }))
    }

    /// `resolveForwardProvenance`: the chain this message already sits in (or itself, as a root).
    async fn resolve_forward_provenance(
        &self,
        tx: &mut Tx,
        out: &mut ForwardSourceCtx,
        source_sender: Uuid,
    ) -> Result<(), StoreError> {
        let row = sqlx::query(
            "SELECT root_message_id, root_author_id, depth, path FROM message_forwards WHERE forwarded_message_id = $1",
        )
        .bind(out.source_id)
        .fetch_optional(tx.conn())
        .await?;
        let source_depth: i32;
        if let Some(row) = row {
            out.root_message_id = row.try_get("root_message_id")?;
            out.root_author_id = row.try_get("root_author_id")?;
            source_depth = row.try_get("depth")?;
            out.path = row.try_get("path")?;
        } else {
            out.root_message_id = out.source_id;
            out.root_author_id = source_sender;
            source_depth = 0;
            out.path = vec![out.source_id];
        }
        out.depth = source_depth + 1;
        // `resolveForwardNoticeChannel`: only a LOCKED root channel is told about onward forwards.
        out.notice_channel_id = sqlx::query_scalar(
            "SELECT m.channel_id FROM channel_messages m JOIN channels c ON c.id = m.channel_id \
              WHERE m.id = $1 AND c.is_locked",
        )
        .bind(out.root_message_id)
        .fetch_optional(tx.conn())
        .await?;
        Ok(())
    }

    /// `ForwardSourceResolve`.
    pub async fn forward_source_resolve(
        &self,
        org: Uuid,
        forwarder: Uuid,
        source_raw: &str,
    ) -> Result<ForwardSourceCtx, StoreError> {
        let mut tx = self.begin_org(org).await?;
        let (mut fc, source) = self
            .resolve_forward_source(&mut tx, org, forwarder, source_raw)
            .await?;
        self.resolve_forward_provenance(&mut tx, &mut fc, source.sender)
            .await?;
        tx.commit().await?;
        if fc.depth > MAX_FORWARD_DEPTH {
            return Err(StoreError::Forbidden);
        }
        Ok(fc)
    }

    /// `ForwardSourcesResolve`: every source in ONE transaction; all must share a scope (one DM or one channel);
    /// the result is ordered by `seq`.
    pub async fn forward_sources_resolve(
        &self,
        org: Uuid,
        forwarder: Uuid,
        source_raws: &[String],
    ) -> Result<Vec<ForwardSourceCtx>, StoreError> {
        if source_raws.is_empty() {
            return Err(StoreError::Forbidden);
        }
        let mut tx = self.begin_org(org).await?;
        let mut out: Vec<ForwardSourceCtx> = Vec::with_capacity(source_raws.len());
        for raw in source_raws {
            let (mut fc, source) = self
                .resolve_forward_source(&mut tx, org, forwarder, raw)
                .await?;
            self.resolve_forward_provenance(&mut tx, &mut fc, source.sender)
                .await?;
            if fc.depth > MAX_FORWARD_DEPTH {
                return Err(StoreError::Forbidden);
            }
            out.push(fc);
        }
        tx.commit().await?;
        let first = out[0].clone();
        for fc in &out[1..] {
            if fc.scope != first.scope
                || (fc.scope == ForwardScope::Dm && fc.conversation_id != first.conversation_id)
                || (fc.scope == ForwardScope::Channel && fc.channel_id != first.channel_id)
            {
                return Err(StoreError::Validation(
                    "all forwarded messages must come from the same chat or channel".to_owned(),
                ));
            }
        }
        out.sort_by_key(|fc| fc.seq); // stable, like sort.SliceStable
        Ok(out)
    }

    // ───────────────────────────── single forward ─────────────────────────────

    /// `ForwardMessage`.
    pub async fn forward_message(
        &self,
        org: Uuid,
        forwarder: Uuid,
        source_raw: &str,
        target: &ForwardTarget,
        client_msg_raw: &str,
    ) -> Result<ForwardResult, StoreError> {
        let fc = self
            .forward_source_resolve(org, forwarder, source_raw)
            .await?;
        retry(|| self.forward_message_once(org, forwarder, target, client_msg_raw, &fc)).await
    }

    async fn forward_message_once(
        &self,
        org: Uuid,
        forwarder: Uuid,
        target: &ForwardTarget,
        client_msg_raw: &str,
        fc: &ForwardSourceCtx,
    ) -> Result<ForwardResult, StoreError> {
        let client_msg_id = parse_id(client_msg_raw)?;
        let mut tx = self.begin_org(org).await?;
        let result = match target.kind {
            ForwardKind::Channel => {
                self.resolve_forward_dest_channel(&mut tx, org, forwarder, target.id)
                    .await?;
                let message_id = self
                    .forward_one_to_channel(&mut tx, org, forwarder, target.id, client_msg_id, fc)
                    .await?;
                ForwardResult {
                    message_id,
                    conversation_id: String::new(),
                    channel_id: target.raw_id.clone(),
                }
            }
            ForwardKind::User => {
                let conversation = self
                    .resolve_forward_dest_user(&mut tx, org, forwarder, target.id)
                    .await?;
                let message_id = self
                    .forward_one_to_conversation(
                        &mut tx,
                        org,
                        forwarder,
                        conversation,
                        target.id,
                        client_msg_id,
                        fc,
                    )
                    .await?;
                ForwardResult {
                    message_id,
                    conversation_id: conversation.to_string(),
                    channel_id: String::new(),
                }
            }
        };
        self.write_forward_notices(
            &mut tx,
            org,
            forwarder,
            target.channel_id(),
            &format!("forward:{client_msg_raw}"),
            &[fc],
        )
        .await?;
        tx.commit().await?;
        Ok(result)
    }

    /// `resolveForwardDestUser`: never yourself, never another org, find-or-create the pair's conversation, refuse a
    /// blocked pair.
    async fn resolve_forward_dest_user(
        &self,
        tx: &mut Tx,
        org: Uuid,
        forwarder: Uuid,
        target_user: Uuid,
    ) -> Result<Uuid, StoreError> {
        if target_user == forwarder {
            return Err(StoreError::Forbidden);
        }
        let target_org: Option<Uuid> =
            sqlx::query_scalar("SELECT org_id FROM user_projection WHERE user_id = $1")
                .bind(target_user)
                .fetch_optional(tx.conn())
                .await?;
        match target_org {
            Some(found) if found == org => {}
            _ => return Err(StoreError::Forbidden),
        }
        let (low, high) = ordered_pair(forwarder, target_user);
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
        if dm::conversation_blocked(tx, conversation).await? {
            return Err(StoreError::Forbidden);
        }
        Ok(conversation)
    }

    /// `forwardOneToConversation`: idempotent on `(conversation, forwarder, client_msg_id)`.
    #[allow(clippy::too_many_arguments)]
    async fn forward_one_to_conversation(
        &self,
        tx: &mut Tx,
        org: Uuid,
        forwarder: Uuid,
        conversation: Uuid,
        target_user: Uuid,
        client_msg_id: Uuid,
        fc: &ForwardSourceCtx,
    ) -> Result<String, StoreError> {
        let existing: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM messages WHERE conversation_id = $1 AND sender_id = $2 AND client_msg_id = $3")
                .bind(conversation)
                .bind(forwarder)
                .bind(client_msg_id)
                .fetch_optional(tx.conn())
                .await?;
        if let Some(id) = existing {
            return Ok(id.to_string());
        }
        dm::upsert_member(tx, conversation, org, forwarder).await?;
        dm::upsert_member(tx, conversation, org, target_user).await?;
        let body = self
            .rescope_forward_body(
                tx,
                org,
                forwarder,
                SCOPE_CONVERSATION,
                conversation,
                &fc.body,
            )
            .await?;
        let clone_id = Uuid::now_v7();
        self.record_internal_forward(
            tx,
            org,
            forwarder,
            clone_id,
            Some(target_user),
            None,
            Some(conversation),
            &body,
            fc,
        )
        .await?;
        let opts = DmAppendOpts {
            message_id: Some(clone_id),
            is_forward: true,
            forwarded_from: Some(fc.source_id),
            ..DmAppendOpts::default()
        };
        let sent = self
            .append_message_tx(
                tx,
                org,
                conversation,
                forwarder,
                target_user,
                &body,
                client_msg_id,
                None,
                None,
                &opts,
            )
            .await?;
        Ok(sent.message_id)
    }

    /// `resolveForwardDestChannel`: a member, and not blocked.
    async fn resolve_forward_dest_channel(
        &self,
        tx: &mut Tx,
        org: Uuid,
        forwarder: Uuid,
        channel: Uuid,
    ) -> Result<(), StoreError> {
        require_channel_member(tx, org, channel, forwarder).await?;
        if channels::is_blocked(tx, channel, forwarder).await? {
            return Err(StoreError::Forbidden);
        }
        Ok(())
    }

    /// `forwardOneToChannel`: idempotent on `(channel, forwarder, client_msg_id)`.
    async fn forward_one_to_channel(
        &self,
        tx: &mut Tx,
        org: Uuid,
        forwarder: Uuid,
        channel: Uuid,
        client_msg_id: Uuid,
        fc: &ForwardSourceCtx,
    ) -> Result<String, StoreError> {
        let existing: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM channel_messages WHERE channel_id = $1 AND sender_id = $2 AND client_msg_id = $3")
                .bind(channel)
                .bind(forwarder)
                .bind(client_msg_id)
                .fetch_optional(tx.conn())
                .await?;
        if let Some(id) = existing {
            return Ok(id.to_string());
        }
        let body = self
            .rescope_forward_body(tx, org, forwarder, SCOPE_CHANNEL, channel, &fc.body)
            .await?;
        let clone_id = Uuid::now_v7();
        self.record_internal_forward(
            tx,
            org,
            forwarder,
            clone_id,
            None,
            Some(channel),
            None,
            &body,
            fc,
        )
        .await?;
        let opts = channels::AppendOpts {
            message_id: Some(clone_id),
            is_forward: true,
            forwarded_from: Some(fc.source_id),
            ..channels::AppendOpts::default()
        };
        self.append_channel_message_tx(tx, org, channel, forwarder, &body, client_msg_id, &opts)
            .await?;
        Ok(clone_id.to_string())
    }

    /// `rescopeForwardBody`: attachments are authorised by their (scope, scope_id), so a media body is re-pointed at
    /// clones in the DESTINATION scope. Non-media bodies pass through untouched.
    async fn rescope_forward_body(
        &self,
        tx: &mut Tx,
        org: Uuid,
        forwarder: Uuid,
        scope: &str,
        scope_id: Uuid,
        body: &str,
    ) -> Result<String, StoreError> {
        let ids = media_attachment_ids(body);
        if ids.is_empty() {
            return Ok(body.to_owned());
        }
        let remap = self
            .clone_attachments_into(tx, org, forwarder, scope, scope_id, ids)
            .await?;
        Ok(rewrite_media_attachment_ids(body, &remap).unwrap_or_else(|| body.to_owned()))
    }

    /// `cloneAttachmentsInto`: copies the readable source attachments into `(scope, scope_id)`, thumbnails after
    /// their parent, returning old id -> clone id. A source the forwarder cannot read is skipped, not an error.
    async fn clone_attachments_into(
        &self,
        tx: &mut Tx,
        org: Uuid,
        forwarder: Uuid,
        scope: &str,
        scope_id: Uuid,
        mut ids: Vec<String>,
    ) -> Result<HashMap<String, String>, StoreError> {
        let mut remap: HashMap<String, String> = HashMap::new();
        if ids.is_empty() {
            return Ok(remap);
        }
        ids.truncate(MAX_FORWARD_ATTACHMENTS);
        // `id = ANY($2::uuid[])`: an id that is not a UUID could never match a row (Postgres would raise 22P02 in Go).
        let mut parsed = Vec::with_capacity(ids.len());
        for raw in &ids {
            parsed.push(Uuid::parse_str(raw).map_err(|_| {
                StoreError::Internal(format!("invalid attachment id in envelope: {raw}"))
            })?);
        }
        let rows = sqlx::query(
            "SELECT id, scope, scope_id, role, parent_attachment_id, sha256, mime, size_bytes, filename, filename_enc, \
                    width, height, duration_ms, storage_path \
               FROM attachments WHERE org_id = $1 AND id = ANY($2::uuid[]) ORDER BY (role = 'thumb'), id",
        )
        .bind(org)
        .bind(&parsed)
        .fetch_all(tx.conn())
        .await?;
        let mut readable: HashMap<(String, Uuid), bool> = HashMap::new();
        for row in rows {
            let source_id: Uuid = row.try_get("id")?;
            let source_scope: String = row.try_get("scope")?;
            let source_scope_id: Uuid = row.try_get("scope_id")?;
            let key = (source_scope.clone(), source_scope_id);
            let allowed = match readable.get(&key) {
                Some(allowed) => *allowed,
                None => {
                    let allowed = match require_scope_member(
                        tx,
                        org,
                        &source_scope,
                        source_scope_id,
                        forwarder,
                    )
                    .await
                    {
                        Ok(()) => true,
                        Err(StoreError::Forbidden) => false,
                        Err(other) => return Err(other),
                    };
                    readable.insert(key, allowed);
                    allowed
                }
            };
            if !allowed {
                continue;
            }
            let parent: Option<Uuid> = row.try_get("parent_attachment_id")?;
            let parent_arg = match parent {
                Some(parent) => match remap.get(&parent.to_string()) {
                    Some(clone_parent) => Some(parse_id(clone_parent)?),
                    None => continue,
                },
                None => None,
            };
            let clone_id = Uuid::now_v7();
            sqlx::query(
                "INSERT INTO attachments (id, org_id, uploader_id, scope, scope_id, role, parent_attachment_id, sha256, mime, \
                    size_bytes, filename, filename_enc, width, height, duration_ms, storage_path, expires_at) \
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16, NULL)",
            )
            .bind(clone_id)
            .bind(org)
            .bind(forwarder)
            .bind(scope)
            .bind(scope_id)
            .bind(row.try_get::<String, _>("role")?)
            .bind(parent_arg)
            .bind(row.try_get::<String, _>("sha256")?)
            .bind(row.try_get::<String, _>("mime")?)
            .bind(row.try_get::<i64, _>("size_bytes")?)
            .bind(row.try_get::<Option<String>, _>("filename")?)
            .bind(row.try_get::<Option<Vec<u8>>, _>("filename_enc")?)
            .bind(row.try_get::<Option<i32>, _>("width")?)
            .bind(row.try_get::<Option<i32>, _>("height")?)
            .bind(row.try_get::<Option<i32>, _>("duration_ms")?)
            .bind(row.try_get::<String, _>("storage_path")?)
            .execute(tx.conn())
            .await?;
            remap.insert(source_id.to_string(), clone_id.to_string());
        }
        Ok(remap)
    }

    /// `recordInternalForward`: the provenance edge plus its `message.forwarded` event, in the forward's transaction.
    #[allow(clippy::too_many_arguments)]
    async fn record_internal_forward(
        &self,
        tx: &mut Tx,
        org: Uuid,
        forwarder: Uuid,
        clone_id: Uuid,
        target_user: Option<Uuid>,
        target_channel: Option<Uuid>,
        target_conversation: Option<Uuid>,
        body: &str,
        fc: &ForwardSourceCtx,
    ) -> Result<(), StoreError> {
        let source_channel = (fc.scope == ForwardScope::Channel)
            .then_some(fc.channel_id)
            .flatten();
        let mut path = fc.path.clone();
        path.push(clone_id);
        sqlx::query(
            "INSERT INTO message_forwards \
               (id, org_id, root_message_id, root_author_id, parent_message_id, forwarded_message_id, forwarded_by, \
                forwarded_to, forwarded_to_channel_id, forwarded_to_external, platform, delivery, channel_id, depth, path) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, NULL, 'blisswork', 'confirmed', $10, $11, $12::uuid[])",
        )
        .bind(Uuid::now_v7())
        .bind(org)
        .bind(fc.root_message_id)
        .bind(fc.root_author_id)
        .bind(fc.source_id)
        .bind(clone_id)
        .bind(forwarder)
        .bind(target_user)
        .bind(target_channel)
        .bind(source_channel)
        .bind(fc.depth)
        .bind(&path)
        .execute(tx.conn())
        .await?;

        let event = MessageForwarded {
            kind_type: TYPE_MESSAGE_FORWARDED.to_owned(),
            event_id: Uuid::now_v7().to_string(),
            org_id: org.to_string(),
            occurred_at: now_iso(),
            conversation_id: text(fc.conversation_id),
            root_message_id: fc.root_message_id.to_string(),
            root_author_id: fc.root_author_id.to_string(),
            parent_message_id: fc.source_id.to_string(),
            forwarded_by: forwarder.to_string(),
            forwarded_to_external: String::new(),
            forwarded_to: text(target_user),
            forwarded_to_channel_id: text(target_channel),
            forwarded_message_id: clone_id.to_string(),
            platform: "blisswork".to_owned(),
            depth: i64::from(fc.depth),
            body_preview: truncate_preview(body),
            delivery: "confirmed".to_owned(),
            forwarded_to_name: String::new(),
            channel_id: text(fc.channel_id),
        };
        let key = match fc.scope {
            ForwardScope::Channel => text(fc.channel_id),
            ForwardScope::Dm => text(fc.conversation_id),
        };
        let key = if key.is_empty() {
            text(target_conversation)
        } else {
            key
        };
        insert_outbox(tx, &key, &event)
            .await
            .map_err(|error| StoreError::Internal(format!("forward outbox: {error}")))?;
        Ok(())
    }

    /// `writeForwardNotices`: a one-line notice in each LOCKED root channel (never the destination itself), one per
    /// channel, ids derived from `request_key` so a replay writes nothing new.
    async fn write_forward_notices(
        &self,
        tx: &mut Tx,
        org: Uuid,
        forwarder: Uuid,
        destination_channel: Option<Uuid>,
        request_key: &str,
        fcs: &[&ForwardSourceCtx],
    ) -> Result<(), StoreError> {
        let mut seen = HashSet::new();
        let mut notice_channels: Vec<Uuid> = Vec::new();
        for fc in fcs {
            let Some(channel) = fc.notice_channel_id else {
                continue;
            };
            if Some(channel) == destination_channel || !seen.insert(channel) {
                continue;
            }
            notice_channels.push(channel);
        }
        if notice_channels.is_empty() {
            return Ok(());
        }
        notice_channels.sort(); // canonical lowercase text order == byte order
        let names = self.cached_user_names(tx, org, forwarder).await?;
        let body = format!(
            "{} forwarded a message from this channel",
            user_display_name(&names.display_name, &names.username)
        );
        for channel in notice_channels {
            let opts = channels::AppendOpts {
                kind: KIND_CHANNEL_FORWARD_NOTICE.to_owned(),
                ..channels::AppendOpts::default()
            };
            self.append_channel_message_tx(
                tx,
                org,
                channel,
                forwarder,
                &body,
                derived_forward_notice_id(request_key, &channel),
                &opts,
            )
            .await?;
        }
        Ok(())
    }

    // ───────────────────────────── batch forward ─────────────────────────────

    /// `ForwardMessages`: sources (de-duplicated, resolved once, in `seq` order) x destinations (de-duplicated), each
    /// destination in its OWN transaction so one failure does not take the others down.
    pub async fn forward_messages(
        &self,
        org: Uuid,
        forwarder: Uuid,
        source_raws: &[String],
        targets: Vec<ForwardTarget>,
        client_batch_id: &str,
    ) -> Result<Vec<ForwardDestinationResult>, StoreError> {
        let sources = dedupe_strings(source_raws);
        let targets = dedupe_targets(targets);
        let fcs = self
            .forward_sources_resolve(org, forwarder, &sources)
            .await?;

        let mut results = Vec::with_capacity(targets.len());
        for target in targets {
            let partial = Mutex::new(Partial::default());
            let outcome = retry(|| {
                self.forward_batch_target_once(
                    org,
                    forwarder,
                    &target,
                    client_batch_id,
                    &fcs,
                    &partial,
                )
            })
            .await;
            let seen = partial.into_inner().unwrap_or_default();
            results.push(ForwardDestinationResult {
                target,
                conversation_id: seen.conversation_id,
                channel_id: seen.channel_id,
                message_ids: seen.message_ids,
                error: outcome.err(),
            });
        }
        Ok(results)
    }

    async fn forward_batch_target_once(
        &self,
        org: Uuid,
        forwarder: Uuid,
        target: &ForwardTarget,
        client_batch_id: &str,
        fcs: &[ForwardSourceCtx],
        partial: &Mutex<Partial>,
    ) -> Result<(), StoreError> {
        // `res.MessageIDs = res.MessageIDs[:0]`: every attempt starts the id list again.
        if let Ok(mut guard) = partial.lock() {
            guard.message_ids.clear();
        }
        let mut tx = self.begin_org(org).await?;
        match target.kind {
            ForwardKind::Channel => {
                self.resolve_forward_dest_channel(&mut tx, org, forwarder, target.id)
                    .await?;
                if let Ok(mut guard) = partial.lock() {
                    guard.channel_id = target.raw_id.clone();
                }
                for fc in fcs {
                    let client_msg_id = derived_client_msg_id(
                        client_batch_id,
                        target.kind.as_str(),
                        &target.raw_id,
                        &fc.source_raw,
                    );
                    let id = self
                        .forward_one_to_channel(
                            &mut tx,
                            org,
                            forwarder,
                            target.id,
                            client_msg_id,
                            fc,
                        )
                        .await?;
                    if let Ok(mut guard) = partial.lock() {
                        guard.message_ids.push(id);
                    }
                }
            }
            ForwardKind::User => {
                let conversation = self
                    .resolve_forward_dest_user(&mut tx, org, forwarder, target.id)
                    .await?;
                if let Ok(mut guard) = partial.lock() {
                    guard.conversation_id = conversation.to_string();
                }
                for fc in fcs {
                    let client_msg_id = derived_client_msg_id(
                        client_batch_id,
                        target.kind.as_str(),
                        &target.raw_id,
                        &fc.source_raw,
                    );
                    let id = self
                        .forward_one_to_conversation(
                            &mut tx,
                            org,
                            forwarder,
                            conversation,
                            target.id,
                            client_msg_id,
                            fc,
                        )
                        .await?;
                    if let Ok(mut guard) = partial.lock() {
                        guard.message_ids.push(id);
                    }
                }
            }
        }
        let refs: Vec<&ForwardSourceCtx> = fcs.iter().collect();
        self.write_forward_notices(
            &mut tx,
            org,
            forwarder,
            target.channel_id(),
            &format!("batch:{client_batch_id}"),
            &refs,
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }

    // ───────────────────────────── WhatsApp deep-link record ─────────────────────────────

    /// `ForwardLinkRecord`: records the external hand-off (nothing is sent) and writes the `forward_external` pill
    /// into the source chat. Idempotent on `client_msg_id`.
    #[allow(clippy::too_many_arguments)]
    pub async fn forward_link_record(
        &self,
        org: Uuid,
        forwarder: Uuid,
        phone: &str,
        name: &str,
        client_msg_id: Uuid,
        fc: &ForwardSourceCtx,
    ) -> Result<LinkForwardResult, StoreError> {
        retry(|| self.forward_link_record_once(org, forwarder, phone, name, client_msg_id, fc))
            .await
    }

    async fn forward_link_record_once(
        &self,
        org: Uuid,
        forwarder: Uuid,
        phone: &str,
        name: &str,
        client_msg_id: Uuid,
        fc: &ForwardSourceCtx,
    ) -> Result<LinkForwardResult, StoreError> {
        let mut tx = self.begin_org(org).await?;

        // `existingLinkPill`
        let existing: Option<Uuid> = match fc.scope {
            ForwardScope::Channel => {
                sqlx::query_scalar("SELECT id FROM channel_messages WHERE channel_id = $1 AND sender_id = $2 AND client_msg_id = $3")
                    .bind(fc.channel_id)
                    .bind(forwarder)
                    .bind(client_msg_id)
                    .fetch_optional(tx.conn())
                    .await?
            }
            ForwardScope::Dm => {
                sqlx::query_scalar("SELECT id FROM messages WHERE conversation_id = $1 AND sender_id = $2 AND client_msg_id = $3")
                    .bind(fc.conversation_id)
                    .bind(forwarder)
                    .bind(client_msg_id)
                    .fetch_optional(tx.conn())
                    .await?
            }
        };
        if let Some(id) = existing {
            tx.commit().await?;
            return Ok(LinkForwardResult {
                system_message_id: id.to_string(),
                target_phone: phone.to_owned(),
            });
        }

        let name_enc: Option<Vec<u8>> = if name.is_empty() {
            None
        } else {
            Some(crypto_boundary::encrypt(&self.cryptor, &mut tx, &org.to_string(), name).await?)
        };
        let channel_arg = (fc.scope == ForwardScope::Channel)
            .then_some(fc.channel_id)
            .flatten();
        let phone_arg = if phone.is_empty() { None } else { Some(phone) };
        sqlx::query(
            "INSERT INTO message_forwards \
               (id, org_id, root_message_id, root_author_id, parent_message_id, forwarded_message_id, forwarded_by, \
                forwarded_to, forwarded_to_external, forwarded_to_name_enc, platform, delivery, channel_id, depth, path) \
             VALUES ($1, $2, $3, $4, $5, NULL, $6, NULL, $7, $8, 'whatsapp', 'unconfirmed', $9, $10, $11::uuid[])",
        )
        .bind(Uuid::now_v7())
        .bind(org)
        .bind(fc.root_message_id)
        .bind(fc.root_author_id)
        .bind(fc.source_id)
        .bind(forwarder)
        .bind(phone_arg)
        .bind(name_enc.as_deref())
        .bind(channel_arg)
        .bind(fc.depth)
        .bind(&fc.path)
        .execute(tx.conn())
        .await?;

        let event = MessageForwarded {
            kind_type: TYPE_MESSAGE_FORWARDED.to_owned(),
            event_id: Uuid::now_v7().to_string(),
            org_id: org.to_string(),
            occurred_at: now_iso(),
            conversation_id: text(fc.conversation_id),
            root_message_id: fc.root_message_id.to_string(),
            root_author_id: fc.root_author_id.to_string(),
            parent_message_id: fc.source_id.to_string(),
            forwarded_by: forwarder.to_string(),
            forwarded_to_external: phone.to_owned(),
            forwarded_to: String::new(),
            forwarded_to_channel_id: String::new(),
            forwarded_message_id: String::new(),
            platform: PLATFORM_WHATSAPP.to_owned(),
            depth: i64::from(fc.depth),
            body_preview: truncate_preview(&fc.body),
            delivery: "unconfirmed".to_owned(),
            forwarded_to_name: name.to_owned(),
            channel_id: text(fc.channel_id),
        };
        let key = match fc.scope {
            ForwardScope::Channel => text(fc.channel_id),
            ForwardScope::Dm => text(fc.conversation_id),
        };
        insert_outbox(&mut tx, &key, &event).await?;

        let pill = link_pill_detail(fc.scope, name, phone);
        let system_message_id = match fc.scope {
            ForwardScope::Channel => {
                let channel = fc.channel_id.ok_or(StoreError::Forbidden)?;
                let opts = channels::AppendOpts {
                    kind: KIND_FORWARD_EXTERNAL.to_owned(),
                    forward_platform: PLATFORM_WHATSAPP.to_owned(),
                    ..channels::AppendOpts::default()
                };
                self.append_channel_message_tx(
                    &mut tx,
                    org,
                    channel,
                    forwarder,
                    &pill,
                    client_msg_id,
                    &opts,
                )
                .await?
                .to_string()
            }
            ForwardScope::Dm => {
                let conversation = fc.conversation_id.ok_or(StoreError::Forbidden)?;
                let other = fc.other_user_id.ok_or(StoreError::Forbidden)?;
                let opts = DmAppendOpts {
                    kind: KIND_FORWARD_EXTERNAL.to_owned(),
                    forward_platform: PLATFORM_WHATSAPP.to_owned(),
                    ..DmAppendOpts::default()
                };
                self.append_message_tx(
                    &mut tx,
                    org,
                    conversation,
                    forwarder,
                    other,
                    &pill,
                    client_msg_id,
                    None,
                    fc.thread_id,
                    &opts,
                )
                .await?
                .message_id
            }
        };
        tx.commit().await?;
        Ok(LinkForwardResult {
            system_message_id,
            target_phone: phone.to_owned(),
        })
    }
}

/// What a batch destination had written when its last attempt ended (Go keeps these on `res` even on failure).
#[derive(Default)]
struct Partial {
    conversation_id: String,
    channel_id: String,
    message_ids: Vec<String>,
}

/// `forwardErrCode`: the batch's per-destination error vocabulary.
pub fn forward_error_code(error: &StoreError) -> &'static str {
    match error {
        StoreError::Forbidden => "forbidden",
        _ => "internal",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn media(prefix: &str, json: &str) -> String {
        format!("{prefix}{ENVELOPE_SENTINEL}{json}")
    }

    #[test]
    fn uuid_v5_matches_the_rfc_4122_dns_vector() {
        // RFC 4122 appendix: uuid5(NAMESPACE_DNS, "www.example.com") = 2ed6657d-e927-568b-95e1-2665a8aea6a2
        let dns = Uuid::parse_str("6ba7b810-9dad-11d1-80b4-00c04fd430c8").unwrap();
        assert_eq!(
            uuid_v5(&dns, b"www.example.com").to_string(),
            "2ed6657d-e927-568b-95e1-2665a8aea6a2"
        );
    }

    #[test]
    fn namespaces_are_the_go_constants() {
        assert_eq!(
            FORWARD_BATCH_NAMESPACE.to_string(),
            "3538bc31-9b88-4d71-9b50-e93ed4a1d4f7"
        );
        assert_eq!(
            FORWARD_NOTICE_NAMESPACE.to_string(),
            "c0a5a8d4-6a37-4a0e-9d4e-5b7d6a3f2e91"
        );
    }

    #[test]
    fn media_ids_are_files_then_thumbs() {
        let body = media(
            "photo",
            r#"{"kind":"media","items":[{"id":"f1","thumbId":"t1"},{"id":"f2"}]}"#,
        );
        assert_eq!(media_attachment_ids(&body), vec!["f1", "f2", "t1"]);
        assert!(media_attachment_ids("plain").is_empty());
        assert!(
            media_attachment_ids(&media("x", r#"{"kind":"location","items":[{"id":"a"}]}"#))
                .is_empty()
        );
        assert!(media_attachment_ids(&media("x", r#"{"kind":"media","items":[]}"#)).is_empty());
        assert!(media_attachment_ids(&media("x", "not json")).is_empty());
    }

    #[test]
    fn rewrite_remaps_drops_and_sorts_like_go() {
        let body = media(
            "photo",
            r#"{"kind":"media","z":1,"items":[{"id":"f1","thumbId":"t1","a":"<b>"},{"id":"gone"}]}"#,
        );
        let mut remap = HashMap::new();
        remap.insert("f1".to_owned(), "F1".to_owned());
        let out = rewrite_media_attachment_ids(&body, &remap).unwrap();
        // unmapped thumb removed; unmapped item dropped; keys sorted; HTML escaped
        assert_eq!(
            out,
            media(
                "photo",
                r#"{"items":[{"a":"\u003cb\u003e","id":"F1"}],"kind":"media","z":1}"#
            )
        );
    }

    #[test]
    fn rewrite_with_nothing_surviving_is_the_prefix_alone() {
        let body = media("photo", r#"{"kind":"media","items":[{"id":"gone"}]}"#);
        assert_eq!(
            rewrite_media_attachment_ids(&body, &HashMap::new()).as_deref(),
            Some("photo")
        );
        assert_eq!(rewrite_media_attachment_ids("plain", &HashMap::new()), None);
    }

    #[test]
    fn pill_detail_matches_go() {
        assert_eq!(
            link_pill_detail(ForwardScope::Dm, "Ann", "4915"),
            "to Ann (+4915)"
        );
        assert_eq!(
            link_pill_detail(ForwardScope::Channel, "Ann", "4915"),
            "to Ann"
        );
        assert_eq!(link_pill_detail(ForwardScope::Dm, "", "4915"), "to +4915");
        assert_eq!(link_pill_detail(ForwardScope::Channel, "", "4915"), "");
    }

    #[test]
    fn batch_ids_are_deterministic_and_input_sensitive() {
        let a = derived_client_msg_id("b", "user", "t", "s");
        assert_eq!(a, derived_client_msg_id("b", "user", "t", "s"));
        assert_ne!(a, derived_client_msg_id("b", "channel", "t", "s"));
        assert_eq!(a.get_version_num(), 5);
    }

    #[test]
    fn dedupe_keeps_first_and_error_codes() {
        assert_eq!(
            dedupe_strings(&["a".into(), "b".into(), "a".into()]),
            vec!["a", "b"]
        );
        assert_eq!(forward_error_code(&StoreError::Forbidden), "forbidden");
        assert_eq!(forward_error_code(&StoreError::NotFound), "internal");
    }
}
