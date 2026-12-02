//! Calls, slice (c): the store side of the two sweepers (`store/calls_lifecycle.go`, `calls_lifecycle.go` `ExpireEmptyCalls`) and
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
use super::calls::{
    CALL_DIRECT, CALL_LIVE, CallDto, adhoc_conference_sql, adhoc_direct_sql, call_ids,
};
use super::calls_write::{DIRECT_RING_TIMEOUT_SECONDS, end_call_in_system};
use crate::apierror::StoreError;

pub const OVERDUE_SWEEP_LIMIT: i64 = 50;
pub const DUE_SWEEP_LIMIT: i64 = 50;
pub const RING_EXPIRY_SWEEP_LIMIT: i64 = 50;
/// `HostGracePeriod` / `AbandonedCallAfter`, in seconds. `HOST_GRACE_PERIOD_SECONDS` now governs 1:1 calls ONLY (see
/// `expire_hostless_calls`); every other call kind is closed by `expire_empty_calls` after `MEETING_RECONNECT_GRACE_SECONDS`.
pub const HOST_GRACE_PERIOD_SECONDS: i32 = 10;
pub const ABANDONED_CALL_AFTER_SECONDS: i32 = 12 * 3600;
/// `MeetingReconnectGrace`: how long a group call may have nobody connected before it is ended as empty. Derivation and the timing
/// relationships that must hold are in `docs/architecture/meeting-lifecycle.md` and the Go constant of the same name:
/// SFU dead-client detection (~20 s) + client reconnect window (~45 s) + a token round trip, with margin. Configurable at runtime
/// through `CALL_RECONNECT_GRACE_SECONDS` (`Config::call_reconnect_grace_seconds`).
pub const MEETING_RECONNECT_GRACE_SECONDS: i32 = 90;
/// How far after an SFU join event a recorded departure may be and still be read as the old session's own (webhook delivery jitter
/// between two different clocks), in seconds. Mirrors Go's `presenceResurrectSkew`.
pub const PRESENCE_RESURRECT_SKEW_SECONDS: i32 = 15;

static RECONNECT_GRACE_SECONDS: std::sync::atomic::AtomicI32 =
    std::sync::atomic::AtomicI32::new(MEETING_RECONNECT_GRACE_SECONDS);

/// Applies `CALL_RECONNECT_GRACE_SECONDS`; called once from `main`. Non-positive keeps the default.
pub fn set_reconnect_grace_seconds(seconds: i32) {
    if seconds > 0 {
        RECONNECT_GRACE_SECONDS.store(seconds, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The effective empty-call grace in seconds.
pub fn reconnect_grace_seconds() -> i32 {
    RECONNECT_GRACE_SECONDS.load(std::sync::atomic::Ordering::Relaxed)
}

/// `oneToOneSQL`: an ad-hoc call between exactly two people - the one shape where either side vanishing leaves the other alone.
pub fn one_to_one_sql(alias: &str) -> String {
    format!(
        "({} AND NOT {})",
        adhoc_direct_sql(alias),
        adhoc_conference_sql(alias)
    )
}

/// `RoomFinishedOutcome`: what `end_call_from_sfu` did with a `room_finished`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomFinishedOutcome {
    /// This call moved the row to ENDED; only this outcome means "announce".
    Ended,
    /// The call was not open (usually the room an explicit End just deleted).
    AlreadyOver,
    /// The SFU says the room is empty but the roster still has people connected.
    Present,
    /// Somebody was connected within the reconnect grace; `expire_empty_calls` decides later.
    InGrace,
}

impl RoomFinishedOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ended => "ended",
            Self::AlreadyOver => "already_over",
            Self::Present => "deferred_present",
            Self::InGrace => "deferred_grace",
        }
    }
}
/// `EndingWarnWindow` (10 minutes), in seconds: how long before a call's scheduled end its participants are told.
pub const ENDING_WARN_WINDOW_SECONDS: f64 = 600.0;

/// `ReconcileResult`: what one `reconcile_presence` pass did to one call.
#[derive(Debug, Default, Clone)]
pub struct ReconcileResult {
    /// The call was not LIVE, or another replica held its lock.
    pub skipped: bool,
    /// The call's kind, for metric labels.
    pub kind: String,
    /// Participants found in the SFU whose pending absence was cleared.
    pub confirmed: usize,
    /// Participants whose absence was recorded for the first time.
    pub marked: usize,
    /// Roster rows closed: absent for the whole grace.
    pub closed: Vec<ClosedParticipant>,
}

/// A roster row `reconcile_presence` closed.
#[derive(Debug, Clone)]
pub struct ClosedParticipant {
    pub user: Uuid,
    pub was_sharing: bool,
}

/// Lost-webhook reconciliation kill switch (`CALL_PRESENCE_RECONCILE`, default on): the one rule that closes a participant row on the
/// SFU's say-so.
static PRESENCE_RECONCILE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn set_presence_reconcile(on: bool) {
    PRESENCE_RECONCILE.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub fn presence_reconcile_enabled() -> bool {
    PRESENCE_RECONCILE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Bounds how many calls one reconcile pass asks the SFU about.
pub const RECONCILE_CANDIDATE_LIMIT: i64 = 200;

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

    /// `ExpireHostlessCalls`: a LIVE **1:1** call whose other side has been disconnected longer than `grace_seconds`.
    ///
    /// This used to apply to every call kind: any call whose HOST's row had been closed for more than the grace ended, whoever else
    /// was still in it. With a ten-second grace, plus the twelve-minute token refresh that closed the host's row while they were still
    /// connected (see `mark_joined_from_sfu_at`), meetings ended under their participants. A group call now outlives its host exactly as
    /// an ad-hoc conference always has and is closed by `expire_empty_calls`, an explicit End/Leave, or its scheduled end.
    pub async fn expire_hostless_calls(
        &self,
        grace_seconds: i32,
        limit: i64,
    ) -> Result<Vec<CallDto>, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let one_to_one = one_to_one_sql("c");
        let sql = format!(
            "SELECT c.id FROM calls c WHERE c.status = 'LIVE' AND {one_to_one} AND (( \
                EXISTS (SELECT 1 FROM call_participants p WHERE p.call_id = c.id AND p.role = 'HOST' AND p.joined_at IS NOT NULL) \
                AND NOT EXISTS (SELECT 1 FROM call_participants p WHERE p.call_id = c.id AND p.role = 'HOST' \
                                AND (p.left_at IS NULL OR p.left_at > now() - make_interval(secs => $1::int))) \
             ) OR ( \
                EXISTS (SELECT 1 FROM call_participants p WHERE p.call_id = c.id AND p.role <> 'HOST' \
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

    /// `ExpireEmptyCalls`: a LIVE group call (anything but a 1:1) that somebody joined at some point and that has had nobody
    /// connected for longer than `grace_seconds`, measured from the LATEST departure. The legitimate "empty meeting" expiry, and the
    /// backstop for `room_finished`, which no longer ends a group call by itself (see `end_call_from_sfu`).
    pub async fn expire_empty_calls(
        &self,
        grace_seconds: i32,
        limit: i64,
    ) -> Result<Vec<CallDto>, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let one_to_one = one_to_one_sql("c");
        let sql = format!(
            "SELECT c.id FROM calls c WHERE c.status = 'LIVE' AND NOT {one_to_one} \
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

    /// `ReconcileCandidates`: LIVE calls with at least one participant the roster counts as connected AND the SFU has confirmed at some
    /// point - the only calls whose roster the SFU can contradict. (A row with no `session_id` was never seen by the SFU: a token minted
    /// and unused, or a call that does not run on the SFU at all, like a 1:1; the SFU's silence about it means nothing.)
    pub async fn reconcile_candidates(&self, limit: i64) -> Result<Vec<Uuid>, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let ids = call_ids(
            &mut tx,
            sqlx::query(
                "SELECT c.id FROM calls c WHERE c.status = 'LIVE' \
                   AND EXISTS (SELECT 1 FROM call_participants p WHERE p.call_id = c.id AND p.joined_at IS NOT NULL \
                               AND p.left_at IS NULL AND p.session_id IS NOT NULL) \
                 ORDER BY c.id LIMIT $1",
            )
            .bind(limit),
        )
        .await?;
        tx.commit().await?;
        Ok(ids)
    }

    /// `ReconcilePresence`: compare one call's roster with the identities the SFU reports connected in its room.
    ///
    /// Lost-webhook reconciliation. A departure normally arrives as the SFU's `participant_left` webhook; when it is LOST the roster row
    /// stays "connected" for ever (a phantom) and the call can never be seen as empty. The SFU is consulted as EVIDENCE; the database
    /// stays the only place presence is decided, and every change is one transaction under a row lock. Rules (identical to Go):
    ///
    /// 1. Never act on an unknown: the caller does not call this unless the SFU answered with recognized states.
    /// 2. Never act on one observation: the first absence only records `sfu_missing_since`; a row is closed only when that marker is
    ///    older than at least 90 seconds AND this pass's fresh listing still does not show them. Every join path (token request, new SFU
    ///    session, a pass that finds them present) clears the marker.
    /// 3. Only rows the SFU has confirmed once (`session_id` set).
    /// 4. Close the ROW, never the call: whether the call is then empty is `expire_empty_calls`' decision, a further grace later.
    /// 5. Idempotent and replica-safe: the call row is taken `FOR UPDATE SKIP LOCKED` and every UPDATE re-checks the state it was
    ///    decided on.
    ///
    /// It never re-opens a row the SFU lists but the roster has closed: a leave request closes the row slightly BEFORE the client drops
    /// its SFU connection, so a snapshot in that window would resurrect someone who just left.
    pub async fn reconcile_presence(
        &self,
        call: Uuid,
        connected: &std::collections::HashSet<String>,
        grace_seconds: i32,
    ) -> Result<ReconcileResult, StoreError> {
        let grace_seconds = grace_seconds.max(MEETING_RECONNECT_GRACE_SECONDS);
        let mut result = ReconcileResult::default();
        let mut tx = self.begin_bypass().await?;
        let kind: Option<String> = sqlx::query_scalar(
            "SELECT kind FROM calls WHERE id = $1 AND status = 'LIVE' FOR UPDATE SKIP LOCKED",
        )
        .bind(call)
        .fetch_optional(tx.conn())
        .await?;
        let Some(kind) = kind else {
            result.skipped = true;
            return Ok(result);
        };
        result.kind = kind;
        let rows = sqlx::query(
            "SELECT user_id, session_id, sfu_missing_since IS NOT NULL AS marked, \
                    COALESCE(sfu_missing_since <= now() - make_interval(secs => $2::int), false) AS aged \
               FROM call_participants \
              WHERE call_id = $1 AND joined_at IS NOT NULL AND left_at IS NULL AND session_id IS NOT NULL \
              ORDER BY user_id FOR UPDATE",
        )
        .bind(call)
        .bind(grace_seconds)
        .fetch_all(tx.conn())
        .await?;
        for row in rows {
            let user: Uuid = row.try_get("user_id")?;
            let session: String = row.try_get("session_id")?;
            let marked: bool = row.try_get("marked")?;
            let aged: bool = row.try_get("aged")?;
            let in_sfu = connected.contains(&user.to_string().to_ascii_lowercase());
            if in_sfu {
                if marked {
                    sqlx::query("UPDATE call_participants SET sfu_missing_since = NULL WHERE call_id = $1 AND user_id = $2 AND sfu_missing_since IS NOT NULL")
                        .bind(call)
                        .bind(user)
                        .execute(tx.conn())
                        .await?;
                    result.confirmed += 1;
                }
            } else if !marked {
                // First absence: remember when, change nothing else.
                let n = sqlx::query("UPDATE call_participants SET sfu_missing_since = now() WHERE call_id = $1 AND user_id = $2 AND left_at IS NULL AND sfu_missing_since IS NULL")
                    .bind(call)
                    .bind(user)
                    .execute(tx.conn())
                    .await?
                    .rows_affected();
                if n > 0 {
                    result.marked += 1;
                }
            } else if aged {
                // Absent for the whole grace and still absent in this listing. Re-checks everything the decision rested on: still
                // open, same SFU session, marker still there and still old.
                let n = sqlx::query(
                    "UPDATE call_participants SET left_at = now(), waiting_since = NULL, sfu_missing_since = NULL \
                      WHERE call_id = $1 AND user_id = $2 AND left_at IS NULL AND session_id = $3 \
                        AND sfu_missing_since <= now() - make_interval(secs => $4::int)",
                )
                .bind(call)
                .bind(user)
                .bind(&session)
                .bind(grace_seconds)
                .execute(tx.conn())
                .await?
                .rows_affected();
                if n == 0 {
                    continue;
                }
                let was_sharing = sqlx::query("UPDATE call_screenshares SET stopped_at = now() WHERE call_id = $1 AND stopped_at IS NULL AND user_id = $2")
                    .bind(call)
                    .bind(user)
                    .execute(tx.conn())
                    .await?
                    .rows_affected()
                    > 0;
                result.closed.push(ClosedParticipant { user, was_sharing });
            }
        }
        tx.commit().await?;
        if !result.closed.is_empty() {
            metrics::counter!("messaging_meeting_cleanup_operations_total", "rule" => "reconcile", "outcome" => "closed")
                .increment(result.closed.len() as u64);
        }
        Ok(result)
    }

    /// Calls currently LIVE, for the active-meetings gauge.
    pub async fn count_live_calls(&self) -> Result<i64, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM calls WHERE status = 'LIVE'")
            .fetch_one(tx.conn())
            .await?;
        tx.commit().await?;
        Ok(n)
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

    /// `MarkJoinedFromSFU` for a caller with no event time: the join is taken to have just happened (the stricter Go on the
    /// `meeting-reconciliation-review-2026-11-26` branch passes `time.Now()` here). Passing NO time to the `_at` variant
    /// would instead mean "untimed", which that variant refuses to let re-open a closed roster row.
    pub async fn mark_joined_from_sfu(
        &self,
        call: Uuid,
        user: Uuid,
        session: &str,
    ) -> Result<(), StoreError> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs() as i64);
        self.mark_joined_from_sfu_at(call, user, session, Some(now))
            .await
            .map(|_| ())
    }

    /// `MarkJoinedFromSFUAt`: record the SFU session id of a connection and, when it is a NEW connection, restore the participant's
    /// presence (`left_at = NULL`).
    ///
    /// The client deliberately drops and re-forms its SFU connection about every twelve minutes to swap in a fresh room token, and
    /// LiveKit's own full reconnect does the same unprompted: to the SFU that is a `participant_left` for the old session then a
    /// `participant_joined` for a new one. The token request clears `left_at` BEFORE the old session is torn down, so the old
    /// session's departure then closed the row and nothing re-opened it - a connected host looked gone and the hostless sweep ended
    /// the meeting under everyone. `at_unix` (the webhook's `createdAt`, unix seconds) guards against the opposite error: a join
    /// delivered after the genuine departure of that same connection must not revive a participant who is not there, so a departure
    /// recorded more than `PRESENCE_RESURRECT_SKEW_SECONDS` after it is left alone. A duplicate delivery carries the stored sid and is
    /// not "new". Returns whether a closed roster row was re-opened.
    pub async fn mark_joined_from_sfu_at(
        &self,
        call: Uuid,
        user: Uuid,
        session: &str,
        at_unix: Option<i64>,
    ) -> Result<bool, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let found = sqlx::query(
            "SELECT cp.session_id, c.kind, c.status, (cp.left_at IS NOT NULL) AS closed, (cp.joined_at IS NOT NULL) AS joined, \
                    COALESCE($3::float8 IS NOT NULL AND cp.left_at > to_timestamp($3::float8) + make_interval(secs => $4::int), false) AS stale \
               FROM call_participants cp JOIN calls c ON c.id = cp.call_id \
              WHERE cp.call_id = $1 AND cp.user_id = $2 FOR UPDATE OF cp",
        )
        .bind(call)
        .bind(user)
        .bind(at_unix.map(|secs| secs as f64))
        .bind(PRESENCE_RESURRECT_SKEW_SECONDS)
        .fetch_optional(tx.conn())
        .await?;
        let Some(found) = found else { return Ok(false) };
        let old: Option<String> = found.try_get("session_id")?;
        let kind: String = found.try_get("kind")?;
        let status: String = found.try_get("status")?;
        let closed: bool = found.try_get("closed")?;
        let joined: bool = found.try_get("joined")?;
        let stale: bool = found.try_get("stale")?;
        if closed && (at_unix.is_none() || stale) {
            // Do not let an old or untimed join replace the current session
            // after reconciliation (or another leave) closed this roster row.
            tx.rollback().await?;
            return Ok(false);
        }
        sqlx::query(
            "UPDATE call_participants SET session_id = $3 WHERE call_id = $1 AND user_id = $2",
        )
        .bind(call)
        .bind(user)
        .bind(session)
        .execute(tx.conn())
        .await?;
        let is_new_connection = old.as_deref() != Some(session);
        if is_new_connection && status == CALL_LIVE {
            // A new SFU connection is proof the participant is in the room NOW, so any absence the reconciler had begun to count is over.
            sqlx::query("UPDATE call_participants SET sfu_missing_since = NULL WHERE call_id = $1 AND user_id = $2 AND sfu_missing_since IS NOT NULL")
                .bind(call)
                .bind(user)
                .execute(tx.conn())
                .await?;
        }
        let mut restored = false;
        if is_new_connection && closed && joined && status == CALL_LIVE && !stale {
            restored = sqlx::query(
                "UPDATE call_participants SET left_at = NULL, sfu_missing_since = NULL WHERE call_id = $1 AND user_id = $2 AND left_at IS NOT NULL",
            )
            .bind(call)
            .bind(user)
            .execute(tx.conn())
            .await?
            .rows_affected()
                > 0;
        }
        tx.commit().await?;
        let call_type = super::calls::call_type_for(&kind);
        if is_new_connection {
            metrics::counter!("messaging_call_connected_total", "call_type" => call_type)
                .increment(1);
        }
        if restored {
            metrics::counter!("messaging_meeting_reconnections_total", "call_type" => call_type, "reason" => "presence_restored")
                .increment(1);
        }
        Ok(restored)
    }

    /// `EndCallFromSFU`: the SFU tore a room down because nobody is left in it.
    ///
    /// `room_finished` fires a short, fixed time after the LAST connection leaves; it cannot tell "everyone chose to go" from "every
    /// connection dropped at once" (an edge blip, an SFU restart), and the room is recreated by the first rejoin anyway. So a group
    /// call ends here only when the roster agrees nobody is connected AND the last departure is older than `grace_seconds`; otherwise
    /// it is left for `expire_empty_calls`. A 1:1 keeps the old behaviour. Idempotent: a repeat finds the call ended.
    pub async fn end_call_from_sfu(
        &self,
        call: Uuid,
        grace_seconds: i32,
    ) -> Result<(Option<CallDto>, RoomFinishedOutcome), StoreError> {
        let mut tx = self.begin_bypass().await?;
        let one_to_one = one_to_one_sql("c");
        let sql = format!(
            "SELECT c.status, {one_to_one} AS one_to_one, \
                    EXISTS (SELECT 1 FROM call_participants p WHERE p.call_id = c.id AND p.joined_at IS NOT NULL AND p.left_at IS NULL) AS present, \
                    COALESCE((SELECT max(p.left_at) FROM call_participants p WHERE p.call_id = c.id AND p.joined_at IS NOT NULL) \
                             > now() - make_interval(secs => $2::int), false) AS recent_left \
               FROM calls c WHERE c.id = $1 FOR UPDATE"
        );
        let row = sqlx::query(&sql)
            .bind(call)
            .bind(grace_seconds)
            .fetch_optional(tx.conn())
            .await?;
        let Some(row) = row else {
            return Ok((None, RoomFinishedOutcome::AlreadyOver));
        };
        let status: String = row.try_get("status")?;
        let one_to_one: bool = row.try_get("one_to_one")?;
        let present: bool = row.try_get("present")?;
        let recent_left: bool = row.try_get("recent_left")?;
        if status != CALL_LIVE && status != "SCHEDULED" {
            return Ok((None, RoomFinishedOutcome::AlreadyOver));
        }
        if !one_to_one {
            if present {
                return Ok((None, RoomFinishedOutcome::Present));
            }
            if recent_left {
                return Ok((None, RoomFinishedOutcome::InGrace));
            }
        }
        let ended = end_call_in_system(self, &mut tx, call).await?;
        tx.commit().await?;
        let outcome = if ended.is_some() {
            RoomFinishedOutcome::Ended
        } else {
            RoomFinishedOutcome::AlreadyOver
        };
        Ok((ended, outcome))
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
            "UPDATE call_participants SET left_at = now(), waiting_since = NULL, sfu_missing_since = NULL \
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
        metrics::counter!("messaging_meeting_heartbeat_timeouts_total", "call_type" => super::calls::call_type_for(&kind)).increment(1);
        Ok((true, was_sharing))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The timing relationships the lifecycle contract states (docs/architecture/meeting-lifecycle.md), checked AT COMPILE TIME: retuning
    // a constant so the relationships break is a build error, not a test someone might not run.
    const SWEEP_TICK_SECONDS: i32 = 30; // calls_sweeper::CALL_SWEEP_INTERVAL
    // A tick cannot straddle the whole reconnect window.
    const _: () = assert!(MEETING_RECONNECT_GRACE_SECONDS >= 2 * SWEEP_TICK_SECONDS);
    // A group call must outlast SFU dead-client detection (~20 s, measured against real LiveKit) plus the client reconnect window (~45 s).
    const _: () = assert!(MEETING_RECONNECT_GRACE_SECONDS > 20 + 45);
    // The 1:1 rule keeps its own, much shorter grace; the abandoned window stays far above both.
    const _: () = assert!(HOST_GRACE_PERIOD_SECONDS == 10);
    const _: () = assert!(ABANDONED_CALL_AFTER_SECONDS > 100 * MEETING_RECONNECT_GRACE_SECONDS);

    #[test]
    fn the_reconnect_grace_is_configurable_and_never_non_positive() {
        let before = reconnect_grace_seconds();
        set_reconnect_grace_seconds(0);
        set_reconnect_grace_seconds(-5);
        assert_eq!(reconnect_grace_seconds(), before);
        set_reconnect_grace_seconds(120);
        assert_eq!(reconnect_grace_seconds(), 120);
        set_reconnect_grace_seconds(before);
    }

    #[test]
    fn one_to_one_is_adhoc_direct_and_not_a_conference() {
        let sql = one_to_one_sql("c");
        assert!(
            sql.contains("c.kind = 'DIRECT' AND c.scheduled_at IS NULL"),
            "{sql}"
        );
        assert!(sql.contains("AND NOT ("), "{sql}");
        assert!(sql.contains("> 2"), "a conference is past two seats: {sql}");
    }

    #[test]
    fn room_finished_outcomes_have_stable_log_labels() {
        for (outcome, label) in [
            (RoomFinishedOutcome::Ended, "ended"),
            (RoomFinishedOutcome::AlreadyOver, "already_over"),
            (RoomFinishedOutcome::Present, "deferred_present"),
            (RoomFinishedOutcome::InGrace, "deferred_grace"),
        ] {
            assert_eq!(outcome.as_str(), label);
        }
    }
}
