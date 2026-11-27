//! Calls, slice (b) remainder: invite links and join-by-link (`store/calls.go` `CreateInvite`, `RedeemInvite`, `RevokeInvite`) and the
//! ad-hoc CONFERENCE call (`store/calls_adhoc.go` `CreateConferenceCall`).
//!
//! Invite tokens: 32 random bytes, base64url (43 characters), only their SHA-256 is stored. Randomness comes from two v4 UUIDs
//! (OS entropy through the `uuid` crate; 244 random bits), because no `rand`/`getrandom` dependency is listed for this service.
//! Redeeming runs under the SYSTEM scope (the joiner may belong to another organization, which RLS would hide), as Go's `withBypass`.
//!
//! STATUS: written without a compiler; never compiled or executed.

use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::Row;
use uuid::Uuid;

use super::calls::{
    CALL_CANCELLED, CALL_DIRECT, CALL_ENDED, CALL_MEETING, CallDto, ROLE_HOST, ts_sql,
};
use super::calls_write::{
    DIRECT_RING_TIMEOUT_SECONDS, MAX_ADHOC_CALL_PARTICIPANTS, get_call_row,
    participant_block_conflict,
};
use super::star_history::base64url_encode;
use super::users::require_same_org_user;
use super::{Store, ordered_pair};
use crate::apierror::{CallFailure, StoreError};

/// `CallInviteDTO`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CallInviteDto {
    pub id: String,
    #[serde(rename = "callId")]
    pub call_id: String,
    pub token: String,
    #[serde(rename = "expiresAt")]
    pub expires_at: String,
    #[serde(rename = "maxUses", skip_serializing_if = "Option::is_none")]
    pub max_uses: Option<i32>,
}

/// `hashToken`.
pub fn hash_token(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

fn new_invite_token() -> String {
    let mut raw = Vec::with_capacity(32);
    raw.extend_from_slice(Uuid::new_v4().as_bytes());
    raw.extend_from_slice(Uuid::new_v4().as_bytes());
    base64url_encode(&raw)
}

impl Store {
    /// `CreateInvite`: only the HOST of an open MEETING of the caller's org.
    pub async fn create_invite(
        &self,
        org: Uuid,
        caller: Uuid,
        call: Uuid,
        ttl_seconds: i64,
        max_uses: Option<i32>,
    ) -> Result<CallInviteDto, StoreError> {
        let mut tx = self.begin_caller(org, caller).await?;
        let row = get_call_row(&mut tx, call).await?;
        if row.kind != CALL_MEETING {
            return Err(StoreError::Call(CallFailure::NoInviteForKind));
        }
        if row.status == CALL_ENDED || row.status == CALL_CANCELLED {
            return Err(StoreError::Call(CallFailure::Ended));
        }
        if row.org != org {
            return Err(StoreError::Forbidden);
        }
        let role: Option<String> = sqlx::query_scalar(
            "SELECT role FROM call_participants WHERE call_id = $1 AND user_id = $2",
        )
        .bind(call)
        .bind(caller)
        .fetch_optional(tx.conn())
        .await?;
        if role.as_deref() != Some(ROLE_HOST) {
            return Err(StoreError::Forbidden);
        }
        let token = new_invite_token();
        let id = Uuid::now_v7();
        let expires: String = sqlx::query_scalar(&format!(
            "INSERT INTO call_invites (id, call_id, org_id, token_hash, created_by, expires_at, max_uses) \
             VALUES ($1, $2, $3, $4, $5, now() + make_interval(secs => $6::float8), $7) RETURNING {}",
            ts_sql("expires_at")
        ))
        .bind(id)
        .bind(call)
        .bind(row.org)
        .bind(hash_token(&token))
        .bind(caller)
        .bind(ttl_seconds as f64)
        .bind(max_uses)
        .fetch_one(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(CallInviteDto {
            id: id.to_string(),
            call_id: call.to_string(),
            token,
            expires_at: expires,
            max_uses,
        })
    }

    /// `RedeemInvite`: seat the joiner on the meeting the token names; a first-time seat consumes one use.
    pub async fn redeem_invite(
        &self,
        joiner_org: Uuid,
        joiner: Uuid,
        token: &str,
    ) -> Result<CallDto, StoreError> {
        if token.is_empty() {
            return Err(StoreError::Call(CallFailure::InviteInvalid));
        }
        let mut tx = self.begin_bypass().await?;
        let hash = hash_token(token);
        let invite = sqlx::query(
            "SELECT id, call_id, token_hash, (expires_at < now()) AS expired, max_uses, uses, (revoked_at IS NOT NULL) AS revoked \
               FROM call_invites WHERE token_hash = $1 FOR UPDATE",
        )
        .bind(&hash)
        .fetch_optional(tx.conn())
        .await?;
        let Some(invite) = invite else {
            return Err(StoreError::Call(CallFailure::InviteInvalid));
        };
        let stored: Vec<u8> = invite.try_get("token_hash")?;
        let (expired, revoked): (bool, bool) =
            (invite.try_get("expired")?, invite.try_get("revoked")?);
        let (max_uses, uses): (Option<i32>, i32) =
            (invite.try_get("max_uses")?, invite.try_get("uses")?);
        // `subtle.ConstantTimeCompare`: the lookup is by hash, so a mismatch is impossible; kept as the Go belt-and-braces check.
        let equal = stored.len() == hash.len()
            && stored
                .iter()
                .zip(&hash)
                .fold(0u8, |acc, (a, b)| acc | (a ^ b))
                == 0;
        if !equal || revoked || expired || max_uses.is_some_and(|max| uses >= max) {
            return Err(StoreError::Call(CallFailure::InviteInvalid));
        }
        let invite_id: Uuid = invite.try_get("id")?;
        let call: Uuid = invite.try_get("call_id")?;
        let row = get_call_row(&mut tx, call).await?;
        if row.kind != CALL_MEETING {
            return Err(StoreError::Call(CallFailure::InviteInvalid));
        }
        if row.status == CALL_ENDED || row.status == CALL_CANCELLED {
            return Err(StoreError::Call(CallFailure::Ended));
        }
        if participant_block_conflict(&mut tx, row.org, call, joiner).await? {
            return Err(StoreError::Forbidden);
        }
        let inserted: bool = sqlx::query_scalar(
            "INSERT INTO call_participants (call_id, user_id, org_id, role, via_invite) VALUES ($1, $2, $3, 'PARTICIPANT', $4) \
             ON CONFLICT (call_id, user_id) DO UPDATE SET left_at = NULL, sfu_missing_since = NULL RETURNING (xmax = 0)",
        )
        .bind(call)
        .bind(joiner)
        .bind(joiner_org)
        .bind(invite_id)
        .fetch_one(tx.conn())
        .await?;
        if inserted {
            sqlx::query("UPDATE call_invites SET uses = uses + 1 WHERE id = $1")
                .bind(invite_id)
                .execute(tx.conn())
                .await?;
        }
        let dto = self
            .calls_by_ids(&mut tx, &[call])
            .await?
            .into_iter()
            .next()
            .ok_or(StoreError::Forbidden)?;
        tx.commit().await?;
        Ok(dto)
    }

    /// `RevokeInvite`: only the HOST; revoking an unknown or already revoked invite is a silent no-op.
    pub async fn revoke_invite(
        &self,
        org: Uuid,
        caller: Uuid,
        call: Uuid,
        invite: Uuid,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_caller(org, caller).await?;
        let role: Option<String> = sqlx::query_scalar(
            "SELECT role FROM call_participants WHERE call_id = $1 AND user_id = $2",
        )
        .bind(call)
        .bind(caller)
        .fetch_optional(tx.conn())
        .await?;
        if role.as_deref() != Some(ROLE_HOST) {
            return Err(StoreError::Forbidden);
        }
        sqlx::query("UPDATE call_invites SET revoked_at = now() WHERE id = $1 AND call_id = $2 AND revoked_at IS NULL")
            .bind(invite)
            .bind(call)
            .execute(tx.conn())
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// `CreateConferenceCall`: a LIVE ad-hoc call with the caller as HOST and every peer ringing for 30 s.
    pub async fn create_conference_call(
        &self,
        org: Uuid,
        caller: Uuid,
        peers: &[Uuid],
        title: &str,
        media: &str,
    ) -> Result<CallDto, StoreError> {
        let mut seen = std::collections::HashSet::new();
        for peer in peers {
            if *peer == caller {
                return Err(StoreError::Call(CallFailure::SelfCall));
            }
            if !seen.insert(*peer) {
                return Err(StoreError::Forbidden);
            }
        }
        if peers.is_empty() {
            return Err(StoreError::Forbidden);
        }
        if peers.len() as i64 + 1 > MAX_ADHOC_CALL_PARTICIPANTS {
            return Err(StoreError::Call(CallFailure::Full));
        }
        let mut tx = self.begin_caller(org, caller).await?;
        for peer in peers {
            require_same_org_user(&mut tx, org, *peer).await?;
        }
        // `blockedAgainstAnyTx` for every member against everyone after them
        let mut everyone = vec![caller];
        everyone.extend_from_slice(peers);
        for (index, user) in everyone[..everyone.len() - 1].iter().enumerate() {
            let (mut lows, mut highs) = (Vec::new(), Vec::new());
            for other in &everyone[index + 1..] {
                let (low, high) = ordered_pair(*user, *other);
                lows.push(low);
                highs.push(high);
            }
            let blocked: bool = sqlx::query_scalar(
                "SELECT COALESCE(bool_or(cm.blocked), false) FROM unnest($2::uuid[], $3::uuid[]) AS pairs(user_low, user_high) \
                   JOIN conversations c ON c.org_id = $1 AND c.user_low = pairs.user_low AND c.user_high = pairs.user_high \
                   JOIN conversation_members cm ON cm.conversation_id = c.id",
            )
            .bind(org)
            .bind(&lows)
            .bind(&highs)
            .fetch_one(tx.conn())
            .await?;
            if blocked {
                return Err(StoreError::Forbidden);
            }
        }
        let id = Uuid::now_v7();
        sqlx::query("INSERT INTO calls (id, org_id, kind, title, media, created_by, started_at, status) VALUES ($1, $2, $3, $4, $5, $6, now(), 'LIVE')")
            .bind(id)
            .bind(org)
            .bind(CALL_DIRECT)
            .bind(title)
            .bind(media)
            .bind(caller)
            .execute(tx.conn())
            .await?;
        sqlx::query("INSERT INTO call_participants (call_id, user_id, org_id, role, invited_by) VALUES ($1, $2, $3, 'HOST', $2)")
            .bind(id)
            .bind(caller)
            .bind(org)
            .execute(tx.conn())
            .await?;
        sqlx::query(
            "INSERT INTO call_participants (call_id, user_id, org_id, role, invited_by, ring_expires_at) \
             SELECT $1, u, $2, 'PARTICIPANT', $3, now() + make_interval(secs => $5::int) FROM unnest($4::uuid[]) AS u",
        )
        .bind(id)
        .bind(org)
        .bind(caller)
        .bind(peers)
        .bind(DIRECT_RING_TIMEOUT_SECONDS)
        .execute(tx.conn())
        .await?;
        tx.commit().await?;
        self.get_call(org, caller, id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_43_url_safe_characters_and_hash_to_32_bytes() {
        let token = new_invite_token();
        assert_eq!(token.len(), 43);
        assert!(
            token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        );
        assert_ne!(token, new_invite_token());
        assert_eq!(hash_token(&token).len(), 32);
        assert_eq!(hash_token("a"), hash_token("a"));
    }
}
