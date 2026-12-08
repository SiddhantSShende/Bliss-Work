"""Pull the SERVER's record of who was in which call from messaging-svc.

Meeting time used to be something a client CLAIMED: a MEETING interval, accepted at
face value. A member could declare an hour of meetings, and a real meeting with the
client closed was invisible. messaging-svc already knows, authoritatively, when every
participant was in a call — it is the service that admits them to the room — and keeps a
ledger of continuous stints (its migration 0045, written by a trigger on the roster, so a
rejoin is a second stint rather than a lost gap). This module copies that ledger into
telemetrydb so the reconciler can use it (reconcile.py treats a stint as the highest-
ranked MEETING observation, and refuses MEETING from clients altogether).

Why a PULL, here, in the roller:
  * event_map.py's rule is that the Kafka consumer never calls another service; this is
    not per-message, it is one batched read per roll.
  * cursor + idempotent upsert means a missed run, a restart or a replayed page loses and
    duplicates nothing, and ordering across partitions does not matter.
  * the failure mode is honest: if messaging-svc is unreachable, meeting time stops
    growing and the state row says so. It never falls back to a client's claim.

The cursor is (updated_at, id). messaging-svc stamps updated_at with its TRANSACTION's
now(), so a long transaction can commit a stint timestamped before one the cursor has
already passed; every pull therefore starts `meeting_sync_overlap_s` behind the cursor.
That is safe because the upsert is idempotent and only ever moves a stint forward in
source_updated_at.
"""
from __future__ import annotations

import json
from datetime import datetime, timedelta

import httpx
from sqlalchemy import text

from .config import settings
from .db import session, set_bypass_rls
from .logging_setup import log

_TIMEOUT_SECONDS = 5.0
_ZERO_UUID = "00000000-0000-0000-0000-000000000000"

_client: httpx.AsyncClient | None = None


class MeetingSyncError(RuntimeError):
    """The feed could not be read (or was not configured)."""


def _shared_client() -> httpx.AsyncClient:
    global _client
    if _client is None:
        _client = httpx.AsyncClient(timeout=_TIMEOUT_SECONDS)
    return _client


async def close_client() -> None:
    global _client
    if _client is not None:
        await _client.aclose()
        _client = None


_READ_STATE = text("SELECT after_updated_at, after_id::text AS after_id, last_ok_at FROM meeting_sync_state WHERE id = 1")

_UPSERT = text(
    """
    INSERT INTO meeting_stints
        (stint_id, org_id, user_id, call_id, joined_at, left_at, source_updated_at, origin, synced_at)
    SELECT (x->>'id')::uuid, (x->>'orgId')::uuid, (x->>'userId')::uuid, (x->>'callId')::uuid,
           (x->>'joinedAt')::timestamptz, (x->>'leftAt')::timestamptz,
           (x->>'updatedAt')::timestamptz, COALESCE(x->>'origin', 'trigger'), now()
      FROM jsonb_array_elements(CAST(:j AS jsonb)) x
    ON CONFLICT (stint_id) DO UPDATE SET
        joined_at = EXCLUDED.joined_at, left_at = EXCLUDED.left_at,
        source_updated_at = EXCLUDED.source_updated_at, origin = EXCLUDED.origin, synced_at = now()
     WHERE EXCLUDED.source_updated_at >= meeting_stints.source_updated_at
    """
)

_RECORD_OK = text(
    """
    UPDATE meeting_sync_state
       SET after_updated_at = :au, after_id = CAST(:aid AS uuid), last_ok_at = now(),
           last_error = NULL, last_error_at = NULL, stints_total = stints_total + :n
     WHERE id = 1
    """
)

_RECORD_FAIL = text("UPDATE meeting_sync_state SET last_error = :e, last_error_at = now() WHERE id = 1")


def _parse(ts: str) -> datetime:
    return datetime.fromisoformat(ts.replace("Z", "+00:00"))


async def _fetch(after: datetime, after_id: str) -> tuple[list[dict], datetime, str]:
    """Every page from the cursor to the end of the feed (bounded). No DB transaction is open."""
    if not settings.messaging_internal_token:
        raise MeetingSyncError("MESSAGING_INTERNAL_TOKEN is not configured")
    url = f"{settings.messaging_internal_base.rstrip('/')}/internal/calls/stints"
    stints: list[dict] = []
    cur, cur_id = after, after_id
    for _ in range(settings.meeting_sync_max_pages):
        try:
            r = await _shared_client().get(
                url,
                params={"afterUpdatedAt": cur.isoformat(), "afterId": cur_id, "limit": settings.meeting_sync_page_size},
                headers={"X-Internal-Token": settings.messaging_internal_token},
            )
        except httpx.HTTPError as exc:
            raise MeetingSyncError(f"messaging-svc unreachable: {type(exc).__name__}") from None
        if r.status_code != 200:
            raise MeetingSyncError(f"messaging-svc answered {r.status_code}")
        try:
            body = r.json()
            page = body["stints"]
            nxt, nxt_id = _parse(body["nextUpdatedAt"]), str(body["nextId"])
            more = bool(body["hasMore"])
        except (ValueError, KeyError, TypeError):
            raise MeetingSyncError("messaging-svc returned a malformed page") from None
        stints.extend(page)
        cur, cur_id = nxt, nxt_id
        if not more:
            break
    return stints, cur, cur_id


async def sync_meeting_stints() -> int | None:
    """One pull. Returns stints written, or None if disabled/failed (failure is recorded
    in meeting_sync_state and logged; it never raises into the roller)."""
    if not settings.meeting_sync_enabled:
        return None
    try:
        async with session() as db:
            await set_bypass_rls(db)
            st = (await db.execute(_READ_STATE)).one()
        start = st.after_updated_at - timedelta(seconds=settings.meeting_sync_overlap_s)
        stints, cur, cur_id = await _fetch(start, _ZERO_UUID)
        async with session() as db:
            await set_bypass_rls(db)
            written = 0
            for i in range(0, len(stints), 500):
                chunk = stints[i : i + 500]
                await db.execute(_UPSERT, {"j": json.dumps(chunk)})
                written += len(chunk)
            # Never move the cursor backwards: an empty overlap read returns the cursor we sent.
            new_au = max(cur, st.after_updated_at)
            await db.execute(_RECORD_OK, {"au": new_au, "aid": cur_id if cur >= st.after_updated_at else st.after_id, "n": written})
            await db.commit()
        return written
    except MeetingSyncError as exc:
        log.warning("meeting_sync_failed", error=str(exc))
        await _record_failure(str(exc))
    except Exception as exc:  # noqa: BLE001 — a sync problem must never stop the roller
        log.warning("meeting_sync_failed", error=type(exc).__name__)
        await _record_failure(type(exc).__name__)
    return None


async def _record_failure(message: str) -> None:
    try:
        async with session() as db:
            await set_bypass_rls(db)
            await db.execute(_RECORD_FAIL, {"e": message[:300]})
            await db.commit()
    except Exception as exc:  # noqa: BLE001
        # The failure being recorded was already logged by the caller, and this path must never raise
        # into the roller. A failed write is still made visible instead of vanishing.
        log.warning("meeting_sync_failure_record_failed", error=type(exc).__name__)
