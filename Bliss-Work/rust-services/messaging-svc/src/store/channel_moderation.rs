//! Channel moderation and the roster/picker reads: ports of `channels_moderation.go` (`KickChannelMember`,
//! `SetChannelMemberRole`, `BlockFromChannel`, `UnblockFromChannel`), `channels_roles.go` (`ChannelRoster`, `channelRole`)
//! and `channels_picker.go` (`ListMyChannelsPage`).
//!
//! Rules reproduced: only a channel owner/admin or an `org_admin` claim moderates; nobody moderates themselves; an
//! `owner` can never be kicked, blocked or demoted away (`ErrLastOwner`, 409) - ownership is TRANSFERRED by granting
//! `owner` to someone else, which demotes the previous owner(s) to `admin`; an `admin` can be kicked/blocked only by the
//! `owner` or an `org_admin`; kick and block are idempotent for a non-member. Every change emits a
//! `channel.member.*` / `channel.blocked|unblocked` event whose `members` is the SURVIVING roster (consumers route to
//! `members + userId` so the removed member's own client learns too).
//!
//! STATUS: written without a compiler; never compiled or executed.

use serde::Serialize;
use sqlx::Row;
use uuid::Uuid;

use super::channel_actions::{clamp_channel_page, clamp_offset};
use super::channel_reads::ChannelDto;
use super::channels::{
    AppendOpts, channel_member_ids, display_name_list, require_channel_manager,
    require_channel_member,
};
use super::users::usernames;
use super::{
    KIND_CHANNEL_MEMBER_LEFT, KIND_CHANNEL_MEMBER_REMOVED, ROLE_MEMBER, ROLE_OWNER, Store, retry,
};
use crate::apierror::StoreError;
use crate::events::{
    ChannelMembershipChanged, TYPE_CHANNEL_BLOCKED, TYPE_CHANNEL_MEMBER_REMOVED,
    TYPE_CHANNEL_ROLE_CHANGED, TYPE_CHANNEL_UNBLOCKED,
};
use crate::outbox::{insert_outbox, now_iso};

const ROLE_ADMIN: &str = "admin";
pub const MAX_BLOCK_REASON_BYTES: usize = 280;

/// `ChannelMember`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ChannelMember {
    #[serde(rename = "userId")]
    pub user_id: String,
    pub role: String,
    #[serde(rename = "joinedAt")]
    pub joined_at: String,
    pub blocked: bool,
}

fn is_org_admin(roles: &[String]) -> bool {
    roles.iter().any(|role| role == "org_admin")
}

/// `channelRole`: `None` when not a member.
async fn channel_role(
    tx: &mut bliss_db::Tx,
    channel: Uuid,
    user: Uuid,
) -> Result<Option<String>, StoreError> {
    Ok(sqlx::query_scalar(
        "SELECT role FROM channel_members WHERE channel_id = $1 AND user_id = $2",
    )
    .bind(channel)
    .bind(user)
    .fetch_optional(tx.conn())
    .await?)
}

/// `emitChannelEvent`.
async fn emit(
    tx: &mut bliss_db::Tx,
    event_type: &str,
    org: Uuid,
    channel: Uuid,
    user: Uuid,
    actor: Uuid,
) -> Result<(), StoreError> {
    let members = channel_member_ids(tx, channel).await?;
    let event = ChannelMembershipChanged {
        kind_type: event_type.to_owned(),
        event_id: Uuid::now_v7().to_string(),
        org_id: org.to_string(),
        occurred_at: now_iso(),
        channel_id: channel.to_string(),
        user_id: user.to_string(),
        actor_id: actor.to_string(),
        members: members.iter().map(Uuid::to_string).collect(),
    };
    insert_outbox(tx, &channel.to_string(), &event).await
}

/// `canModerateAdmin`: only the owner or an `org_admin` may act on an admin.
async fn require_owner_or_org_admin(
    tx: &mut bliss_db::Tx,
    channel: Uuid,
    caller: Uuid,
    roles: &[String],
) -> Result<(), StoreError> {
    let role = channel_role(tx, channel, caller).await?;
    if role.as_deref() != Some(ROLE_OWNER) && !is_org_admin(roles) {
        return Err(StoreError::Forbidden);
    }
    Ok(())
}

/// Truncate to at most 280 BYTES on a character boundary (Go slices bytes and may split a rune; PostgreSQL would then
/// reject the invalid UTF-8, so the safe cut is the only behaviour worth reproducing).
pub fn truncate_reason(reason: &str) -> String {
    if reason.len() <= MAX_BLOCK_REASON_BYTES {
        return reason.to_owned();
    }
    let mut cut = MAX_BLOCK_REASON_BYTES;
    while !reason.is_char_boundary(cut) {
        cut -= 1;
    }
    reason[..cut].to_owned()
}

impl Store {
    /// `appendMembershipNoticeTx`: "X left the channel" (self) or "X removed Y from the channel" (moderator).
    async fn append_membership_notice(
        &self,
        tx: &mut bliss_db::Tx,
        org: Uuid,
        channel: Uuid,
        actor: Uuid,
        target: Uuid,
    ) -> Result<(), StoreError> {
        let mut ids = vec![actor];
        if target != actor {
            ids.push(target);
        }
        let names = usernames(tx, &ids).await?;
        let actor_name = display_name_list(&[actor], &names);
        let (body, kind) = if target == actor {
            (
                format!("{actor_name} left the channel"),
                KIND_CHANNEL_MEMBER_LEFT,
            )
        } else {
            (
                format!(
                    "{actor_name} removed {} from the channel",
                    display_name_list(&[target], &names)
                ),
                KIND_CHANNEL_MEMBER_REMOVED,
            )
        };
        self.append_channel_message_tx(
            tx,
            org,
            channel,
            actor,
            &body,
            Uuid::now_v7(),
            &AppendOpts {
                kind: kind.to_owned(),
                ..AppendOpts::default()
            },
        )
        .await?;
        Ok(())
    }

    /// `KickChannelMember`.
    pub async fn kick_channel_member(
        &self,
        org: Uuid,
        channel: Uuid,
        caller: Uuid,
        target: Uuid,
        roles: &[String],
    ) -> Result<(), StoreError> {
        retry(|| async move {
            let mut tx = self.begin_org(org).await?;
            require_channel_manager(&mut tx, org, channel, caller, roles).await?;
            if caller == target {
                return Err(StoreError::Forbidden);
            }
            let Some(target_role) = channel_role(&mut tx, channel, target).await? else {
                tx.commit().await?;
                return Ok(()); // not a member: idempotent
            };
            if target_role == ROLE_OWNER {
                return Err(StoreError::LastOwner);
            }
            if target_role == ROLE_ADMIN {
                require_owner_or_org_admin(&mut tx, channel, caller, roles).await?;
            }
            let removed = sqlx::query("DELETE FROM channel_members WHERE channel_id = $1 AND user_id = $2")
                .bind(channel)
                .bind(target)
                .execute(tx.conn())
                .await?
                .rows_affected();
            if removed == 0 {
                tx.commit().await?;
                return Ok(());
            }
            sqlx::query("INSERT INTO channel_member_history (channel_id, org_id, user_id, reason) VALUES ($1, $2, $3, 'kicked')")
                .bind(channel)
                .bind(org)
                .bind(target)
                .execute(tx.conn())
                .await?;
            self.append_membership_notice(&mut tx, org, channel, caller, target).await?;
            emit(&mut tx, TYPE_CHANNEL_MEMBER_REMOVED, org, channel, target, caller).await?;
            tx.commit().await?;
            Ok(())
        })
        .await
    }

    /// `SetChannelMemberRole`: owner (or `org_admin`) only; granting `owner` demotes the current owner(s) to `admin`.
    pub async fn set_channel_member_role(
        &self,
        org: Uuid,
        channel: Uuid,
        caller: Uuid,
        target: Uuid,
        role: &str,
        roles: &[String],
    ) -> Result<(), StoreError> {
        if role != ROLE_OWNER && role != ROLE_ADMIN && role != ROLE_MEMBER {
            return Err(StoreError::Forbidden);
        }
        retry(|| async move {
            let mut tx = self.begin_org(org).await?;
            require_channel_manager(&mut tx, org, channel, caller, roles).await?;
            require_owner_or_org_admin(&mut tx, channel, caller, roles).await?;
            let Some(target_role) = channel_role(&mut tx, channel, target).await? else {
                return Err(StoreError::Forbidden); // not a member; add them first
            };
            if target_role == ROLE_OWNER && role != ROLE_OWNER {
                return Err(StoreError::LastOwner);
            }
            if role == ROLE_OWNER {
                sqlx::query("UPDATE channel_members SET role = 'admin' WHERE channel_id = $1 AND role = 'owner'")
                    .bind(channel)
                    .execute(tx.conn())
                    .await?;
            }
            sqlx::query("UPDATE channel_members SET role = $3 WHERE channel_id = $1 AND user_id = $2")
                .bind(channel)
                .bind(target)
                .bind(role)
                .execute(tx.conn())
                .await?;
            emit(&mut tx, TYPE_CHANNEL_ROLE_CHANGED, org, channel, target, caller).await?;
            tx.commit().await?;
            Ok(())
        })
        .await
    }

    /// `BlockFromChannel`: bar a person (kicking them if they are a member) so they cannot rejoin or be added.
    pub async fn block_from_channel(
        &self,
        org: Uuid,
        channel: Uuid,
        caller: Uuid,
        target: Uuid,
        reason: &str,
        roles: &[String],
    ) -> Result<(), StoreError> {
        retry(|| async move {
            let mut tx = self.begin_org(org).await?;
            require_channel_manager(&mut tx, org, channel, caller, roles).await?;
            if caller == target {
                return Err(StoreError::Forbidden);
            }
            let target_role = channel_role(&mut tx, channel, target).await?;
            if target_role.as_deref() == Some(ROLE_OWNER) {
                return Err(StoreError::LastOwner);
            }
            if target_role.as_deref() == Some(ROLE_ADMIN) {
                require_owner_or_org_admin(&mut tx, channel, caller, roles).await?;
            }
            sqlx::query(
                "INSERT INTO channel_blocks (channel_id, org_id, user_id, blocked_by, reason) VALUES ($1, $2, $3, $4, $5) \
                 ON CONFLICT (channel_id, user_id) DO UPDATE SET blocked_by = EXCLUDED.blocked_by, reason = EXCLUDED.reason",
            )
            .bind(channel)
            .bind(org)
            .bind(target)
            .bind(caller)
            .bind(reason)
            .execute(tx.conn())
            .await?;
            if target_role.is_some() {
                sqlx::query("DELETE FROM channel_members WHERE channel_id = $1 AND user_id = $2")
                    .bind(channel)
                    .bind(target)
                    .execute(tx.conn())
                    .await?;
                sqlx::query("INSERT INTO channel_member_history (channel_id, org_id, user_id, reason) VALUES ($1, $2, $3, 'kicked')")
                    .bind(channel)
                    .bind(org)
                    .bind(target)
                    .execute(tx.conn())
                    .await?;
                self.append_membership_notice(&mut tx, org, channel, caller, target).await?;
            }
            emit(&mut tx, TYPE_CHANNEL_BLOCKED, org, channel, target, caller).await?;
            tx.commit().await?;
            Ok(())
        })
        .await
    }

    /// `UnblockFromChannel`: idempotent.
    pub async fn unblock_from_channel(
        &self,
        org: Uuid,
        channel: Uuid,
        caller: Uuid,
        target: Uuid,
        roles: &[String],
    ) -> Result<(), StoreError> {
        retry(|| async move {
            let mut tx = self.begin_org(org).await?;
            require_channel_manager(&mut tx, org, channel, caller, roles).await?;
            let removed =
                sqlx::query("DELETE FROM channel_blocks WHERE channel_id = $1 AND user_id = $2")
                    .bind(channel)
                    .bind(target)
                    .execute(tx.conn())
                    .await?
                    .rows_affected();
            if removed > 0 {
                emit(
                    &mut tx,
                    TYPE_CHANNEL_UNBLOCKED,
                    org,
                    channel,
                    target,
                    caller,
                )
                .await?;
            }
            tx.commit().await?;
            Ok(())
        })
        .await
    }

    /// `ChannelRoster`: members (owner, admins, then members by join time) followed by one page of blocked users, each
    /// list paged independently. Visible to members and to `org_admin`.
    pub async fn channel_roster(
        &self,
        org: Uuid,
        channel: Uuid,
        caller: Uuid,
        roles: &[String],
        limit: i64,
        offset: i64,
    ) -> Result<Vec<ChannelMember>, StoreError> {
        let (limit, offset) = (clamp_channel_page(limit), clamp_offset(offset));
        let mut tx = self.begin_org(org).await?;
        if !is_org_admin(roles) {
            require_channel_member(&mut tx, org, channel, caller).await?;
        }
        let rows = sqlx::query(
            "SELECT user_id, role, to_char(joined_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS joined \
               FROM channel_members WHERE channel_id = $1 \
              ORDER BY CASE role WHEN 'owner' THEN 0 WHEN 'admin' THEN 1 ELSE 2 END, joined_at, user_id LIMIT $2 OFFSET $3",
        )
        .bind(channel)
        .bind(limit)
        .bind(offset)
        .fetch_all(tx.conn())
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in &rows {
            out.push(ChannelMember {
                user_id: row.try_get::<Uuid, _>("user_id")?.to_string(),
                role: row.try_get("role")?,
                joined_at: row.try_get("joined")?,
                blocked: false,
            });
        }
        let blocked: Vec<Uuid> = sqlx::query_scalar(
            "SELECT user_id FROM channel_blocks WHERE channel_id = $1 ORDER BY created_at, user_id LIMIT $2 OFFSET $3",
        )
        .bind(channel)
        .bind(limit)
        .bind(offset)
        .fetch_all(tx.conn())
        .await?;
        for user in blocked {
            out.push(ChannelMember {
                user_id: user.to_string(),
                role: ROLE_MEMBER.to_owned(),
                joined_at: String::new(),
                blocked: true,
            });
        }
        tx.commit().await?;
        Ok(out)
    }

    /// `ListMyChannelsPage` (`GET /channels/mine`): the caller's channels by name, optional case-insensitive substring `q`.
    pub async fn list_my_channels_page(
        &self,
        org: Uuid,
        caller: Uuid,
        query: &str,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<ChannelDto>, StoreError> {
        let (limit, offset) = (clamp_channel_page(limit), clamp_offset(offset));
        let mut tx = self.begin_org(org).await?;
        let rows = sqlx::query(
            "WITH page AS (SELECT c.id, c.name, c.is_locked, c.created_by, cm.role FROM channels c \
                             JOIN channel_members cm ON cm.channel_id = c.id AND cm.user_id = $2 \
                            WHERE c.org_id = $1 AND ($3 = '' OR strpos(lower(c.name), lower($3)) > 0) \
                            ORDER BY lower(c.name), c.id LIMIT $4 OFFSET $5) \
             SELECT page.id, page.name, page.is_locked, page.created_by, page.role, \
                    (SELECT count(*) FROM channel_members m WHERE m.channel_id = page.id) AS member_count \
               FROM page ORDER BY lower(page.name), page.id",
        )
        .bind(org)
        .bind(caller)
        .bind(query)
        .bind(limit)
        .bind(offset)
        .fetch_all(tx.conn())
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in &rows {
            out.push(ChannelDto {
                id: row.try_get::<Uuid, _>("id")?.to_string(),
                name: row.try_get("name")?,
                member_count: row.try_get("member_count")?,
                last_message: None,
                last_message_at: None,
                last_message_sender: String::new(),
                last_message_sender_id: String::new(),
                cleared: false,
                unread: 0,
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reason_is_cut_on_a_char_boundary() {
        assert_eq!(truncate_reason("short"), "short");
        let long = "é".repeat(200); // 400 bytes
        let cut = truncate_reason(&long);
        assert!(cut.len() <= 280 && cut.chars().all(|c| c == 'é'));
    }

    #[test]
    fn roster_entry_json_keeps_empty_joined_at_for_blocked() {
        let blocked = ChannelMember {
            user_id: "u".into(),
            role: "member".into(),
            joined_at: String::new(),
            blocked: true,
        };
        assert_eq!(
            serde_json::to_string(&blocked).unwrap(),
            r#"{"userId":"u","role":"member","joinedAt":"","blocked":true}"#
        );
    }

    #[test]
    fn org_admin_claim() {
        assert!(is_org_admin(&["x".into(), "org_admin".into()]));
        assert!(!is_org_admin(&[]));
    }
}
