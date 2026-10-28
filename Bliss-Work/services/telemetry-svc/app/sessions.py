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

from datetime import datetime, timezone

import uuid6
from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncSession

from crypto import cryptor
from .session_device import device_label, ip_prefix


async def open_or_touch(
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
) -> str:
    """Advance an existing session, or open one. Returns the session id.

    The caller owns the transaction and has already set the org RLS context.
    """
    sid = session_id or str(uuid6.uuid7())
    touch_params = {"id": sid, "org": org_id, "uid": user_id, "at": at, "active": active_ms, "idle": idle_ms}
    updated = await db.execute(_TOUCH_SESSION, touch_params)
    if updated.rowcount:
        return sid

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
    params = {
        "org": org_id, "uid": user_id, "source": source,
        "label": device_label(user_agent, source), "at": at,
        "active": active_ms, "idle": idle_ms, "prefix": ip_prefix(ip),
        "ip_enc": ip_enc, "ua_enc": ua_enc,
    }
    inserted = await db.execute(_INSERT_SESSION, {**params, "id": sid})
    if inserted.rowcount:
        return sid

    # Someone else's INSERT won the id we chose. Retry the touch against
    # whatever is there now: if it's the concurrent-beat case, their row is
    # open and this lands on it (no new session minted, no beat dropped); if
    # it's the sweeper-closed case, ended_at is already set, this matches
    # nothing, and we fall through to mint a new session exactly as before.
    retried = await db.execute(_TOUCH_SESSION, touch_params)
    if retried.rowcount:
        return sid

    sid = str(uuid6.uuid7())
    await db.execute(_INSERT_SESSION, {**params, "id": sid})
    return sid


_TOUCH_SESSION = text(
    """
    UPDATE user_sessions
       SET last_seen_at = GREATEST(last_seen_at, :at),
           active_ms    = active_ms + LEAST(
               GREATEST(CAST(:active AS bigint), 0),
               GREATEST(FLOOR(EXTRACT(EPOCH FROM (:at - last_seen_at)) * 1000), 0)::bigint
           ),
           idle_ms      = idle_ms + LEAST(
               GREATEST(CAST(:idle AS bigint), 0),
               GREATEST(
                   FLOOR(EXTRACT(EPOCH FROM (:at - last_seen_at)) * 1000)::bigint
                   - LEAST(
                       GREATEST(CAST(:active AS bigint), 0),
                       GREATEST(FLOOR(EXTRACT(EPOCH FROM (:at - last_seen_at)) * 1000), 0)::bigint
                   ),
                   0
               )
           )
     WHERE id = :id AND org_id = :org AND user_id = :uid AND ended_at IS NULL
    """
)


_INSERT_SESSION = text(
    """
    INSERT INTO user_sessions (
        id, org_id, user_id, source, device_label, started_at, last_seen_at,
        active_ms, idle_ms, ip_prefix, ip_enc, user_agent_enc)
    VALUES (:id, :org, :uid, :source, :label, :at, :at,
            :active, :idle, :prefix, :ip_enc, :ua_enc)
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
