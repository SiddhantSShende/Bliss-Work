//! Calls, slice (b): signalling WRITES of `store/calls.go`, `calls_lobby.go`, `calls_sharing.go`, `calls_adhoc.go` (the 1:1 parts) and
//! `EmitCallLifecycle` with the notification helpers of `api/calls_notify.go`.
//!
//! Implemented: `ScheduleChannelCall`, `CreateDirectCall`, `AddParticipant`, `MarkJoined`, `ClaimCallSession`, `LeaveCall`,
//! `DeclineCall`, `EndCall`/`endCallTx`, `StartCall` (lobby), screen share start/stop, `CallStarterIDs`, `RosterIDs`,
//! `LiveParticipantIDs`, `CallForNotify`, `EmitCallLifecycle`.
//! NOT implemented (slice e / remaining): meetings and series, ad-hoc conference calls (`peerIds`), invites and join-by-link.
//!
//! DIFFERENCE (shared-crate request 7): Go widens ONE transaction to `app.bypass_rls` inside `endCallTx` / `clearLobbyTx` to touch
//! the participant rows of other organizations. `bliss_db::Tx` has no mid-transaction widening, so those statements run in a second,
//! system-scope transaction AFTER the caller-scoped one has committed (`end_call_system`, `clear_lobby_system`). A crash between
//! the two leaves a LIVE call that the hostless/abandoned sweepers end (slice c); DTOs returned from writes are read after commit.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use uuid::Uuid;

use sqlx::Row;

use super::calls::{
    CALL_CANCELLED, CALL_CHANNEL, CALL_ENDED, CALL_LIVE, CALL_SCHEDULED, CallDto, ROLE_HOST,
    ROLE_PARTICIPANT, adhoc_direct_sql, call_ids, effective_status_sql, lapsed_sql,
};
use super::channels::require_channel_member;
use super::users::require_same_org_user;
use super::{Store, ordered_pair, retry};
use crate::apierror::{CallFailure, StoreError};
use crate::events::{
    CallLifecycle, TYPE_CALL_DECLINED, TYPE_CALL_ENDED, TYPE_CALL_MISSED, TYPE_CALL_NO_ANSWER,
    TYPE_CALL_RING,
};
use crate::outbox::{insert_outbox, now_iso};
use crate::slog;

/// `MaxAdhocCallParticipants`.
pub const MAX_ADHOC_CALL_PARTICIPANTS: i64 = 20;
/// `DirectRingTimeout` / `AdditionalInviteRingTimeout`, in seconds.
pub const DIRECT_RING_TIMEOUT_SECONDS: i32 = 30;
pub const ADDITIONAL_INVITE_RING_TIMEOUT_SECONDS: i32 = 20;

/// `callRow`.
#[derive(Debug, Clone)]
pub struct CallRow {
    pub id: Uuid,
    pub org: Uuid,
    pub kind: String,
    pub status: String,
    pub channel_id: Option<Uuid>,
    pub lapsed: bool,
    pub adhoc: bool,
}

/// `callerSeat`.
#[derive(Debug, Clone, Default)]
pub struct CallerSeat {
    pub role: String,
    pub waiting: bool,
    pub joined: bool,
}

/// `CallAccess`.
#[derive(Debug, Clone)]
pub struct CallAccess {
    pub call_id: Uuid,
    pub kind: String,
    pub status: String,
    pub role: String,
    pub external: bool,
    pub display_name: String,
    pub waiting: bool,
    pub can_start: bool,
    pub newly_waiting: bool,
}

/// `canStartCallTx`: the host; else (same org only) an org admin, or the owner/admin of the call's channel.
async fn can_start_call(
    tx: &mut Tx,
    org: Uuid,
    user: Uuid,
    role: &str,
    claim_roles: &[String],
    row: &CallRow,
) -> Result<bool, StoreError> {
    if role == ROLE_HOST {
        return Ok(true);
    }
    if row.org != org {
        return Ok(false);
    }
    if claim_roles.iter().any(|claim| claim == "org_admin") {
        return Ok(true);
    }
    if let (CALL_CHANNEL, Some(channel)) = (row.kind.as_str(), row.channel_id) {
        let channel_role: Option<String> = sqlx::query_scalar(
            "SELECT role FROM channel_members WHERE channel_id = $1 AND user_id = $2",
        )
        .bind(channel)
        .bind(user)
        .fetch_optional(tx.conn())
        .await?;
        return Ok(matches!(channel_role.as_deref(), Some("owner" | "admin")));
    }
    Ok(false)
}

/// `CallNotice`.
#[derive(Debug, Clone, Default)]
pub struct CallNotice {
    pub kind_type: &'static str,
    pub actor_id: String,
    pub share_source: String,
    pub recipients: Option<Vec<Uuid>>,
    pub change: String,
}

fn row_from(row: &sqlx::postgres::PgRow) -> Result<CallRow, StoreError> {
    Ok(CallRow {
        id: row.try_get("id")?,
        org: row.try_get("org_id")?,
        kind: row.try_get("kind")?,
        status: row.try_get("status")?,
        channel_id: row.try_get("channel_id")?,
        lapsed: row.try_get("lapsed")?,
        adhoc: row.try_get("adhoc")?,
    })
}

/// `getCallRowTx`: `Forbidden` when absent or hidden.
pub(super) async fn get_call_row(tx: &mut Tx, call: Uuid) -> Result<CallRow, StoreError> {
    let row = sqlx::query(&format!(
        "SELECT id, org_id, kind, {} AS status, channel_id, {} AS lapsed, {} AS adhoc FROM calls WHERE id = $1",
        effective_status_sql(""),
        lapsed_sql(""),
        adhoc_direct_sql("")
    ))
    .bind(call)
    .fetch_optional(tx.conn())
    .await?;
    match row {
        Some(row) => row_from(&row),
        None => Err(StoreError::Forbidden),
    }
}

/// `getCallAndSeatTx`.
pub(super) async fn get_call_and_seat(
    tx: &mut Tx,
    call: Uuid,
    user: Uuid,
) -> Result<(CallRow, CallerSeat), StoreError> {
    let row = sqlx::query(&format!(
        "SELECT c.id, c.org_id, c.kind, {} AS status, c.channel_id, {} AS lapsed, {} AS adhoc, \
                COALESCE(p.role, '') AS role, (p.waiting_since IS NOT NULL) AS waiting, COALESCE(p.joined_at IS NOT NULL, false) AS joined \
           FROM calls c LEFT JOIN call_participants p ON p.call_id = c.id AND p.user_id = $2 WHERE c.id = $1",
        effective_status_sql("c"),
        lapsed_sql("c"),
        adhoc_direct_sql("c")
    ))
    .bind(call)
    .bind(user)
    .fetch_optional(tx.conn())
    .await?;
    let Some(row) = row else {
        return Err(StoreError::Forbidden);
    };
    let seat = CallerSeat {
        role: row.try_get("role")?,
        waiting: row.try_get("waiting")?,
        joined: row.try_get("joined")?,
    };
    Ok((row_from(&row)?, seat))
}

/// `blockedPairTx`.
pub(super) async fn blocked_pair(
    tx: &mut Tx,
    org: Uuid,
    a: Uuid,
    b: Uuid,
) -> Result<bool, StoreError> {
    let (low, high) = ordered_pair(a, b);
    Ok(sqlx::query_scalar(
        "SELECT COALESCE(bool_or(cm.blocked), false) FROM conversation_members cm JOIN conversations c ON c.id = cm.conversation_id \
          WHERE c.org_id = $1 AND c.user_low = $2 AND c.user_high = $3",
    )
    .bind(org)
    .bind(low)
    .bind(high)
    .fetch_one(tx.conn())
    .await?)
}

/// `participantBlockConflict` / `blockedAgainstAnyTx`: has the invitee a block (either direction) with anyone still in the call.
pub(super) async fn participant_block_conflict(
    tx: &mut Tx,
    org: Uuid,
    call: Uuid,
    invitee: Uuid,
) -> Result<bool, StoreError> {
    let active: Vec<Uuid> = sqlx::query_scalar("SELECT user_id FROM call_participants WHERE call_id = $1 AND left_at IS NULL AND user_id <> $2")
        .bind(call)
        .bind(invitee)
        .fetch_all(tx.conn())
        .await?;
    if active.is_empty() {
        return Ok(false);
    }
    let (mut lows, mut highs) = (
        Vec::with_capacity(active.len()),
        Vec::with_capacity(active.len()),
    );
    for peer in &active {
        let (low, high) = ordered_pair(invitee, *peer);
        lows.push(low);
        highs.push(high);
    }
    Ok(sqlx::query_scalar(
        "SELECT COALESCE(bool_or(cm.blocked), false) FROM unnest($2::uuid[], $3::uuid[]) AS pairs(user_low, user_high) \
           JOIN conversations c ON c.org_id = $1 AND c.user_low = pairs.user_low AND c.user_high = pairs.user_high \
           JOIN conversation_members cm ON cm.conversation_id = c.id",
    )
    .bind(org)
    .bind(&lows)
    .bind(&highs)
    .fetch_one(tx.conn())
    .await?)
}

/// `requireAdhocRoom`: serialises concurrent adds on the call row, then enforces the 20-seat cap.
async fn require_adhoc_room(tx: &mut Tx, call: Uuid, invitee: Uuid) -> Result<(), StoreError> {
    let _: Uuid = sqlx::query_scalar("SELECT id FROM calls WHERE id = $1 FOR UPDATE")
        .bind(call)
        .fetch_one(tx.conn())
        .await?;
    let seated: i64 = sqlx::query_scalar("SELECT count(*) FROM call_participants WHERE call_id = $1 AND left_at IS NULL AND user_id <> $2")
        .bind(call)
        .bind(invitee)
        .fetch_one(tx.conn())
        .await?;
    if seated + 1 > MAX_ADHOC_CALL_PARTICIPANTS {
        return Err(StoreError::Call(CallFailure::Full));
    }
    Ok(())
}

/// `endsCallOnLeave`: the HOST of a still-open call, from the hosting org, closes it by leaving.
pub fn ends_call_on_leave(org: Uuid, seat: &CallerSeat, call: &CallRow) -> bool {
    if seat.role != ROLE_HOST || call.org != org {
        return false;
    }
    call.lapsed || call.status == CALL_LIVE || call.status == CALL_SCHEDULED
}

/// `adhocShouldEnd`: a 1:1 ends when either side leaves; a conference (more than two seats) never ends on one leave.
pub fn adhoc_should_end(org: Uuid, seat: &CallerSeat, call: &CallRow, roster: i64) -> bool {
    if roster > 2 {
        return false;
    }
    if ends_call_on_leave(org, seat, call) {
        return true;
    }
    seat.role == ROLE_PARTICIPANT
        && seat.joined
        && call.org == org
        && (call.lapsed || call.status == CALL_LIVE)
}

/// `stopSharesTx`.
pub(super) async fn stop_shares(
    tx: &mut Tx,
    call: Uuid,
    user: Option<Uuid>,
) -> Result<bool, StoreError> {
    let affected = match user {
        Some(user) => sqlx::query("UPDATE call_screenshares SET stopped_at = now() WHERE call_id = $1 AND stopped_at IS NULL AND user_id = $2")
            .bind(call)
            .bind(user)
            .execute(tx.conn())
            .await?
            .rows_affected(),
        None => sqlx::query("UPDATE call_screenshares SET stopped_at = now() WHERE call_id = $1 AND stopped_at IS NULL")
            .bind(call)
            .execute(tx.conn())
            .await?
            .rows_affected(),
    };
    Ok(affected > 0)
}

/// `clearLobbyTx` (the system-scope statement): everyone waiting is admitted; returns their ids.
pub(super) async fn clear_lobby(tx: &mut Tx, call: Uuid) -> Result<Vec<Uuid>, StoreError> {
    call_ids(
        tx,
        sqlx::query("UPDATE call_participants SET waiting_since = NULL WHERE call_id = $1 AND waiting_since IS NOT NULL RETURNING user_id").bind(call),
    )
    .await
}

/// `endCallTx` run entirely under the system scope (see the module doc). `None` when the call was already over.
pub(super) async fn end_call_in_system(
    store: &Store,
    tx: &mut Tx,
    call: Uuid,
) -> Result<Option<CallDto>, StoreError> {
    let ended = sqlx::query("UPDATE calls SET status = 'ENDED', ended_at = COALESCE(ended_at, now()) WHERE id = $1 AND status IN ('SCHEDULED', 'LIVE')")
        .bind(call)
        .execute(tx.conn())
        .await?
        .rows_affected();
    if ended == 0 {
        return Ok(None);
    }
    sqlx::query(
        "UPDATE call_invites SET revoked_at = now() WHERE call_id = $1 AND revoked_at IS NULL",
    )
    .bind(call)
    .execute(tx.conn())
    .await?;
    clear_lobby(tx, call).await?;
    sqlx::query("UPDATE call_participants SET left_at = now(), sfu_missing_since = NULL WHERE call_id = $1 AND joined_at IS NOT NULL AND left_at IS NULL")
        .bind(call)
        .execute(tx.conn())
        .await?;
    stop_shares(tx, call, None).await?;
    Ok(store.calls_by_ids(tx, &[call]).await?.into_iter().next())
}

impl Store {
    /// `endCallTx` in its own system-scope transaction.
    pub async fn end_call_system(&self, call: Uuid) -> Result<Option<CallDto>, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let out = end_call_in_system(self, &mut tx, call).await?;
        tx.commit().await?;
        Ok(out)
    }

    /// The `parseSchedule` "not in the past" rule (a one-minute grace window), evaluated by PostgreSQL on the RFC 3339 text.
    pub async fn schedule_is_current(&self, at: &str) -> Result<bool, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let ok: bool = sqlx::query_scalar(
            "SELECT ($1::text::timestamptz) >= now() - make_interval(secs => 60)",
        )
        .bind(at)
        .fetch_one(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(ok)
    }

    /// `ScheduleChannelCall`: `scheduled_at` is RFC 3339 text (already validated), `duration_minutes` 0 means no end time.
    #[allow(clippy::too_many_arguments)]
    pub async fn schedule_channel_call(
        &self,
        org: Uuid,
        caller: Uuid,
        channel: Uuid,
        title: &str,
        media: &str,
        scheduled_at: Option<&str>,
        duration_minutes: i32,
    ) -> Result<CallDto, StoreError> {
        let id = Uuid::now_v7();
        let mut tx = self.begin_caller(org, caller).await?;
        require_channel_member(&mut tx, org, channel, caller).await?;
        let status = if scheduled_at.is_none() {
            CALL_LIVE
        } else {
            CALL_SCHEDULED
        };
        sqlx::query(
            "INSERT INTO calls (id, org_id, kind, channel_id, title, media, created_by, scheduled_at, ends_at, started_at, status) \
             VALUES ($1, $2, 'CHANNEL', $3, $4, $5, $6, $7::text::timestamptz, \
                     CASE WHEN $9::int > 0 THEN COALESCE($7::text::timestamptz, now()) + make_interval(mins => $9::int) END, \
                     CASE WHEN $7::text IS NULL THEN now() END, $8)",
        )
        .bind(id)
        .bind(org)
        .bind(channel)
        .bind(title)
        .bind(media)
        .bind(caller)
        .bind(scheduled_at)
        .bind(status)
        .bind(duration_minutes)
        .execute(tx.conn())
        .await?;
        sqlx::query("INSERT INTO call_participants (call_id, user_id, org_id, role, invited_by) VALUES ($1, $2, $3, 'HOST', $2)")
            .bind(id)
            .bind(caller)
            .bind(org)
            .execute(tx.conn())
            .await?;
        tx.commit().await?;
        self.get_call(org, caller, id).await
    }

    /// `CreateDirectCall` (1:1 only): an immediate call is LIVE with a 30 s ring on the peer.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_direct_call(
        &self,
        org: Uuid,
        caller: Uuid,
        peer: Uuid,
        title: &str,
        media: &str,
        scheduled_at: Option<&str>,
        duration_minutes: i32,
    ) -> Result<CallDto, StoreError> {
        if peer == caller {
            return Err(StoreError::Call(CallFailure::SelfCall));
        }
        let id = Uuid::now_v7();
        let mut tx = self.begin_caller(org, caller).await?;
        require_same_org_user(&mut tx, org, peer).await?;
        if blocked_pair(&mut tx, org, caller, peer).await? {
            return Err(StoreError::Forbidden);
        }
        let immediate = scheduled_at.is_none();
        sqlx::query(
            "INSERT INTO calls (id, org_id, kind, title, media, created_by, scheduled_at, ends_at, started_at, status) \
             VALUES ($1, $2, 'DIRECT', $3, $4, $5, $6::text::timestamptz, \
                     CASE WHEN $8::int > 0 THEN COALESCE($6::text::timestamptz, now()) + make_interval(mins => $8::int) END, \
                     CASE WHEN $6::text IS NULL THEN now() END, $7)",
        )
        .bind(id)
        .bind(org)
        .bind(title)
        .bind(media)
        .bind(caller)
        .bind(scheduled_at)
        .bind(if immediate { CALL_LIVE } else { CALL_SCHEDULED })
        .bind(duration_minutes)
        .execute(tx.conn())
        .await?;
        sqlx::query(
            "INSERT INTO call_participants (call_id, user_id, org_id, role, invited_by, ring_expires_at) \
             VALUES ($1, $2, $3, 'HOST', $2, NULL), \
                    ($1, $4, $3, 'PARTICIPANT', $2, CASE WHEN $5 THEN now() + make_interval(secs => $6::int) END)",
        )
        .bind(id)
        .bind(caller)
        .bind(org)
        .bind(peer)
        .bind(immediate)
        .bind(DIRECT_RING_TIMEOUT_SECONDS)
        .execute(tx.conn())
        .await?;
        tx.commit().await?;
        self.get_call(org, caller, id).await
    }

    /// `AddParticipant`: a present participant of an open call rings a same-org (and, for a channel call, member) invitee.
    pub async fn add_participant(
        &self,
        org: Uuid,
        caller: Uuid,
        call: Uuid,
        invitee: Uuid,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_caller(org, caller).await?;
        let row = get_call_row(&mut tx, call).await?;
        if row.status == CALL_ENDED || row.status == CALL_CANCELLED {
            return Err(StoreError::Call(CallFailure::Ended));
        }
        if row.org != org {
            return Err(StoreError::Forbidden);
        }
        let present: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM call_participants WHERE call_id = $1 AND user_id = $2 AND left_at IS NULL)")
                .bind(call)
                .bind(caller)
                .fetch_one(tx.conn())
                .await?;
        if !present {
            return Err(StoreError::Forbidden);
        }
        require_same_org_user(&mut tx, org, invitee).await?;
        if row.kind == CALL_CHANNEL
            && let Some(channel) = row.channel_id
        {
            require_channel_member(&mut tx, org, channel, invitee).await?;
        }
        if participant_block_conflict(&mut tx, org, call, invitee).await? {
            return Err(StoreError::Forbidden);
        }
        if row.adhoc {
            require_adhoc_room(&mut tx, call, invitee).await?;
        }
        sqlx::query(
            "INSERT INTO call_participants (call_id, user_id, org_id, role, invited_by, ring_expires_at) \
             VALUES ($1, $2, $3, 'PARTICIPANT', $4, now() + make_interval(secs => $5::int)) \
             ON CONFLICT (call_id, user_id) DO UPDATE SET \
                left_at = NULL, sfu_missing_since = NULL, invited_by = EXCLUDED.invited_by, \
                joined_at = CASE WHEN call_participants.left_at IS NOT NULL THEN NULL ELSE call_participants.joined_at END, \
                ring_expires_at = EXCLUDED.ring_expires_at, declined_at = NULL, missed_at = NULL",
        )
        .bind(call)
        .bind(invitee)
        .bind(org)
        .bind(caller)
        .bind(ADDITIONAL_INVITE_RING_TIMEOUT_SECONDS)
        .execute(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// `MarkJoined`.
    pub async fn mark_joined(&self, org: Uuid, user: Uuid, call: Uuid) -> Result<(), StoreError> {
        let mut tx = self.begin_caller(org, user).await?;
        let affected = sqlx::query(
            "UPDATE call_participants cp SET joined_at = COALESCE(cp.joined_at, now()), left_at = NULL, waiting_since = NULL, ring_expires_at = NULL, sfu_missing_since = NULL \
               FROM calls c WHERE cp.call_id = $1 AND cp.user_id = $2 AND c.id = cp.call_id AND c.status = 'LIVE' AND cp.missed_at IS NULL",
        )
        .bind(call)
        .bind(user)
        .execute(tx.conn())
        .await?
        .rows_affected();
        if affected == 0 {
            return Err(StoreError::Forbidden);
        }
        tx.commit().await?;
        Ok(())
    }

    /// `ClaimCallSession`: join the call; a second device is refused (`call_session_active`) unless it takes over.
    pub async fn claim_call_session(
        &self,
        org: Uuid,
        user: Uuid,
        call: Uuid,
        takeover: bool,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_caller(org, user).await?;
        let affected = sqlx::query(
            "UPDATE call_participants cp SET joined_at = COALESCE(cp.joined_at, now()), left_at = NULL, waiting_since = NULL, ring_expires_at = NULL, sfu_missing_since = NULL \
               FROM calls c WHERE cp.call_id = $1 AND cp.user_id = $2 AND c.id = cp.call_id AND c.status = 'LIVE' AND cp.missed_at IS NULL \
                AND ($3 OR cp.joined_at IS NULL OR cp.left_at IS NOT NULL)",
        )
        .bind(call)
        .bind(user)
        .bind(takeover)
        .execute(tx.conn())
        .await?
        .rows_affected();
        if affected > 0 {
            tx.commit().await?;
            return Ok(());
        }
        let active: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM call_participants cp JOIN calls c ON c.id = cp.call_id \
              WHERE cp.call_id = $1 AND cp.user_id = $2 AND cp.joined_at IS NOT NULL AND cp.left_at IS NULL AND c.status = 'LIVE')",
        )
        .bind(call)
        .bind(user)
        .fetch_one(tx.conn())
        .await?;
        if active && !takeover {
            return Err(StoreError::Call(CallFailure::SessionActive));
        }
        Err(StoreError::Forbidden)
    }

    /// `LeaveCall`: `(recorded, was_sharing, ended)`.
    pub async fn leave_call(
        &self,
        org: Uuid,
        user: Uuid,
        call: Uuid,
    ) -> Result<(bool, bool, Option<CallDto>), StoreError> {
        self.leave_call_inner(org, user, call, false).await
    }

    /// `LeaveCallConnectionLost`: the departure of a participant whose client says it LOST ITS CONNECTION (LiveKit's reconnect policy
    /// ran out) rather than one who chose to go. Records exactly what `leave_call` records and never ends the call: ending a meeting
    /// because its host's network went away is not "the organiser pressed Leave". A host who gets their connection back requests a
    /// token again and is on the roster as before. Nothing is gained by sending this reason except NOT ending a call.
    pub async fn leave_call_connection_lost(
        &self,
        org: Uuid,
        user: Uuid,
        call: Uuid,
    ) -> Result<(bool, bool, Option<CallDto>), StoreError> {
        self.leave_call_inner(org, user, call, true).await
    }

    async fn leave_call_inner(
        &self,
        org: Uuid,
        user: Uuid,
        call: Uuid,
        connection_lost: bool,
    ) -> Result<(bool, bool, Option<CallDto>), StoreError> {
        let mut tx = self.begin_caller(org, user).await?;
        let (row, seat) = get_call_and_seat(&mut tx, call, user).await?;
        let recorded = sqlx::query("UPDATE call_participants SET left_at = now(), waiting_since = NULL, sfu_missing_since = NULL WHERE call_id = $1 AND user_id = $2 AND left_at IS NULL")
            .bind(call)
            .bind(user)
            .execute(tx.conn())
            .await?
            .rows_affected()
            > 0;
        let was_sharing = stop_shares(&mut tx, call, Some(user)).await?;
        let mut closes = !connection_lost && ends_call_on_leave(org, &seat, &row);
        if row.adhoc && !connection_lost {
            // `adhocEndsOnLeave`
            closes = if !row.lapsed && row.status != CALL_LIVE {
                false
            } else {
                let roster: i64 =
                    sqlx::query_scalar("SELECT count(*) FROM call_participants WHERE call_id = $1")
                        .bind(call)
                        .fetch_one(tx.conn())
                        .await?;
                adhoc_should_end(org, &seat, &row, roster)
            };
        }
        tx.commit().await?;
        let ended = if closes {
            self.end_call_system(call).await?
        } else {
            None
        };
        Ok((recorded, was_sharing, ended))
    }

    /// `DeclineCall`: `(inviter, ended)`. `inviter` is `None` when there was no open ring to decline (a harmless no-op).
    pub async fn decline_call(
        &self,
        org: Uuid,
        user: Uuid,
        call: Uuid,
    ) -> Result<(Option<Uuid>, Option<CallDto>), StoreError> {
        let mut tx = self.begin_caller(org, user).await?;
        let inviter: Option<Uuid> = sqlx::query_scalar(
            "UPDATE call_participants cp SET declined_at = now(), ring_expires_at = NULL FROM calls c \
              WHERE cp.call_id = $1 AND cp.user_id = $2 AND c.id = cp.call_id AND c.status = 'LIVE' \
                AND cp.joined_at IS NULL AND cp.left_at IS NULL AND cp.declined_at IS NULL AND cp.missed_at IS NULL \
          RETURNING cp.invited_by",
        )
        .bind(call)
        .bind(user)
        .fetch_optional(tx.conn())
        .await?;
        let Some(inviter) = inviter else {
            tx.commit().await?;
            return Ok((None, None));
        };
        let others_joined: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM call_participants WHERE call_id = $1 AND user_id <> $2 AND role <> 'HOST' AND joined_at IS NOT NULL)",
        )
        .bind(call)
        .bind(user)
        .fetch_one(tx.conn())
        .await?;
        tx.commit().await?;
        let ended = if others_joined {
            None
        } else {
            self.end_call_system(call).await?
        };
        Ok((Some(inviter), ended))
    }

    /// `EndCall`: only the HOST, from the hosting org.
    pub async fn end_call(
        &self,
        org: Uuid,
        caller: Uuid,
        call: Uuid,
    ) -> Result<Option<CallDto>, StoreError> {
        let mut tx = self.begin_caller(org, caller).await?;
        let row = sqlx::query("SELECT p.role, c.org_id FROM call_participants p JOIN calls c ON c.id = p.call_id WHERE p.call_id = $1 AND p.user_id = $2")
            .bind(call)
            .bind(caller)
            .fetch_optional(tx.conn())
            .await?;
        let Some(row) = row else {
            return Err(StoreError::Forbidden);
        };
        let (role, call_org): (String, Uuid) = (row.try_get("role")?, row.try_get("org_id")?);
        if role != ROLE_HOST || call_org != org {
            return Err(StoreError::Forbidden);
        }
        tx.commit().await?;
        self.end_call_system(call).await
    }

    /// `StartCall`: the host (or an org admin / channel owner-admin of the same org) opens a SCHEDULED call. Returns
    /// `(call, admitted, rung)`.
    pub async fn start_call(
        &self,
        org: Uuid,
        caller: Uuid,
        call: Uuid,
        claim_roles: &[String],
    ) -> Result<(CallDto, Vec<Uuid>, Vec<Uuid>), StoreError> {
        let mut tx = self.begin_caller(org, caller).await?;
        let (row, seat) = get_call_and_seat(&mut tx, call, caller).await?;
        if row.status == CALL_ENDED || row.status == CALL_CANCELLED {
            return Err(StoreError::Call(CallFailure::Ended));
        }
        let allowed = can_start_call(&mut tx, org, caller, &seat.role, claim_roles, &row).await?;
        if !allowed {
            return Err(StoreError::Forbidden);
        }
        let (mut activated, mut rung) = (false, Vec::new());
        if row.status == CALL_SCHEDULED {
            // `activateCallRowTx` (caller-scoped part)
            let started = sqlx::query("UPDATE calls SET status = 'LIVE', started_at = COALESCE(started_at, now()), started_by = $2 WHERE id = $1 AND status = 'SCHEDULED'")
                .bind(call)
                .bind(caller)
                .execute(tx.conn())
                .await?
                .rows_affected();
            if started > 0 {
                activated = true;
                rung = call_ids(
                    &mut tx,
                    sqlx::query(
                        "UPDATE call_participants SET ring_expires_at = now() + make_interval(secs => $2::int) \
                          WHERE call_id = $1 AND role <> 'HOST' AND joined_at IS NULL AND left_at IS NULL AND declined_at IS NULL AND missed_at IS NULL \
                      RETURNING user_id",
                    )
                    .bind(call)
                    .bind(DIRECT_RING_TIMEOUT_SECONDS),
                )
                .await?;
            }
        }
        tx.commit().await?;
        let admitted = if activated {
            let mut system = self.begin_bypass().await?;
            let ids = clear_lobby(&mut system, call).await?;
            system.commit().await?;
            ids
        } else {
            Vec::new()
        };
        Ok((self.get_call(org, caller, call).await?, admitted, rung))
    }

    /// `StartScreenShare`: the source is normalised (`SCREEN|WINDOW|TAB`); one share per call at a time.
    pub async fn start_screen_share(
        &self,
        org: Uuid,
        user: Uuid,
        call: Uuid,
        source: &str,
    ) -> Result<super::calls::CallShareDto, StoreError> {
        let normalized = match source.trim().to_uppercase().as_str() {
            "SCREEN" | "MONITOR" => "SCREEN",
            "WINDOW" => "WINDOW",
            "TAB" | "BROWSER" => "TAB",
            _ => return Err(StoreError::Call(CallFailure::ShareSourceInvalid)),
        };
        let mut tx = self.begin_caller(org, user).await?;
        let row = get_call_row(&mut tx, call).await?;
        // `requireLiveParticipantTx`
        if row.status == CALL_ENDED || row.status == CALL_CANCELLED {
            return Err(StoreError::Call(CallFailure::Ended));
        }
        if row.status == CALL_SCHEDULED {
            return Err(StoreError::Call(CallFailure::NotStarted));
        }
        let present: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM call_participants WHERE call_id = $1 AND user_id = $2 AND left_at IS NULL)")
                .bind(call)
                .bind(user)
                .fetch_one(tx.conn())
                .await?;
        if !present {
            return Err(StoreError::Forbidden);
        }
        if let (CALL_CHANNEL, Some(channel)) = (row.kind.as_str(), row.channel_id) {
            require_channel_member(&mut tx, org, channel, user).await?;
        }
        let inserted = sqlx::query(&format!(
            "INSERT INTO call_screenshares (id, call_id, user_id, org_id, source) VALUES ($1, $2, $3, $4, $5) \
             ON CONFLICT (call_id) WHERE stopped_at IS NULL DO UPDATE SET source = EXCLUDED.source \
               WHERE call_screenshares.user_id = EXCLUDED.user_id RETURNING id, source, {} AS started",
            super::calls::ts_sql("started_at")
        ))
        .bind(Uuid::now_v7())
        .bind(call)
        .bind(user)
        .bind(row.org)
        .bind(normalized)
        .fetch_optional(tx.conn())
        .await?;
        let Some(inserted) = inserted else {
            return Err(StoreError::Call(CallFailure::ShareActive));
        };
        let share = super::calls::CallShareDto {
            id: inserted.try_get::<Uuid, _>("id")?.to_string(),
            call_id: call.to_string(),
            user_id: user.to_string(),
            source: inserted.try_get("source")?,
            started_at: inserted.try_get("started")?,
        };
        tx.commit().await?;
        Ok(share)
    }

    /// `StopScreenShare`: whether the caller had a share to stop.
    pub async fn stop_screen_share(
        &self,
        org: Uuid,
        user: Uuid,
        call: Uuid,
    ) -> Result<bool, StoreError> {
        let mut tx = self.begin_caller(org, user).await?;
        let stopped = stop_shares(&mut tx, call, Some(user)).await?;
        tx.commit().await?;
        Ok(stopped)
    }

    /// `AuthorizeCallAccess`: who may get a room token. A channel call is open to the channel's members (a missing seat is created);
    /// otherwise a seat is required. A SCHEDULED call is a lobby: starters get `can_start`, everyone else is marked waiting.
    pub async fn authorize_call_access(
        &self,
        org: Uuid,
        user: Uuid,
        call: Uuid,
        claim_roles: &[String],
    ) -> Result<CallAccess, StoreError> {
        let mut tx = self.begin_caller(org, user).await?;
        let (row, mut seat) = get_call_and_seat(&mut tx, call, user).await?;
        if row.status == CALL_ENDED || row.status == CALL_CANCELLED {
            return Err(StoreError::Call(CallFailure::Ended));
        }
        let channel_call = match (row.kind.as_str(), row.channel_id) {
            (CALL_CHANNEL, Some(channel)) => Some(channel),
            _ => None,
        };
        if !seat.role.is_empty() {
            if let Some(channel) = channel_call {
                require_channel_member(&mut tx, org, channel, user).await?;
            }
        } else if let Some(channel) = channel_call {
            require_channel_member(&mut tx, org, channel, user).await?;
            sqlx::query(
                "INSERT INTO call_participants (call_id, user_id, org_id, role) VALUES ($1, $2, $3, 'PARTICIPANT') \
                 ON CONFLICT (call_id, user_id) DO UPDATE SET left_at = NULL, sfu_missing_since = NULL",
            )
            .bind(call)
            .bind(user)
            .bind(org)
            .execute(tx.conn())
            .await?;
            seat.role = ROLE_PARTICIPANT.to_owned();
        } else {
            return Err(StoreError::Forbidden);
        }
        let mut access = CallAccess {
            call_id: call,
            kind: row.kind.clone(),
            status: row.status.clone(),
            role: seat.role.clone(),
            external: row.org != org,
            display_name: String::new(),
            waiting: false,
            can_start: false,
            newly_waiting: false,
        };
        if row.status != CALL_SCHEDULED {
            let names = self.cached_user_names(&mut tx, org, user).await?;
            access.display_name = if names.display_name.is_empty() {
                names.username
            } else {
                names.display_name
            };
            tx.commit().await?;
            return Ok(access);
        }
        access.waiting = true;
        access.can_start =
            can_start_call(&mut tx, org, user, &seat.role, claim_roles, &row).await?;
        if !access.can_start && !seat.waiting {
            let marked = sqlx::query("UPDATE call_participants SET waiting_since = now() WHERE call_id = $1 AND user_id = $2 AND waiting_since IS NULL")
                .bind(call)
                .bind(user)
                .execute(tx.conn())
                .await?
                .rows_affected();
            access.newly_waiting = marked > 0;
        }
        tx.commit().await?;
        Ok(access)
    }

    // ───────────────────────────── recipients ─────────────────────────────

    /// `RosterIDs` / `LiveParticipantIDs`: who a lifecycle event is addressed to (a CHANNEL call goes to the channel's members).
    async fn call_recipients(&self, call: Uuid, live_only: bool) -> Result<Vec<Uuid>, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let row = get_call_row(&mut tx, call).await?;
        let ids = match (row.kind.as_str(), row.channel_id) {
            (CALL_CHANNEL, Some(channel)) => {
                call_ids(
                    &mut tx,
                    sqlx::query("SELECT user_id FROM channel_members WHERE channel_id = $1")
                        .bind(channel),
                )
                .await?
            }
            _ if live_only => call_ids(
                &mut tx,
                sqlx::query(
                    "SELECT user_id FROM call_participants WHERE call_id = $1 AND left_at IS NULL",
                )
                .bind(call),
            )
            .await?,
            _ => {
                call_ids(
                    &mut tx,
                    sqlx::query("SELECT user_id FROM call_participants WHERE call_id = $1")
                        .bind(call),
                )
                .await?
            }
        };
        tx.commit().await?;
        Ok(ids)
    }

    pub async fn roster_ids(&self, call: Uuid) -> Result<Vec<Uuid>, StoreError> {
        self.call_recipients(call, false).await
    }

    pub async fn live_participant_ids(&self, call: Uuid) -> Result<Vec<Uuid>, StoreError> {
        self.call_recipients(call, true).await
    }

    /// `CallStarterIDs`: hosts plus (channel calls) the channel's owners and admins, de-duplicated.
    pub async fn call_starter_ids(&self, call: Uuid) -> Result<Vec<Uuid>, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let row = get_call_row(&mut tx, call).await?;
        let mut ids = call_ids(
            &mut tx,
            sqlx::query(
                "SELECT user_id FROM call_participants WHERE call_id = $1 AND role = 'HOST'",
            )
            .bind(call),
        )
        .await?;
        if let (CALL_CHANNEL, Some(channel)) = (row.kind.as_str(), row.channel_id) {
            ids.extend(
                call_ids(&mut tx, sqlx::query("SELECT user_id FROM channel_members WHERE channel_id = $1 AND role IN ('owner', 'admin')").bind(channel)).await?,
            );
        }
        tx.commit().await?;
        let mut seen = std::collections::HashSet::new();
        Ok(ids.into_iter().filter(|id| seen.insert(*id)).collect())
    }

    /// `CallForNotify`: the few fields a lifecycle event needs (no roster).
    pub async fn call_for_notify(&self, call: Uuid) -> Result<CallDto, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let row = sqlx::query(&format!(
            "SELECT id, org_id, kind, channel_id, title, media, status, {} AS scheduled FROM calls WHERE id = $1",
            super::calls::ts_sql("scheduled_at")
        ))
        .bind(call)
        .fetch_optional(tx.conn())
        .await?;
        let Some(row) = row else {
            return Err(StoreError::Forbidden);
        };
        let dto = CallDto {
            id: row.try_get::<Uuid, _>("id")?.to_string(),
            org_id: row.try_get::<Uuid, _>("org_id")?.to_string(),
            kind: row.try_get("kind")?,
            channel_id: row
                .try_get::<Option<Uuid>, _>("channel_id")?
                .map(|c| c.to_string()),
            title: row.try_get("title")?,
            media: row.try_get("media")?,
            created_by: String::new(),
            scheduled_at: row.try_get("scheduled")?,
            ends_at: None,
            started_at: None,
            started_by: None,
            ended_at: None,
            status: row.try_get("status")?,
            created_at: String::new(),
            participants: Vec::new(),
            active_shares: Vec::new(),
            recording_status: None,
            channel_ids: Vec::new(),
            series: None,
        };
        tx.commit().await?;
        Ok(dto)
    }

    // ───────────────────────────── events ─────────────────────────────

    /// `EmitCallLifecycle`: one `call.*` event on the outbox, keyed by the call id. `recipients` defaults to the roster for
    /// `call.ended` and to the live participants otherwise; no recipients, no event. Ring/decline/no-answer/missed events carry
    /// the actor's display name and (ring) the seat count.
    pub async fn emit_call_lifecycle(
        &self,
        call: &CallDto,
        notice: &CallNotice,
    ) -> Result<(), StoreError> {
        let call_id = Uuid::parse_str(&call.id).map_err(|_| StoreError::Forbidden)?;
        let recipients = match &notice.recipients {
            Some(list) => list.clone(),
            None if notice.kind_type == TYPE_CALL_ENDED => self.roster_ids(call_id).await?,
            None => self.live_participant_ids(call_id).await?,
        };
        if recipients.is_empty() {
            return Ok(());
        }
        let mut event = CallLifecycle {
            kind_type: notice.kind_type.to_owned(),
            event_id: Uuid::now_v7().to_string(),
            org_id: call.org_id.clone(),
            occurred_at: now_iso(),
            call_id: call.id.clone(),
            kind: call.kind.clone(),
            channel_id: call.channel_id.clone().unwrap_or_default(),
            title: call.title.clone(),
            media: call.media.clone(),
            status: call.status.clone(),
            scheduled_at: call.scheduled_at.clone().unwrap_or_default(),
            ends_at: call.ends_at.clone().unwrap_or_default(),
            change: notice.change.clone(),
            actor_id: notice.actor_id.clone(),
            actor_name: String::new(),
            participant_count: 0,
            share_source: notice.share_source.clone(),
            members: recipients.iter().map(Uuid::to_string).collect(),
        };
        let mut tx = self.begin_bypass().await?;
        if matches!(
            notice.kind_type,
            TYPE_CALL_RING | TYPE_CALL_DECLINED | TYPE_CALL_NO_ANSWER | TYPE_CALL_MISSED
        ) {
            if let (false, Ok(org), Ok(actor)) = (
                notice.actor_id.is_empty(),
                Uuid::parse_str(&call.org_id),
                Uuid::parse_str(&notice.actor_id),
            ) {
                let names = self.cached_user_names(&mut tx, org, actor).await?;
                event.actor_name = if names.display_name.is_empty() {
                    names.username
                } else {
                    names.display_name
                };
            }
            if notice.kind_type == TYPE_CALL_RING {
                let seats: i64 =
                    sqlx::query_scalar("SELECT count(*) FROM call_participants WHERE call_id = $1")
                        .bind(call_id)
                        .fetch_one(tx.conn())
                        .await?;
                event.participant_count = seats as usize;
            }
        }
        insert_outbox(&mut tx, &call.id, &event).await?;
        tx.commit().await?;
        Ok(())
    }

    /// `notifyCall`: emit with the default recipients; a failure is logged, never returned (the write already succeeded).
    pub async fn notify_call(&self, call: &CallDto, kind_type: &'static str, actor: &str) {
        let notice = CallNotice {
            kind_type,
            actor_id: actor.to_owned(),
            ..CallNotice::default()
        };
        if let Err(error) = self.emit_call_lifecycle(call, &notice).await {
            slog::warn(
                "call notify failed",
                &[
                    ("call", serde_json::json!(call.id)),
                    ("type", serde_json::json!(kind_type)),
                    ("err", serde_json::json!(error.to_string())),
                ],
            );
        }
    }

    /// `ringUsers`.
    pub async fn ring_users(
        &self,
        call: &CallDto,
        users: &[Uuid],
        kind_type: &'static str,
        actor: &str,
    ) {
        if users.is_empty() {
            return;
        }
        let notice = CallNotice {
            kind_type,
            actor_id: actor.to_owned(),
            recipients: Some(users.to_vec()),
            ..CallNotice::default()
        };
        if let Err(error) = self.emit_call_lifecycle(call, &notice).await {
            slog::warn(
                "call ring failed",
                &[
                    ("call", serde_json::json!(call.id)),
                    ("type", serde_json::json!(kind_type)),
                    ("err", serde_json::json!(error.to_string())),
                ],
            );
        }
    }

    /// `notifyShare`.
    pub async fn notify_share(
        &self,
        call: Uuid,
        kind_type: &'static str,
        actor: &str,
        source: &str,
    ) {
        let outcome = async {
            let dto = self.call_for_notify(call).await?;
            let notice = CallNotice {
                kind_type,
                actor_id: actor.to_owned(),
                share_source: source.to_owned(),
                ..CallNotice::default()
            };
            self.emit_call_lifecycle(&dto, &notice).await
        }
        .await;
        if let Err(error) = outcome {
            slog::warn(
                "share notify failed",
                &[
                    ("call", serde_json::json!(call.to_string())),
                    ("type", serde_json::json!(kind_type)),
                    ("err", serde_json::json!(error.to_string())),
                ],
            );
        }
    }

    /// `notifyParticipantLeft`: addressed to everyone still live plus the leaver.
    pub async fn notify_participant_left(&self, call: Uuid, leaver: Uuid) {
        let outcome = async {
            let dto = self.call_for_notify(call).await?;
            let mut live = self.live_participant_ids(call).await?;
            live.push(leaver);
            let notice = CallNotice {
                kind_type: crate::events::TYPE_CALL_PARTICIPANT_LEFT,
                actor_id: leaver.to_string(),
                recipients: Some(live),
                ..CallNotice::default()
            };
            self.emit_call_lifecycle(&dto, &notice).await
        }
        .await;
        if let Err(error) = outcome {
            slog::warn(
                "participant-left notify failed",
                &[
                    ("call", serde_json::json!(call.to_string())),
                    ("err", serde_json::json!(error.to_string())),
                ],
            );
        }
    }

    /// `notifyStarters`: tell the hosts (and channel owners/admins) somebody is waiting in the lobby.
    pub async fn notify_starters(&self, call: Uuid, waiter: Uuid) {
        let outcome = async {
            let starters: Vec<Uuid> = self
                .call_starter_ids(call)
                .await?
                .into_iter()
                .filter(|id| *id != waiter)
                .collect();
            if starters.is_empty() {
                return Ok(());
            }
            let dto = self.call_for_notify(call).await?;
            let notice = CallNotice {
                kind_type: crate::events::TYPE_CALL_WAITING,
                actor_id: waiter.to_string(),
                recipients: Some(starters),
                ..CallNotice::default()
            };
            self.emit_call_lifecycle(&dto, &notice).await
        }
        .await;
        if let Err(error) = outcome {
            slog::warn(
                "call waiting notify failed",
                &[
                    ("call", serde_json::json!(call.to_string())),
                    ("err", serde_json::json!(error.to_string())),
                ],
            );
        }
    }

    /// `endedCallSideEffects` minus the SFU room close (slice d): the `call.ended` event.
    pub async fn ended_call_notify(&self, call: &CallDto, actor: &str) {
        self.notify_call(call, TYPE_CALL_ENDED, actor).await;
    }

    /// Kept for the sweepers (slice c): retry wrapper for transient failures.
    pub async fn retry_system<T, F, Fut>(&self, op: F) -> Result<T, StoreError>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = Result<T, StoreError>>,
    {
        retry(op).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(org: Uuid, status: &str, lapsed: bool) -> CallRow {
        CallRow {
            id: Uuid::nil(),
            org,
            kind: "DIRECT".into(),
            status: status.into(),
            channel_id: None,
            lapsed,
            adhoc: true,
        }
    }

    #[test]
    fn host_of_an_open_call_closes_it_by_leaving() {
        let org = Uuid::now_v7();
        let host = CallerSeat {
            role: ROLE_HOST.into(),
            waiting: false,
            joined: true,
        };
        assert!(ends_call_on_leave(org, &host, &row(org, CALL_LIVE, false)));
        assert!(ends_call_on_leave(
            org,
            &host,
            &row(org, CALL_SCHEDULED, false)
        ));
        assert!(!ends_call_on_leave(
            org,
            &host,
            &row(org, CALL_ENDED, false)
        ));
        assert!(
            ends_call_on_leave(org, &host, &row(org, CALL_ENDED, true)),
            "a lapsed call counts as open"
        );
        assert!(
            !ends_call_on_leave(Uuid::now_v7(), &host, &row(org, CALL_LIVE, false)),
            "another org's host"
        );
    }

    #[test]
    fn adhoc_one_to_one_ends_when_either_side_leaves_a_conference_does_not() {
        let org = Uuid::now_v7();
        let guest = CallerSeat {
            role: ROLE_PARTICIPANT.into(),
            waiting: false,
            joined: true,
        };
        let call = row(org, CALL_LIVE, false);
        assert!(adhoc_should_end(org, &guest, &call, 2));
        assert!(!adhoc_should_end(org, &guest, &call, 3));
        let never_joined = CallerSeat {
            role: ROLE_PARTICIPANT.into(),
            waiting: false,
            joined: false,
        };
        assert!(!adhoc_should_end(org, &never_joined, &call, 2));
    }
}
