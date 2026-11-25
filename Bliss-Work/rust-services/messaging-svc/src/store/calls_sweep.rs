//! Calls, slice (c): the store side of the two sweepers (`store/calls_lifecycle.go`, `calls_adhoc.go` `ExpireEmptyConferences`) and
//! the SFU callbacks `MarkJoinedFromSFU` / `MarkLeftFromSFU`. Every sweep runs under the SYSTEM scope (cross-org by design),
//! claims its rows `FOR UPDATE SKIP LOCKED` (so every replica can run the timers) and ends each call inside the same transaction.
//!
//! `ClaimEndingSoonCalls` / `ReleaseEndingWarning` back the `call.ending_soon` notice (migration 0048, `calls.ending_warned_for`).
//!
//! NOT ported: `TopUpDueSeries` (the series top-up that runs first in the 30 s sweep; it belongs to the meeting-series slice).
//!
//! STATUS: written without a compiler; never compiled or executed.

use sqlx::Row;
use uuid::Uuid;

use super::Store;
use super::calls::{CALL_DIRECT, CallDto, adhoc_conference_sql, adhoc_direct_sql, call_ids};
use super::calls_write::{DIRECT_RING_TIMEOUT_SECONDS, end_call_in_system};
use crate::apierror::StoreError;

pub const OVERDUE_SWEEP_LIMIT: i64 = 50;
pub const DUE_SWEEP_LIMIT: i64 = 50;
pub const RING_EXPIRY_SWEEP_LIMIT: i64 = 50;
/// `HostGracePeriod` / `AbandonedCallAfter` / `ConferenceEmptyGracePeriod`, in seconds.
pub const HOST_GRACE_PERIOD_SECONDS: i32 = 10;
pub const ABANDONED_CALL_AFTER_SECONDS: i32 = 12 * 3600;
pub const CONFERENCE_EMPTY_GRACE_PERIOD_SECONDS: i32 = 10;
/// `EndingWarnWindow` (10 minutes), in seconds: how long before a call's scheduled end its participants are told.
pub const ENDING_WARN_WINDOW_SECONDS: f64 = 600.0;

/// `ActivatedCall`.
#[derive(Debug, Clone)]
pub struct ActivatedCall {
    pub call: CallDto,
    pub rung: Vec<Uuid>,
}

/// `ExpiredRing`.
#[derive(Debug, Clone)]
pub struct ExpiredRing {
    pub call_id: Uuid,
    pub inviter: Option<Uuid>,
    pub invitee: Uuid,
    pub ended: Option<CallDto>,
}

impl Store {
    /// Claim `ids` (already `FOR UPDATE SKIP LOCKED`) and end each; the calls that were still open come back.
    async fn end_claimed(
        &self,
        tx: &mut bliss_db::Tx,
        ids: Vec<Uuid>,
    ) -> Result<Vec<CallDto>, StoreError> {
        let mut ended = Vec::new();
        for id in ids {
            if let Some(call) = end_call_in_system(self, tx, id).await? {
                ended.push(call);
            }
        }
        Ok(ended)
    }

    /// `ExpireOverdueCalls`: SCHEDULED/LIVE calls whose `ends_at` has passed.
    pub async fn expire_overdue_calls(&self, limit: i64) -> Result<Vec<CallDto>, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let ids = call_ids(
            &mut tx,
            sqlx::query(
                "SELECT id FROM calls WHERE ends_at IS NOT NULL AND ends_at <= now() AND status IN ('SCHEDULED', 'LIVE') \
                  ORDER BY ends_at LIMIT $1 FOR UPDATE SKIP LOCKED",
            )
            .bind(limit),
        )
        .await?;
        let ended = self.end_claimed(&mut tx, ids).await?;
        tx.commit().await?;
        Ok(ended)
    }

    /// `ClaimEndingSoonCalls`: the LIVE calls whose scheduled end is now inside `window_seconds` and that have not been warned
    /// for THAT end time, each marked warned (`ending_warned_for = ends_at`) in the same transaction. Safe on every replica
    /// (`FOR UPDATE SKIP LOCKED`; a claimed row no longer matches `ending_warned_for IS DISTINCT FROM ends_at`), so it returns
    /// each end time once; a moved end time differs again and is warned again only if it is inside the window for the NEW end.
    /// A call that is not LIVE, has no end or is already past it is never returned.
    pub async fn claim_ending_soon_calls(
        &self,
        window_seconds: f64,
        limit: i64,
    ) -> Result<Vec<CallDto>, StoreError> {
        let limit = if limit <= 0 {
            OVERDUE_SWEEP_LIMIT
        } else {
            limit
        };
        let mut tx = self.begin_bypass().await?;
        let ids = call_ids(
            &mut tx,
            sqlx::query(
                "SELECT id FROM calls \
                  WHERE status = 'LIVE' \
                    AND ends_at IS NOT NULL \
                    AND ends_at > now() \
                    AND ends_at <= now() + make_interval(secs => $1) \
                    AND ending_warned_for IS DISTINCT FROM ends_at \
                  ORDER BY ends_at \
                  LIMIT $2 \
                  FOR UPDATE SKIP LOCKED",
            )
            .bind(window_seconds)
            .bind(limit),
        )
        .await?;
        let mut claimed = Vec::with_capacity(ids.len());
        for id in ids {
            sqlx::query("UPDATE calls SET ending_warned_for = ends_at WHERE id = $1")
                .bind(id)
                .execute(tx.conn())
                .await?;
            // `getCallTx`: a row we hold the lock on cannot vanish; an empty read is the same ErrForbidden Go returns.
            let call = self
                .calls_by_ids(&mut tx, &[id])
                .await?
                .into_iter()
                .next()
                .ok_or(StoreError::Forbidden)?;
            claimed.push(call);
        }
        tx.commit().await?;
        Ok(claimed)
    }

    /// `ReleaseEndingWarning`: un-claim a call whose notice could not be emitted so the next sweep retries it (only while
    /// `ending_warned_for` is still the end time that was claimed).
    pub async fn release_ending_warning(&self, call: Uuid) -> Result<(), StoreError> {
        let mut tx = self.begin_bypass().await?;
        sqlx::query(
            "UPDATE calls SET ending_warned_for = NULL WHERE id = $1 AND ending_warned_for = ends_at",
        )
        .bind(call)
        .execute(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// `ExpireHostlessCalls`: a LIVE call whose host joined and has been gone longer than `grace_seconds` (a conference outlives
    /// its host while anyone else is in it); a 1:1's other half is also "the host" for this purpose.
    pub async fn expire_hostless_calls(
        &self,
        grace_seconds: i32,
        limit: i64,
    ) -> Result<Vec<CallDto>, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let conference = adhoc_conference_sql("c");
        let direct = adhoc_direct_sql("c");
        let sql = format!(
            "SELECT c.id FROM calls c WHERE c.status = 'LIVE' AND (( \
                EXISTS (SELECT 1 FROM call_participants p WHERE p.call_id = c.id AND p.role = 'HOST' AND p.joined_at IS NOT NULL) \
                AND NOT EXISTS (SELECT 1 FROM call_participants p WHERE p.call_id = c.id AND p.role = 'HOST' \
                                AND (p.left_at IS NULL OR p.left_at > now() - make_interval(secs => $1::int))) \
                AND NOT ({conference} AND EXISTS (SELECT 1 FROM call_participants p WHERE p.call_id = c.id AND p.role <> 'HOST' \
                                                  AND p.joined_at IS NOT NULL AND p.left_at IS NULL)) \
             ) OR ( \
                {direct} AND NOT {conference} AND EXISTS (SELECT 1 FROM call_participants p WHERE p.call_id = c.id AND p.role <> 'HOST' \
                                                          AND p.joined_at IS NOT NULL AND p.left_at <= now() - make_interval(secs => $1::int)) \
             )) ORDER BY c.id LIMIT $2 FOR UPDATE SKIP LOCKED"
        );
        let ids = call_ids(&mut tx, sqlx::query(&sql).bind(grace_seconds).bind(limit)).await?;
        let ended = self.end_claimed(&mut tx, ids).await?;
        tx.commit().await?;
        Ok(ended)
    }

    /// `ExpireAbandonedCalls`: an ended-looking call nobody closed, or an open-ended LIVE call empty for longer than `idle_seconds`.
    pub async fn expire_abandoned_calls(
        &self,
        idle_seconds: i32,
        limit: i64,
    ) -> Result<Vec<CallDto>, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let ids = call_ids(
            &mut tx,
            sqlx::query(
                "SELECT c.id FROM calls c WHERE c.status IN ('SCHEDULED', 'LIVE') AND (c.ended_at IS NOT NULL OR ( \
                    c.status = 'LIVE' AND c.ends_at IS NULL \
                    AND NOT EXISTS (SELECT 1 FROM call_participants p WHERE p.call_id = c.id AND p.joined_at IS NOT NULL AND p.left_at IS NULL) \
                    AND GREATEST(c.started_at, c.scheduled_at, c.created_at, \
                                 (SELECT max(GREATEST(p.joined_at, p.left_at)) FROM call_participants p WHERE p.call_id = c.id)) \
                        < now() - make_interval(secs => $1::int))) \
                  ORDER BY c.id LIMIT $2 FOR UPDATE OF c SKIP LOCKED",
            )
            .bind(idle_seconds)
            .bind(limit),
        )
        .await?;
        let ended = self.end_claimed(&mut tx, ids).await?;
        tx.commit().await?;
        Ok(ended)
    }

    /// `ExpireEmptyConferences`: an ad-hoc conference everyone has left for longer than the grace period.
    pub async fn expire_empty_conferences(
        &self,
        grace_seconds: i32,
        limit: i64,
    ) -> Result<Vec<CallDto>, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let conference = adhoc_conference_sql("c");
        let sql = format!(
            "SELECT c.id FROM calls c WHERE c.status = 'LIVE' AND {conference} \
               AND EXISTS (SELECT 1 FROM call_participants p WHERE p.call_id = c.id AND p.joined_at IS NOT NULL) \
               AND NOT EXISTS (SELECT 1 FROM call_participants p WHERE p.call_id = c.id AND p.joined_at IS NOT NULL AND p.left_at IS NULL) \
               AND (SELECT max(p.left_at) FROM call_participants p WHERE p.call_id = c.id AND p.joined_at IS NOT NULL) \
                   < now() - make_interval(secs => $1::int) \
             ORDER BY c.id LIMIT $2 FOR UPDATE SKIP LOCKED"
        );
        let ids = call_ids(&mut tx, sqlx::query(&sql).bind(grace_seconds).bind(limit)).await?;
        let ended = self.end_claimed(&mut tx, ids).await?;
        tx.commit().await?;
        Ok(ended)
    }

    /// `ActivateDueCalls`: SCHEDULED calls whose start time has come become LIVE; the lobby is cleared and the invitees ring.
    pub async fn activate_due_calls(&self, limit: i64) -> Result<Vec<ActivatedCall>, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let ids = call_ids(
            &mut tx,
            sqlx::query(
                "SELECT id FROM calls WHERE status = 'SCHEDULED' AND scheduled_at IS NOT NULL AND scheduled_at <= now() \
                  ORDER BY scheduled_at LIMIT $1 FOR UPDATE SKIP LOCKED",
            )
            .bind(limit),
        )
        .await?;
        let mut started = Vec::new();
        for id in ids {
            // `activateCallRowTx` with no `started_by` (the clock started it)
            let activated = sqlx::query("UPDATE calls SET status = 'LIVE', started_at = COALESCE(started_at, now()), started_by = NULL WHERE id = $1 AND status = 'SCHEDULED'")
                .bind(id)
                .execute(tx.conn())
                .await?
                .rows_affected();
            if activated == 0 {
                continue;
            }
            sqlx::query("UPDATE call_participants SET waiting_since = NULL WHERE call_id = $1 AND waiting_since IS NOT NULL").bind(id).execute(tx.conn()).await?;
            let rung = call_ids(
                &mut tx,
                sqlx::query(
                    "UPDATE call_participants SET ring_expires_at = now() + make_interval(secs => $2::int) \
                      WHERE call_id = $1 AND role <> 'HOST' AND joined_at IS NULL AND left_at IS NULL AND declined_at IS NULL AND missed_at IS NULL \
                  RETURNING user_id",
                )
                .bind(id)
                .bind(DIRECT_RING_TIMEOUT_SECONDS),
            )
            .await?;
            if let Some(call) = self.calls_by_ids(&mut tx, &[id]).await?.into_iter().next() {
                started.push(ActivatedCall { call, rung });
            }
        }
        tx.commit().await?;
        Ok(started)
    }

    /// `ExpireRingingInvitations`: unanswered rings become `missed_at`; the only unanswered ring of a 1:1 ends the call.
    pub async fn expire_ringing_invitations(
        &self,
        limit: i64,
    ) -> Result<Vec<ExpiredRing>, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let claims = sqlx::query(
            "SELECT cp.call_id, cp.user_id, cp.invited_by, c.kind FROM call_participants cp JOIN calls c ON c.id = cp.call_id \
              WHERE c.status = 'LIVE' AND cp.ring_expires_at IS NOT NULL AND cp.ring_expires_at <= now() \
                AND cp.joined_at IS NULL AND cp.left_at IS NULL AND cp.declined_at IS NULL \
              ORDER BY cp.call_id, cp.user_id LIMIT $1 FOR UPDATE OF cp SKIP LOCKED",
        )
        .bind(limit)
        .fetch_all(tx.conn())
        .await?;
        let mut out = Vec::new();
        for claim in claims {
            let call_id: Uuid = claim.try_get("call_id")?;
            let user: Uuid = claim.try_get("user_id")?;
            let inviter: Option<Uuid> = claim.try_get("invited_by")?;
            let kind: String = claim.try_get("kind")?;
            let missed = sqlx::query(
                "UPDATE call_participants SET missed_at = now(), ring_expires_at = NULL \
                  WHERE call_id = $1 AND user_id = $2 AND joined_at IS NULL AND left_at IS NULL AND declined_at IS NULL AND missed_at IS NULL",
            )
            .bind(call_id)
            .bind(user)
            .execute(tx.conn())
            .await?
            .rows_affected();
            if missed == 0 {
                continue; // answered, declined or resolved since the claim
            }
            let mut ring = ExpiredRing {
                call_id,
                inviter,
                invitee: user,
                ended: None,
            };
            if kind == CALL_DIRECT {
                let others_joined: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM call_participants WHERE call_id = $1 AND user_id <> $2 AND role <> 'HOST' AND joined_at IS NOT NULL)",
                )
                .bind(call_id)
                .bind(user)
                .fetch_one(tx.conn())
                .await?;
                if !others_joined {
                    ring.ended = end_call_in_system(self, &mut tx, call_id).await?;
                    if ring.ended.is_some() {
                        // The other rings of the ended call stop with it.
                        sqlx::query(
                            "UPDATE call_participants SET ring_expires_at = NULL WHERE call_id = $1 AND user_id <> $2 \
                               AND joined_at IS NULL AND left_at IS NULL AND declined_at IS NULL AND missed_at IS NULL",
                        )
                        .bind(call_id)
                        .bind(user)
                        .execute(tx.conn())
                        .await?;
                    }
                }
            }
            out.push(ring);
        }
        tx.commit().await?;
        Ok(out)
    }

    /// `MarkJoinedFromSFU`: record the SFU session id of a connection (SFU webhook).
    pub async fn mark_joined_from_sfu(
        &self,
        call: Uuid,
        user: Uuid,
        session: &str,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_bypass().await?;
        let found = sqlx::query("SELECT cp.session_id, c.kind FROM call_participants cp JOIN calls c ON c.id = cp.call_id WHERE cp.call_id = $1 AND cp.user_id = $2")
            .bind(call)
            .bind(user)
            .fetch_optional(tx.conn())
            .await?;
        let Some(found) = found else { return Ok(()) };
        let old: Option<String> = found.try_get("session_id")?;
        let kind: String = found.try_get("kind")?;
        sqlx::query(
            "UPDATE call_participants SET session_id = $3 WHERE call_id = $1 AND user_id = $2",
        )
        .bind(call)
        .bind(user)
        .bind(session)
        .execute(tx.conn())
        .await?;
        tx.commit().await?;
        if old.as_deref() != Some(session) {
            metrics::counter!("messaging_call_connected_total", "call_type" => super::calls::call_type_for(&kind)).increment(1);
        }
        Ok(())
    }

    /// `MarkLeftFromSFU`: `(recorded, was_sharing)`. A stale session id (the user already reconnected elsewhere) records nothing.
    pub async fn mark_left_from_sfu(
        &self,
        call: Uuid,
        user: Uuid,
        session: &str,
    ) -> Result<(bool, bool), StoreError> {
        let mut tx = self.begin_bypass().await?;
        let kind: Option<String> = sqlx::query_scalar("SELECT kind FROM calls WHERE id = $1")
            .bind(call)
            .fetch_optional(tx.conn())
            .await?;
        let Some(kind) = kind else {
            return Ok((false, false));
        };
        let affected = sqlx::query(
            "UPDATE call_participants SET left_at = now(), waiting_since = NULL \
              WHERE call_id = $1 AND user_id = $2 AND left_at IS NULL AND (session_id IS NULL OR $3 = '' OR session_id = $3)",
        )
        .bind(call)
        .bind(user)
        .bind(session)
        .execute(tx.conn())
        .await?
        .rows_affected();
        if affected == 0 {
            return Ok((false, false));
        }
        let was_sharing = sqlx::query("UPDATE call_screenshares SET stopped_at = now() WHERE call_id = $1 AND stopped_at IS NULL AND user_id = $2")
            .bind(call)
            .bind(user)
            .execute(tx.conn())
            .await?
            .rows_affected()
            > 0;
        tx.commit().await?;
        metrics::counter!("messaging_call_dropped_total", "call_type" => super::calls::call_type_for(&kind)).increment(1);
        Ok((true, was_sharing))
    }
}
