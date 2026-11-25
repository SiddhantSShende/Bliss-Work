//! Channel messaging core: ports of `channels.go` (`CreateChannel`, `addChannelMembers`, `SendChannelMessage`,
//! `requireChannelMember`, `channelMemberIDs[All]`), `append_channel.go` (`appendChannelMessageTx`) and
//! `channels_membership.go` (`JoinChannel`, `LeaveChannel`, `InternalChannelMembership`, `ChannelMemberIDs`).
//!
//! NOT implemented here (REMAINING, see the migration doc): listing/browsing, rename, delete, roles, kick, channel
//! blocks management, receipts, pins, reactions, stars, forwards, `clear`, attachment activity kinds.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use serde::Serialize;
use sqlx::Row;
use uuid::Uuid;

use super::users::{Names, username, usernames, verify_members_in_org};
use super::{
    KIND_ATTACHMENT_DOWNLOADED, KIND_ATTACHMENT_OPENED, KIND_CHANNEL_CREATED,
    KIND_CHANNEL_MEMBER_ADDED, KIND_CHANNEL_MEMBER_LEFT, KIND_SCREENSHOT_ATTEMPT, KIND_TEXT,
    ROLE_MEMBER, ROLE_OWNER, Store, dedupe_members, retry, screenshot_attempt_body,
    user_display_name, uuid_v3_nil,
};
use crate::apierror::StoreError;
use crate::crypto_boundary;
use crate::events::{
    ChannelMemberJoined, ChannelMessageCreated, TYPE_CHANNEL_MEMBER_JOINED,
    TYPE_CHANNEL_MESSAGE_CREATED,
};
use crate::outbox::{insert_outbox, insert_outbox_batch, now_iso};
use crate::slog;

/// `maxChannelFanout`: an event's `members` roster is capped (with a warning) at 20 000.
pub const MAX_CHANNEL_FANOUT: i64 = 20_000;
/// `channelMemberPageSize` of `channelMemberIDsAll`.
pub const MEMBER_PAGE_SIZE: i64 = 1000;

/// `ChannelDTO` as returned by `POST /channels` (only the fields `CreateChannel` sets; the rest keep Go's zero
/// values and are emitted in declaration order, `lastMessage`/`lastMessageAt` as `null`).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CreatedChannel {
    pub id: String,
    pub name: String,
    #[serde(rename = "memberCount")]
    pub member_count: usize,
    #[serde(rename = "lastMessage")]
    pub last_message: Option<String>,
    #[serde(rename = "lastMessageAt")]
    pub last_message_at: Option<String>,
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

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ChannelSendResult {
    #[serde(rename = "messageId")]
    pub message_id: String,
    pub seq: i64,
}

/// `ChannelMembershipSnapshot`.
#[derive(Debug, Clone)]
pub struct MembershipSnapshot {
    pub org_id: Uuid,
    pub name: String,
    pub is_locked: bool,
    pub member_ids: Vec<Uuid>,
}

#[derive(Default)]
pub(super) struct AppendOpts {
    pub(super) kind: String,
    pub(super) channel_name: String,
    pub(super) sender_display_name: String,
    /// `channelAppendOpts.messageID`: a pre-allocated id (forward clones).
    pub(super) message_id: Option<Uuid>,
    pub(super) is_forward: bool,
    pub(super) forwarded_from: Option<Uuid>,
    /// Set ONLY by the external forward-link pill.
    pub(super) forward_platform: String,
}

/// `classifyChannelOrgLookup`: unknown channel and other-org channel are one answer.
pub(super) async fn channel_org_guard(
    tx: &mut Tx,
    org: Uuid,
    channel: Uuid,
) -> Result<(), StoreError> {
    let found: Option<Uuid> = sqlx::query_scalar("SELECT org_id FROM channels WHERE id = $1")
        .bind(channel)
        .fetch_optional(tx.conn())
        .await?;
    match found {
        Some(channel_org) if channel_org == org => Ok(()),
        _ => Err(StoreError::Forbidden),
    }
}

/// `requireChannelMember`.
pub async fn require_channel_member(
    tx: &mut Tx,
    org: Uuid,
    channel: Uuid,
    user: Uuid,
) -> Result<(), StoreError> {
    channel_org_guard(tx, org, channel).await?;
    let member: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM channel_members WHERE channel_id = $1 AND user_id = $2)",
    )
    .bind(channel)
    .bind(user)
    .fetch_one(tx.conn())
    .await?;
    if member {
        Ok(())
    } else {
        Err(StoreError::Forbidden)
    }
}

/// `channelManagerCheck`: org_admin claim, or owner/admin of the channel.
pub(super) async fn require_channel_manager(
    tx: &mut Tx,
    org: Uuid,
    channel: Uuid,
    user: Uuid,
    claim_roles: &[String],
) -> Result<(), StoreError> {
    channel_org_guard(tx, org, channel).await?;
    if claim_roles.iter().any(|role| role == "org_admin") {
        return Ok(());
    }
    let role: Option<String> = sqlx::query_scalar(
        "SELECT role FROM channel_members WHERE channel_id = $1 AND user_id = $2",
    )
    .bind(channel)
    .bind(user)
    .fetch_optional(tx.conn())
    .await?;
    match role.as_deref() {
        Some("owner" | "admin") => Ok(()),
        _ => Err(StoreError::Forbidden),
    }
}

pub(super) async fn is_blocked(tx: &mut Tx, channel: Uuid, user: Uuid) -> Result<bool, StoreError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM channel_blocks WHERE channel_id = $1 AND user_id = $2)",
    )
    .bind(channel)
    .bind(user)
    .fetch_one(tx.conn())
    .await?)
}

/// `channelMemberIDs`: the event roster, by join order, capped at `MAX_CHANNEL_FANOUT`.
pub async fn channel_member_ids(tx: &mut Tx, channel: Uuid) -> Result<Vec<Uuid>, StoreError> {
    let mut ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT user_id FROM channel_members WHERE channel_id = $1 ORDER BY joined_at LIMIT $2",
    )
    .bind(channel)
    .bind(MAX_CHANNEL_FANOUT + 1)
    .fetch_all(tx.conn())
    .await?;
    if ids.len() as i64 > MAX_CHANNEL_FANOUT {
        slog::warn(
            "channel membership exceeds the fan-out cap; event will not reach every member",
            &[
                ("channelId", serde_json::json!(channel.to_string())),
                ("cap", serde_json::json!(MAX_CHANNEL_FANOUT)),
            ],
        );
        ids.truncate(MAX_CHANNEL_FANOUT as usize);
    }
    Ok(ids)
}

/// `channelMemberIDsAll`: every member, keyset-paged by `(joined_at, user_id)`.
async fn channel_member_ids_all(tx: &mut Tx, channel: Uuid) -> Result<Vec<Uuid>, StoreError> {
    let mut out: Vec<Uuid> = Vec::new();
    let mut after: Option<(String, Uuid)> = None;
    loop {
        let rows = match &after {
            None => {
                sqlx::query(
                    "SELECT user_id, joined_at::text AS joined FROM channel_members WHERE channel_id = $1 \
                     ORDER BY joined_at, user_id LIMIT $2",
                )
                .bind(channel)
                .bind(MEMBER_PAGE_SIZE)
                .fetch_all(tx.conn())
                .await?
            }
            Some((joined, user)) => {
                sqlx::query(
                    "SELECT user_id, joined_at::text AS joined FROM channel_members WHERE channel_id = $1 \
                       AND (joined_at, user_id) > ($2::text::timestamptz, $3) ORDER BY joined_at, user_id LIMIT $4",
                )
                .bind(channel)
                .bind(joined)
                .bind(user)
                .bind(MEMBER_PAGE_SIZE)
                .fetch_all(tx.conn())
                .await?
            }
        };
        let count = rows.len() as i64;
        for row in &rows {
            let user: Uuid = row.try_get("user_id")?;
            out.push(user);
            after = Some((row.try_get("joined")?, user));
        }
        if count < MEMBER_PAGE_SIZE {
            return Ok(out);
        }
    }
}

pub(super) fn display_name_list(
    ids: &[Uuid],
    names: &std::collections::HashMap<Uuid, Names>,
) -> String {
    ids.iter()
        .map(|id| {
            let n = names.get(id).cloned().unwrap_or_default();
            user_display_name(&n.display_name, &n.username)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

impl Store {
    /// `appendChannelMessageTx`: idempotent on `(channel, sender, client_msg_id)`; allocates `seq`, encrypts the body,
    /// and emits `channel.message.created` with the roster resolved server-side.
    pub(super) async fn append_channel_message_tx(
        &self,
        tx: &mut Tx,
        org: Uuid,
        channel: Uuid,
        sender: Uuid,
        body: &str,
        client_msg_id: Uuid,
        opts: &AppendOpts,
    ) -> Result<Uuid, StoreError> {
        if let Some(existing) = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM channel_messages WHERE channel_id = $1 AND sender_id = $2 AND client_msg_id = $3",
        )
        .bind(channel)
        .bind(sender)
        .bind(client_msg_id)
        .fetch_optional(tx.conn())
        .await?
        {
            return Ok(existing);
        }
        let seq: i64 = sqlx::query_scalar(
            "UPDATE channels SET seq_counter = seq_counter + 1, last_msg_at = now() WHERE id = $1 RETURNING seq_counter",
        )
        .bind(channel)
        .fetch_one(tx.conn())
        .await?;
        let body_enc = crypto_boundary::encrypt(&self.cryptor, tx, &org.to_string(), body).await?;
        let message_id = opts.message_id.unwrap_or_else(Uuid::now_v7);
        let kind = if opts.kind.is_empty() {
            KIND_TEXT
        } else {
            opts.kind.as_str()
        };
        sqlx::query(
            "INSERT INTO channel_messages (id, org_id, channel_id, seq, sender_id, body, body_enc, client_msg_id, kind, \
                is_forward, forwarded_from_message_id, forward_platform) \
             VALUES ($1, $2, $3, $4, $5, NULL, $6, $7, $8, $9, $10, $11)",
        )
        .bind(message_id)
        .bind(org)
        .bind(channel)
        .bind(seq)
        .bind(sender)
        .bind(&body_enc)
        .bind(client_msg_id)
        .bind(kind)
        .bind(opts.is_forward)
        .bind(opts.forwarded_from)
        .bind(if opts.forward_platform.is_empty() { None } else { Some(opts.forward_platform.as_str()) })
        .execute(tx.conn())
        .await?;
        let members = channel_member_ids(tx, channel).await?;
        let sender_name = username(tx, sender).await?;
        let event = ChannelMessageCreated {
            kind_type: TYPE_CHANNEL_MESSAGE_CREATED.to_owned(),
            event_id: Uuid::now_v7().to_string(),
            org_id: org.to_string(),
            occurred_at: now_iso(),
            channel_id: channel.to_string(),
            message_id: message_id.to_string(),
            seq,
            sender_id: sender.to_string(),
            sender_username: sender_name,
            body: body.to_owned(),
            members: members.iter().map(Uuid::to_string).collect(),
            sender_display_name: opts.sender_display_name.clone(),
            channel_name: opts.channel_name.clone(),
            kind: opts.kind.clone(),
            is_forward: opts.is_forward,
            forward_platform: opts.forward_platform.clone(),
            reply_to_id: String::new(),
            task_id: None,
        };
        insert_outbox(tx, &channel.to_string(), &event).await?;
        Ok(message_id)
    }

    /// `CreateChannel`: the creator becomes `owner`, the others `member`; a `channel_created` notice and (when there
    /// are initial members) a `channel_member_added` notice are appended, both with deterministic client ids.
    pub async fn create_channel(
        &self,
        org: Uuid,
        creator: Uuid,
        name: &str,
        is_locked: bool,
        member_ids: &[Uuid],
    ) -> Result<CreatedChannel, StoreError> {
        let members = dedupe_members(Some(creator), member_ids);
        let channel = Uuid::now_v7();
        retry(|| {
            self.create_channel_once(org, creator, name, is_locked, member_ids, &members, channel)
        })
        .await?;
        Ok(CreatedChannel {
            id: channel.to_string(),
            name: name.to_owned(),
            member_count: members.len(),
            last_message: None,
            last_message_at: None,
            cleared: false,
            unread: 0,
            is_locked,
            i_am_member: true,
            created_by: String::new(),
            my_role: ROLE_OWNER.to_owned(),
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn create_channel_once(
        &self,
        org: Uuid,
        creator: Uuid,
        name: &str,
        is_locked: bool,
        member_ids: &[Uuid],
        members: &[Uuid],
        channel: Uuid,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_org(org).await?;
        verify_members_in_org(&mut tx, org, member_ids).await?;
        sqlx::query("INSERT INTO channels (id, org_id, name, is_locked, created_by) VALUES ($1, $2, $3, $4, $5)")
            .bind(channel)
            .bind(org)
            .bind(name)
            .bind(is_locked)
            .bind(creator)
            .execute(tx.conn())
            .await?;
        for user in members {
            let role = if *user == creator {
                ROLE_OWNER
            } else {
                ROLE_MEMBER
            };
            insert_channel_member_if_new(&mut tx, channel, org, *user, role).await?;
        }
        let names = self.cached_user_names(&mut tx, org, creator).await?;
        let creator_name = user_display_name(&names.display_name, &names.username);
        self.append_channel_message_tx(
            &mut tx,
            org,
            channel,
            creator,
            &format!("{creator_name} created channel {name}"),
            uuid_v3_nil(&format!("channel-created:{channel}")),
            &AppendOpts {
                kind: KIND_CHANNEL_CREATED.to_owned(),
                channel_name: name.to_owned(),
                sender_display_name: creator_name,
                ..AppendOpts::default()
            },
        )
        .await?;
        let initial = &members[1..];
        if !initial.is_empty() {
            let resolved = usernames(&mut tx, initial).await?;
            let verb = if initial.len() == 1 { "was" } else { "were" };
            let body = format!(
                "{} {verb} added to channel",
                display_name_list(initial, &resolved)
            );
            self.append_channel_message_tx(
                &mut tx,
                org,
                channel,
                creator,
                &body,
                uuid_v3_nil(&format!("channel-members-added:{channel}")),
                &AppendOpts {
                    kind: KIND_CHANNEL_MEMBER_ADDED.to_owned(),
                    ..AppendOpts::default()
                },
            )
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// `AddChannelMembers` (`require_manager = true`, claim roles from the JWT) and `AddChannelMembersInternal`
    /// (task-svc: the channel must exist in the org; task-svc's task permissions are the authorization boundary).
    pub async fn add_channel_members(
        &self,
        org: Uuid,
        channel: Uuid,
        caller: Uuid,
        claim_roles: Option<&[String]>,
        member_ids: &[Uuid],
    ) -> Result<(), StoreError> {
        retry(|| self.add_channel_members_once(org, channel, caller, claim_roles, member_ids)).await
    }

    async fn add_channel_members_once(
        &self,
        org: Uuid,
        channel: Uuid,
        caller: Uuid,
        claim_roles: Option<&[String]>,
        member_ids: &[Uuid],
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_org(org).await?;
        match claim_roles {
            Some(roles) => require_channel_manager(&mut tx, org, channel, caller, roles).await?,
            None => {
                let exists: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM channels WHERE id = $1 AND org_id = $2)",
                )
                .bind(channel)
                .bind(org)
                .fetch_one(tx.conn())
                .await?;
                if !exists {
                    return Err(StoreError::Forbidden);
                }
            }
        }
        let ids = dedupe_members(None, member_ids);
        if ids.is_empty() {
            tx.commit().await?;
            return Ok(());
        }
        verify_members_in_org(&mut tx, org, &ids).await?;
        let channel_name: String = sqlx::query_scalar("SELECT name FROM channels WHERE id = $1")
            .bind(channel)
            .fetch_one(tx.conn())
            .await?;
        let blocked: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM channel_blocks WHERE channel_id = $1 AND user_id = ANY($2)",
        )
        .bind(channel)
        .bind(&ids)
        .fetch_one(tx.conn())
        .await?;
        if blocked > 0 {
            return Err(StoreError::Forbidden);
        }
        let added: Vec<Uuid> = sqlx::query_scalar(
            "INSERT INTO channel_members (channel_id, org_id, user_id) SELECT $1, $2, unnest($3::uuid[]) \
             ON CONFLICT (channel_id, user_id) DO NOTHING RETURNING user_id",
        )
        .bind(channel)
        .bind(org)
        .bind(&ids)
        .fetch_all(tx.conn())
        .await?;
        if added.is_empty() {
            tx.commit().await?;
            return Ok(());
        }
        let names = usernames(&mut tx, &added).await?;
        let actor = self.cached_user_names(&mut tx, org, caller).await?;
        let actor_name = user_display_name(&actor.display_name, &actor.username);
        self.append_channel_message_tx(
            &mut tx,
            org,
            channel,
            caller,
            &format!(
                "{actor_name} added {} to the channel",
                display_name_list(&added, &names)
            ),
            Uuid::now_v7(),
            &AppendOpts {
                kind: KIND_CHANNEL_MEMBER_ADDED.to_owned(),
                ..AppendOpts::default()
            },
        )
        .await?;
        let joined: Vec<ChannelMemberJoined> = added
            .iter()
            .map(|user| ChannelMemberJoined {
                kind_type: TYPE_CHANNEL_MEMBER_JOINED.to_owned(),
                event_id: Uuid::now_v7().to_string(),
                org_id: org.to_string(),
                occurred_at: now_iso(),
                channel_id: channel.to_string(),
                channel_name: channel_name.clone(),
                user_id: user.to_string(),
                username: names
                    .get(user)
                    .map(|n| n.username.clone())
                    .unwrap_or_default(),
                actor_id: caller.to_string(),
                actor_display_name: actor_name.clone(),
            })
            .collect();
        insert_outbox_batch(&mut tx, &channel.to_string(), &joined).await?;
        tx.commit().await?;
        Ok(())
    }

    /// `SendChannelMessage`.
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors the legacy Go signature; a parameter struct is a refactor for after parity validation"
    )]
    pub async fn send_channel_message(
        &self,
        org: Uuid,
        channel: Uuid,
        sender: Uuid,
        body: &str,
        client_msg_id: Uuid,
        kind: &str,
        reply_to_id: Option<Uuid>,
        attachment_id: Option<Uuid>,
    ) -> Result<ChannelSendResult, StoreError> {
        retry(|| {
            self.send_channel_message_once(
                org,
                channel,
                sender,
                body,
                client_msg_id,
                kind,
                reply_to_id,
                attachment_id,
            )
        })
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_channel_message_once(
        &self,
        org: Uuid,
        channel: Uuid,
        sender: Uuid,
        body: &str,
        client_msg_id: Uuid,
        kind: &str,
        reply_to_id: Option<Uuid>,
        attachment_id: Option<Uuid>,
    ) -> Result<ChannelSendResult, StoreError> {
        let mut tx = self.begin_org(org).await?;
        require_channel_member(&mut tx, org, channel, sender).await?;
        if is_blocked(&mut tx, channel, sender).await? {
            return Err(StoreError::Forbidden);
        }
        let existing = sqlx::query(
            "SELECT id, seq FROM channel_messages WHERE channel_id = $1 AND sender_id = $2 AND client_msg_id = $3",
        )
        .bind(channel)
        .bind(sender)
        .bind(client_msg_id)
        .fetch_optional(tx.conn())
        .await?;
        if let Some(row) = existing {
            tx.commit().await?;
            return Ok(ChannelSendResult {
                message_id: row.try_get::<Uuid, _>("id")?.to_string(),
                seq: row.try_get("seq")?,
            });
        }
        let seq: i64 = sqlx::query_scalar(
            "UPDATE channels SET seq_counter = seq_counter + 1, last_msg_at = now() WHERE id = $1 RETURNING seq_counter",
        )
        .bind(channel)
        .fetch_one(tx.conn())
        .await?;
        let names = self.cached_user_names(&mut tx, org, sender).await?;
        let body = if kind == KIND_SCREENSHOT_ATTEMPT {
            screenshot_attempt_body(&names.display_name, &names.username)
        } else if kind == KIND_ATTACHMENT_OPENED || kind == KIND_ATTACHMENT_DOWNLOADED {
            let attachment = attachment_id.ok_or(StoreError::Forbidden)?;
            let filename = self
                .attachment_for_activity(
                    &mut tx,
                    org,
                    attachment,
                    sender,
                    super::attachments::SCOPE_CHANNEL,
                    channel,
                )
                .await?;
            super::attachments::attachment_action_body(
                kind == KIND_ATTACHMENT_OPENED,
                &names.display_name,
                &names.username,
                &filename,
            )
        } else {
            body.to_owned()
        };
        let body_enc =
            crypto_boundary::encrypt(&self.cryptor, &mut tx, &org.to_string(), &body).await?;
        let message_id = Uuid::now_v7();
        let kind_arg = if kind.is_empty() { KIND_TEXT } else { kind };
        let inserted = sqlx::query(
            "INSERT INTO channel_messages (id, org_id, channel_id, seq, sender_id, body, body_enc, client_msg_id, kind, reply_to_id) \
             VALUES ($1, $2, $3, $4, $5, NULL, $6, $7, $8, $9) \
             ON CONFLICT (channel_id, sender_id, client_msg_id) DO NOTHING",
        )
        .bind(message_id)
        .bind(org)
        .bind(channel)
        .bind(seq)
        .bind(sender)
        .bind(&body_enc)
        .bind(client_msg_id)
        .bind(kind_arg)
        .bind(reply_to_id)
        .execute(tx.conn())
        .await?
        .rows_affected();
        if inserted == 0 {
            let row = sqlx::query(
                "SELECT id, seq FROM channel_messages WHERE channel_id = $1 AND sender_id = $2 AND client_msg_id = $3",
            )
            .bind(channel)
            .bind(sender)
            .bind(client_msg_id)
            .fetch_one(tx.conn())
            .await?;
            tx.commit().await?;
            return Ok(ChannelSendResult {
                message_id: row.try_get::<Uuid, _>("id")?.to_string(),
                seq: row.try_get("seq")?,
            });
        }
        let members = channel_member_ids(&mut tx, channel).await?;
        let channel_name: String = sqlx::query_scalar("SELECT name FROM channels WHERE id = $1")
            .bind(channel)
            .fetch_one(tx.conn())
            .await?;
        let event = ChannelMessageCreated {
            kind_type: TYPE_CHANNEL_MESSAGE_CREATED.to_owned(),
            event_id: Uuid::now_v7().to_string(),
            org_id: org.to_string(),
            occurred_at: now_iso(),
            channel_id: channel.to_string(),
            message_id: message_id.to_string(),
            seq,
            sender_id: sender.to_string(),
            sender_username: names.username,
            body,
            members: members.iter().map(Uuid::to_string).collect(),
            sender_display_name: names.display_name,
            channel_name,
            kind: kind.to_owned(),
            is_forward: false,
            forward_platform: String::new(),
            reply_to_id: reply_to_id.map(|r| r.to_string()).unwrap_or_default(),
            task_id: None,
        };
        insert_outbox(&mut tx, &channel.to_string(), &event).await?;
        tx.commit().await?;
        Ok(ChannelSendResult {
            message_id: message_id.to_string(),
            seq,
        })
    }

    /// `JoinChannel`: open channels only (`is_locked = false`), refused when blocked; a first join appends a notice and
    /// emits `channel.member.joined` with `actorId == userId` (a self-join, which notification-svc must not announce).
    pub async fn join_channel(
        &self,
        org: Uuid,
        channel: Uuid,
        caller: Uuid,
    ) -> Result<(), StoreError> {
        retry(|| async move {
            let mut tx = self.begin_org(org).await?;
            let row = sqlx::query("SELECT org_id, is_locked, name FROM channels WHERE id = $1")
                .bind(channel)
                .fetch_optional(tx.conn())
                .await?;
            let Some(row) = row else {
                return Err(StoreError::Forbidden);
            };
            let channel_org: Uuid = row.try_get("org_id")?;
            let locked: bool = row.try_get("is_locked")?;
            let name: String = row.try_get("name")?;
            if channel_org != org || locked || is_blocked(&mut tx, channel, caller).await? {
                return Err(StoreError::Forbidden);
            }
            if insert_channel_member_if_new(&mut tx, channel, org, caller, ROLE_MEMBER).await? {
                let names = self.cached_user_names(&mut tx, org, caller).await?;
                self.append_channel_message_tx(
                    &mut tx,
                    org,
                    channel,
                    caller,
                    &format!(
                        "{} joined the channel",
                        user_display_name(&names.display_name, &names.username)
                    ),
                    Uuid::now_v7(),
                    &AppendOpts {
                        kind: KIND_CHANNEL_MEMBER_ADDED.to_owned(),
                        ..AppendOpts::default()
                    },
                )
                .await?;
                let uname = username(&mut tx, caller).await?;
                let event = ChannelMemberJoined {
                    kind_type: TYPE_CHANNEL_MEMBER_JOINED.to_owned(),
                    event_id: Uuid::now_v7().to_string(),
                    org_id: org.to_string(),
                    occurred_at: now_iso(),
                    channel_id: channel.to_string(),
                    channel_name: name,
                    user_id: caller.to_string(),
                    username: uname,
                    actor_id: caller.to_string(),
                    actor_display_name: String::new(),
                };
                insert_outbox(&mut tx, &channel.to_string(), &event).await?;
            }
            tx.commit().await?;
            Ok(())
        })
        .await
    }

    /// `LeaveChannel`: remove the caller, record `channel_member_history(reason='left')`, append the notice.
    pub async fn leave_channel(
        &self,
        org: Uuid,
        channel: Uuid,
        caller: Uuid,
    ) -> Result<(), StoreError> {
        retry(|| async move {
            let mut tx = self.begin_org(org).await?;
            channel_org_guard(&mut tx, org, channel).await?;
            let removed = sqlx::query("DELETE FROM channel_members WHERE channel_id = $1 AND user_id = $2")
                .bind(channel)
                .bind(caller)
                .execute(tx.conn())
                .await?
                .rows_affected();
            if removed == 0 {
                tx.commit().await?;
                return Ok(());
            }
            sqlx::query(
                "INSERT INTO channel_member_history (channel_id, org_id, user_id, reason) VALUES ($1, $2, $3, 'left')",
            )
            .bind(channel)
            .bind(org)
            .bind(caller)
            .execute(tx.conn())
            .await?;
            let names = usernames(&mut tx, &[caller]).await?;
            let body = format!("{} left the channel", display_name_list(&[caller], &names));
            self.append_channel_message_tx(
                &mut tx,
                org,
                channel,
                caller,
                &body,
                Uuid::now_v7(),
                &AppendOpts { kind: KIND_CHANNEL_MEMBER_LEFT.to_owned(), ..AppendOpts::default() },
            )
            .await?;
            tx.commit().await?;
            Ok(())
        })
        .await
    }

    /// `InternalChannelMembership` (task-svc): the caller must be a member; other-org / unknown / non-member are one
    /// answer (`Forbidden`, which the route turns into 404).
    pub async fn internal_channel_membership(
        &self,
        org: Uuid,
        channel: Uuid,
        caller: Uuid,
    ) -> Result<MembershipSnapshot, StoreError> {
        retry(|| async move {
            let mut tx = self.begin_org(org).await?;
            require_channel_member(&mut tx, org, channel, caller).await?;
            let row = sqlx::query("SELECT name, is_locked FROM channels WHERE id = $1")
                .bind(channel)
                .fetch_optional(tx.conn())
                .await?
                .ok_or(StoreError::NotFound)?;
            let member_ids = channel_member_ids(&mut tx, channel).await?;
            tx.commit().await?;
            Ok(MembershipSnapshot {
                org_id: org,
                name: row.try_get("name")?,
                is_locked: row.try_get("is_locked")?,
                member_ids,
            })
        })
        .await
    }

    /// `ChannelMemberIDs` (`GET /channels/{id}/members`): every member of a channel the caller belongs to.
    pub async fn channel_member_ids_for(
        &self,
        org: Uuid,
        channel: Uuid,
        caller: Uuid,
    ) -> Result<Vec<Uuid>, StoreError> {
        retry(|| async move {
            let mut tx = self.begin_org(org).await?;
            require_channel_member(&mut tx, org, channel, caller).await?;
            let ids = channel_member_ids_all(&mut tx, channel).await?;
            tx.commit().await?;
            Ok(ids)
        })
        .await
    }
}

/// `insertChannelMemberIfNew`.
async fn insert_channel_member_if_new(
    tx: &mut Tx,
    channel: Uuid,
    org: Uuid,
    user: Uuid,
    role: &str,
) -> Result<bool, StoreError> {
    let rows = sqlx::query(
        "INSERT INTO channel_members (channel_id, org_id, user_id, role) VALUES ($1, $2, $3, $4) \
         ON CONFLICT (channel_id, user_id) DO NOTHING",
    )
    .bind(channel)
    .bind(org)
    .bind(user)
    .bind(role)
    .execute(tx.conn())
    .await?
    .rows_affected();
    Ok(rows == 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn created_channel_json_matches_the_go_dto_zero_values() {
        let dto = CreatedChannel {
            id: "i".into(),
            name: "n".into(),
            member_count: 2,
            last_message: None,
            last_message_at: None,
            cleared: false,
            unread: 0,
            is_locked: true,
            i_am_member: true,
            created_by: String::new(),
            my_role: "owner".into(),
        };
        assert_eq!(
            serde_json::to_string(&dto).unwrap(),
            r#"{"id":"i","name":"n","memberCount":2,"lastMessage":null,"lastMessageAt":null,"cleared":false,"unread":0,"isLocked":true,"iAmMember":true,"createdBy":"","myRole":"owner"}"#
        );
    }

    #[test]
    fn display_name_list_falls_back_per_member() {
        let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let mut names = HashMap::new();
        names.insert(
            a,
            Names {
                username: "au".into(),
                display_name: "Ann".into(),
            },
        );
        assert_eq!(display_name_list(&[a, b], &names), "Ann, Someone");
    }

    #[test]
    fn fanout_cap_is_twenty_thousand() {
        assert_eq!(MAX_CHANNEL_FANOUT, 20_000);
    }
}
