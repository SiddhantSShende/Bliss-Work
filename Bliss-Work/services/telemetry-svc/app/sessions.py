"""Session lifecycle: open on the first beat, advance on each one, close on the
last — or, when nothing arrives, close it where it was last seen.

A session here is ONE CLIENT INSTANCE, not one socket and not one refresh-token
family. Five tabs of the same browser share one id (the client coordinates over
the existing BroadcastChannel), because "Alice was online" is one fact, not five.

Why heartbeats are the source of truth for online/offline, rather than the
gateway's presence:

  * ws-gateway's presence is ephemeral Redis, scoped to "is a socket open"
    rather than "is someone at the keyboard" — a laptop left open all night is
    present to the gateway and idle to anyone who cares. (It used to be worse:
    a startup sweep deleted every presence key while publishing nothing, so a
    gateway restart left everyone then-online recorded as online forever. The
    keys now expire on their own, but the semantics are still the wrong ones
    for this service.)
  * Redis pub/sub is at-most-once. A transition lost while this service is
    restarting is lost permanently, and the row it should have closed stays open.

With heartbeats authoritative the failure mode is bounded instead: if we miss the
goodbye, the sweeper (`sweeper.py`) still closes the session and the error is at
most one timeout window, not infinity. Device/IP labeling lives in
`session_device.py`.
"""
from __future__ import annotations

from dataclasses import dataclass
from datetime import datetime, timedelta, timezone

import uuid6
from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncSession

from crypto import cryptor
from .config import settings
from .logging_setup import log
from .session_device import device_label, ip_prefix


@dataclass(frozen=True)
class Touched:
    """What one beat did to its session: the id, and exactly how much time the
    server was willing to credit. The legacy-derived intervals are built from
    THESE numbers, never from what the client claimed."""

    session_id: str
    created: bool
    # last_seen_at before this beat; None for a session opened by it.
    prev_seen: datetime | None
    credited_active_ms: int
    credited_idle_ms: int


async def open_or_touch(db: AsyncSession, **kwargs) -> str:
    """Advance an existing session, or open one. Returns the session id.

    Kept for callers that only need the id; the beacon route uses
    `open_or_touch_detail`, which also reports what was credited.
    """
    return (await open_or_touch_detail(db, **kwargs)).session_id


async def open_or_touch_detail(
    db: AsyncSession,
    *,
    session_id: str | None,
    org_id: str,
    user_id: str,
    source: str,
    at: datetime,
    active_ms: int = 0,
    idle_ms: int = 0,
    user_agent: str | None = None,
    ip: str | None = None,
    device_id: str | None = None,
) -> Touched:
    """Advance an existing session, or open one.

    The caller owns the transaction and has already set the org RLS context.
    """
    sid = session_id or str(uuid6.uuid7())
    touch_params = {
        "id": sid, "org": org_id, "uid": user_id, "at": at,
        "active": active_ms, "idle": idle_ms, "dev": device_id,
    }
    touched = (await db.execute(_TOUCH_SESSION, touch_params)).first()
    if touched is not None:
        return _touched(sid, touched)

    # No OPEN row. Three different situations, and they must not be conflated:
    #
    #   * the very first beat of a new client          -> insert with this id
    #   * a concurrent beat for the SAME not-yet-created session_id won the
    #     insert race below, between our UPDATE (above) finding nothing and
    #     our INSERT running -> our INSERT conflicts, but the winner's row is
    #     open, so the retried touch (below) lands on it and adopts it.
    #   * a client whose session the sweeper closed    -> the id is TAKEN by a
    #     closed row, so the insert conflicts AND the retried touch matches
    #     nothing (ended_at is already set). Reusing the id would silently
    #     drop every further beat that client sends; reviving the closed row
    #     would erase the gap, which is the very fact the record exists to
    #     show. So it gets a NEW session, and the ack hands the id back
    #     for the client to adopt.
    c = cryptor()
    ip_enc = await c.encrypt(db, org_id, ip)
    ua_enc = await c.encrypt(db, org_id, user_agent)
    credit_active, credit_idle = await _first_beat_credit(db, org_id, user_id, at, active_ms, idle_ms)
    params = {
        "org": org_id, "uid": user_id, "source": source,
        "label": device_label(user_agent, source), "at": at,
        "active": credit_active, "idle": credit_idle, "prefix": ip_prefix(ip),
        "ip_enc": ip_enc, "ua_enc": ua_enc, "dev": device_id,
    }
    inserted = await db.execute(_INSERT_SESSION, {**params, "id": sid})
    if inserted.rowcount:
        return Touched(sid, True, None, credit_active, credit_idle)

    # Someone else's INSERT won the id we chose. Retry the touch against
    # whatever is there now: if it's the concurrent-beat case, their row is
    # open and this lands on it (no new session minted, no beat dropped); if
    # it's the sweeper-closed case, ended_at is already set, this matches
    # nothing, and we fall through to mint a new session exactly as before.
    retried = (await db.execute(_TOUCH_SESSION, touch_params)).first()
    if retried is not None:
        return _touched(sid, retried)

    sid = str(uuid6.uuid7())
    await db.execute(_INSERT_SESSION, {**params, "id": sid})
    return Touched(sid, True, None, credit_active, credit_idle)


def _touched(sid: str, row) -> Touched:
    return Touched(sid, False, row.prev_seen, int(row.d_active or 0), int(row.d_idle or 0))


async def _first_beat_credit(
    db: AsyncSession, org_id: str, user_id: str, at: datetime, active_ms: int, idle_ms: int
) -> tuple[int, int]:
    """How much of a NEW session's claimed time to believe.

    There is no earlier beat to measure the claim against, so the claim is capped
    at what one honest flush interval can hold (settings.first_beat_max_credit_ms),
    and a client minting sessions faster than a person could open them gets none.
    Together these close the old hole where one request with a fresh sessionId
    could book 24 h of active time, and 120 such requests a minute could book far
    more. Genuinely longer observed time still counts — it arrives as validated
    cursor intervals (intervals.py), not as a counter.
    """
    cap = settings.first_beat_max_credit_ms
    recent = await db.scalar(
        text(
            "SELECT count(*) FROM user_sessions "
            "WHERE org_id = :org AND user_id = :uid AND started_at > :since"
        ),
        {"org": org_id, "uid": user_id, "since": at - timedelta(minutes=1)},
    )
    if int(recent or 0) >= settings.max_new_sessions_per_minute:
        log.warning("first_beat_credit_withheld", reason="session_flood", recent=int(recent or 0))
        return 0, 0
    active = min(max(int(active_ms), 0), cap)
    idle = min(max(int(idle_ms), 0), cap - active)
    if active != active_ms or idle != idle_ms:
        log.info("first_beat_credit_capped", claimed_active=active_ms, claimed_idle=idle_ms, cap=cap)
    return active, idle


_TOUCH_SESSION = text(
    """
    WITH prev AS (
        SELECT id, last_seen_at, active_ms, idle_ms
          FROM user_sessions
         WHERE id = :id AND org_id = :org AND user_id = :uid AND ended_at IS NULL
           FOR UPDATE
    )
    UPDATE user_sessions s
       SET last_seen_at = GREATEST(s.last_seen_at, :at),
           active_ms    = s.active_ms + LEAST(
               GREATEST(CAST(:active AS bigint), 0),
               GREATEST(FLOOR(EXTRACT(EPOCH FROM (:at - s.last_seen_at)) * 1000), 0)::bigint
           ),
           idle_ms      = s.idle_ms + LEAST(
               GREATEST(CAST(:idle AS bigint), 0),
               GREATEST(
                   FLOOR(EXTRACT(EPOCH FROM (:at - s.last_seen_at)) * 1000)::bigint
                   - LEAST(
                       GREATEST(CAST(:active AS bigint), 0),
                       GREATEST(FLOOR(EXTRACT(EPOCH FROM (:at - s.last_seen_at)) * 1000), 0)::bigint
                   ),
                   0
               )
           ),
           device_id    = COALESCE(s.device_id, CAST(:dev AS uuid))
      FROM prev
     WHERE s.id = prev.id
    RETURNING prev.last_seen_at AS prev_seen,
              s.active_ms - prev.active_ms AS d_active,
              s.idle_ms   - prev.idle_ms   AS d_idle
    """
)


_INSERT_SESSION = text(
    """
    INSERT INTO user_sessions (
        id, org_id, user_id, source, device_label, started_at, last_seen_at,
        active_ms, idle_ms, ip_prefix, ip_enc, user_agent_enc, device_id)
    VALUES (:id, :org, :uid, :source, :label, :at, :at,
            :active, :idle, :prefix, :ip_enc, :ua_enc, CAST(:dev AS uuid))
    ON CONFLICT (id) DO NOTHING
    """
)


async def close(
    db: AsyncSession, *, session_id: str, org_id: str, user_id: str, reason: str,
    at: datetime | None = None,
) -> None:
    await db.execute(
        text(
            """
            UPDATE user_sessions
               SET ended_at = COALESCE(:at, last_seen_at), end_reason = :reason
             WHERE id = :id AND org_id = :org AND user_id = :uid AND ended_at IS NULL
            """
        ),
        {"id": session_id, "org": org_id, "uid": user_id, "reason": reason, "at": at},
    )


def utcnow() -> datetime:
    return datetime.now(timezone.utc)
