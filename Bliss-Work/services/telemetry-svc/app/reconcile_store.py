"""Reads activity_intervals (and session heartbeats), runs reconcile.py, and
stores the result as activity_daily's rec_* columns.

The reconciled numbers are DERIVED, recomputable from the stored intervals at any
time, and written into NEW columns only. A day that was never reconciled keeps
rec_* NULL and keeps reading its legacy columns, so nothing historical is ever
rewritten and the source attribution of old data is preserved as it was.
"""
from __future__ import annotations

import asyncio
import json
from datetime import date, datetime, timedelta, timezone

from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncSession

from .activity_model import MAX_DURATION_MS
from .config import settings
from .anomaly import detect, uncorroborated_ms
from .reconcile import Iv, Totals, day_window, reconcile, summarize

# Users per query when rolling up a whole day: bounds memory regardless of org size.
_CHUNK = 25
# Heartbeat coverage is the server's own inference, not an observation, so it is
# the weakest thing that can say anything about a minute: "connected, unobserved".
_SERVER_CONFIDENCE = 20
# The call roster is the authority on who was in a call.
_MEETING_CONFIDENCE = 95


def _ms(dt: datetime) -> int:
    return int(dt.timestamp() * 1000)


def _dt(ms: int) -> datetime:
    return datetime.fromtimestamp(ms / 1000, tz=timezone.utc)


def _rows_to_intervals(
    interval_rows, session_rows, stint_rows=(), open_until: datetime | None = None
) -> dict[tuple[str, str], list[Iv]]:
    out: dict[tuple[str, str], list[Iv]] = {}
    for r in interval_rows:
        out.setdefault((str(r.org_id), str(r.user_id)), []).append(
            Iv(
                source=r.source, state=r.state, start=_ms(r.started_at), end=_ms(r.ended_at),
                device=str(r.device_id) if r.device_id else None,
                session=str(r.session_id) if r.session_id else None,
                confidence=int(r.confidence), task=str(r.task_id) if r.task_id else None,
                reason=r.reason,
                # Never read from the client's evidence: meeting time is the SERVER's
                # (below). A stored `meeting` token on an old row carries no authority.
                meeting=False,
            )
        )
    for r in session_rows:
        # Only users who have intervals are reconciled; a session adds the
        # "connected but unobserved" floor under them.
        key = (str(r.org_id), str(r.user_id))
        if key in out and r.stop > r.started_at:
            out[key].append(
                Iv(
                    source="server_derived", state="UNKNOWN", start=_ms(r.started_at), end=_ms(r.stop),
                    device=str(r.device_id) if r.device_id else None, session=str(r.id),
                    confidence=_SERVER_CONFIDENCE,
                )
            )
    # Meeting stints are an overlay on people who ARE reconciled; they never create a
    # reconciled day on their own (that would swap a legacy day's figures for ones that
    # know nothing but meetings).
    cap = timedelta(hours=settings.meeting_stint_max_hours)
    for r in stint_rows:
        key = (str(r.org_id), str(r.user_id))
        if key not in out:
            continue
        if r.left_at is not None:
            end = r.left_at
        elif open_until is not None:
            # Still in the call as of the last successful pull — and no further.
            end = min(open_until, r.joined_at + cap)
        else:
            continue
        if end > r.joined_at:
            out[key].append(
                Iv(source="server_meeting", state="MEETING", start=_ms(r.joined_at), end=_ms(end),
                   device="~meeting", confidence=_MEETING_CONFIDENCE)
            )
    return out


# `org_id = :org AND user_id = ANY(:uids)`, not a join against a jsonb list of pairs:
# the planner cannot see how many rows a jsonb_array_elements subquery yields, guessed
# "one", and walked the whole org's intervals for the day by started_at (measured:
# ~270 ms for ONE member of a 1,000-person org, growing with the org). With plain
# equality on the leading columns it uses idx_intervals_user_time and touches only
# the requested people's rows.
_INTERVALS_FOR_USERS = text(
    """
    SELECT org_id, user_id, device_id, session_id, source, state, started_at, ended_at,
           confidence, evidence, reason, task_id, received_at
      FROM activity_intervals
     WHERE org_id = :org AND user_id = ANY(CAST(:uids AS uuid[]))
       AND started_at >= :lo AND started_at < :hi AND ended_at > :s
    """
)

_STINTS_FOR_USERS = text(
    """
    SELECT org_id, user_id, joined_at, left_at
      FROM meeting_stints
     WHERE org_id = :org AND user_id = ANY(CAST(:uids AS uuid[]))
       AND joined_at < :hi AND COALESCE(left_at, :open_until) > :s
    """
)

_COUNTERS_FOR_USERS = text(
    """
    SELECT org_id, user_id, accepted, rejected, quota_hits FROM activity_ingest_counters
     WHERE org_id = :org AND user_id = ANY(CAST(:uids AS uuid[])) AND day = :day
    """
)

# People whose device id is ALSO registered to someone else in the same organisation.
_SHARED_DEVICES = text(
    """
    SELECT d.org_id, d.user_id, count(*) AS n
      FROM activity_devices d
     WHERE d.org_id = :org AND d.user_id = ANY(CAST(:uids AS uuid[]))
       AND EXISTS (SELECT 1 FROM activity_devices o
                    WHERE o.org_id = d.org_id AND o.device_id = d.device_id AND o.user_id <> d.user_id)
     GROUP BY d.org_id, d.user_id
    """
)

_SESSIONS_FOR_USERS = text(
    """
    SELECT org_id, user_id, id, device_id, started_at, COALESCE(ended_at, last_seen_at) AS stop
      FROM user_sessions
     WHERE org_id = :org AND user_id = ANY(CAST(:uids AS uuid[]))
       AND started_at < :hi AND COALESCE(ended_at, last_seen_at) > :s
    """
)


async def _fetch(db: AsyncSession, pairs: list[tuple[str, str]], w0: int, w1: int, day: date):
    by_org: dict[str, list[str]] = {}
    for org, user in pairs:
        by_org.setdefault(org, []).append(user)
    intervals, sessions, stints, counters, shared = [], [], [], [], []
    open_until = (await db.execute(text("SELECT last_ok_at FROM meeting_sync_state WHERE id = 1"))).scalar()
    for org, uids in by_org.items():
        params = {
            "org": org, "uids": uids, "s": _dt(w0), "hi": _dt(w1),
            # An interval overlapping the window started at most MAX_DURATION before it.
            "lo": _dt(w0 - MAX_DURATION_MS),
        }
        intervals += (await db.execute(_INTERVALS_FOR_USERS, params)).all()
        sessions += (
            await db.execute(_SESSIONS_FOR_USERS, {k: params[k] for k in ("org", "uids", "s", "hi")})
        ).all()
        stints += (
            await db.execute(_STINTS_FOR_USERS, {**{k: params[k] for k in ("org", "uids", "s", "hi")},
                                                 "open_until": open_until or params["s"]})
        ).all()
        counters += (await db.execute(_COUNTERS_FOR_USERS, {"org": org, "uids": uids, "day": day})).all()
        shared += (await db.execute(_SHARED_DEVICES, {"org": org, "uids": uids})).all()
    return intervals, sessions, stints, open_until, counters, shared


_DAY_MS = 24 * 3_600_000


def _meta(interval_rows) -> dict[tuple[str, str], dict]:
    """Per person: the facts anomaly detection needs that the reconciled timeline cannot carry."""
    meta: dict[tuple[str, str], dict] = {}
    for r in interval_rows:
        if r.source != "cursor_primary":
            continue
        m = meta.setdefault((str(r.org_id), str(r.user_id)), {"late_ms": 0, "devices": set()})
        if r.state in ("ACTIVE", "FOCUS") and r.device_id:
            m["devices"].add(str(r.device_id))
        if (r.received_at - r.ended_at).total_seconds() * 1000 > _DAY_MS:
            m["late_ms"] += _ms(r.ended_at) - _ms(r.started_at)
    return meta


def _compute(intervals, sessions, stints, open_until, counters, shared, w0: int, w1: int) -> dict[tuple[str, str], Totals]:
    """Pure CPU: rows → intervals → sweep → totals → indicators, per person."""
    meta = _meta(intervals)
    ctr = {(str(r.org_id), str(r.user_id)): r for r in counters}
    shr = {(str(r.org_id), str(r.user_id)): int(r.n) for r in shared}
    out: dict[tuple[str, str], Totals] = {}
    for key, ivs in _rows_to_intervals(intervals, sessions, stints, open_until).items():
        segs = reconcile(ivs, w0, w1)
        t = summarize(segs, settings.rollup_timezone)
        cur = [(s.start, s.end) for s in segs if s.source == "cursor_primary" and s.state in ("ACTIVE", "FOCUS")]
        conn = [(i.start, i.end) for i in ivs if i.source == "server_derived"]
        m = meta.get(key, {"late_ms": 0, "devices": set()})
        c = ctr.get(key)
        t.anomalies = [
            i.as_json()
            for i in detect(
                segments=segs, totals=t,
                cursor_active_ms=sum(e - s for s, e in cur),
                uncorroborated_active_ms=uncorroborated_ms(cur, conn),
                late_bulk_ms=m["late_ms"], active_devices=len(m["devices"]), shared_devices=shr.get(key, 0),
                accepted=int(c.accepted) if c else 0, rejected=int(c.rejected) if c else 0,
                quota_hits=int(c.quota_hits) if c else 0,
            )
        ]
        out[key] = t
    return out


async def _load(db: AsyncSession, pairs: list[tuple[str, str]], w0: int, w1: int, day: date) -> dict[tuple[str, str], Totals]:
    intervals, sessions, stints, open_until, counters, shared = await _fetch(db, pairs, w0, w1, day)
    # Off the event loop. The sweep is ~3–30 ms of pure Python per person-day; a
    # roll over a whole org on the loop measured a 1.4 s stall for every other
    # request (the GIL still shares time with the worker, but in slices, not blocks).
    return await asyncio.to_thread(_compute, intervals, sessions, stints, open_until, counters, shared, w0, w1)


async def reconcile_user_day(db: AsyncSession, org_id: str, user_id: str, day: date) -> Totals | None:
    """One person's reconciled day, computed live from the stored intervals.
    None when they have no intervals that day (nothing to reconcile)."""
    w0, w1 = day_window(day, settings.rollup_timezone)
    return (await _load(db, [(org_id, user_id)], w0, w1, day)).get((org_id, user_id))


async def reconcile_users_day(
    db: AsyncSession, org_id: str, user_ids: list[str], day: date
) -> dict[str, Totals]:
    """Batched reconcile_user_day for an org's members (one pair of queries)."""
    if not user_ids:
        return {}
    w0, w1 = day_window(day, settings.rollup_timezone)
    totals = await _load(db, [(org_id, u) for u in user_ids], w0, w1, day)
    return {u: t for (_, u), t in totals.items()}


_DAY_USERS = text(
    """
    SELECT DISTINCT org_id, user_id FROM activity_intervals
     WHERE started_at >= :lo AND started_at < :hi AND ended_at > :s
     ORDER BY org_id, user_id
    """
)

_UPSERT_REC = text(
    """
    INSERT INTO activity_daily (
        org_id, user_id, day,
        rec_active_ms, rec_idle_ms, rec_away_ms, rec_meeting_ms, rec_task_active_ms,
        rec_unknown_ms, rec_online_ms, rec_by_source, rec_by_hour, rec_by_task, rec_anomalies,
        reconciled_at, computed_at)
    VALUES (
        :org, :uid, :day,
        :active, :idle, :away, :meeting, :task_active,
        :unknown, :online, CAST(:by_source AS jsonb), CAST(:by_hour AS jsonb), CAST(:by_task AS jsonb), CAST(:anomalies AS jsonb),
        now(), now())
    ON CONFLICT (org_id, user_id, day) DO UPDATE SET
        rec_active_ms      = EXCLUDED.rec_active_ms,
        rec_idle_ms        = EXCLUDED.rec_idle_ms,
        rec_away_ms        = EXCLUDED.rec_away_ms,
        rec_meeting_ms     = EXCLUDED.rec_meeting_ms,
        rec_task_active_ms = EXCLUDED.rec_task_active_ms,
        rec_unknown_ms     = EXCLUDED.rec_unknown_ms,
        rec_online_ms      = EXCLUDED.rec_online_ms,
        rec_by_source      = EXCLUDED.rec_by_source,
        rec_by_hour        = EXCLUDED.rec_by_hour,
        rec_by_task        = EXCLUDED.rec_by_task,
        rec_anomalies      = EXCLUDED.rec_anomalies,
        reconciled_at      = now()
    """
)


def online_ms(t: Totals) -> int:
    """Every observed instant once: the union that replaces the summed online_ms."""
    return sum(ms for per_state in t.by_source.values() for ms in per_state.values())


async def _write(db: AsyncSession, org: str, user: str, day: date, t: Totals) -> None:
    await db.execute(
        _UPSERT_REC,
        {
            "org": org, "uid": user, "day": day,
            "active": t.active_ms, "idle": t.idle_ms, "away": t.away_ms,
            "meeting": t.meeting_ms, "task_active": t.task_active_ms,
            "unknown": t.unknown_ms, "online": online_ms(t),
            "by_source": json.dumps(t.by_source),
            "by_hour": json.dumps({str(h): ms for h, ms in enumerate(t.by_hour) if ms}),
            "by_task": json.dumps(dict(sorted(t.by_task.items(), key=lambda kv: -kv[1])[:20])),
            "anomalies": json.dumps(t.anomalies),
        },
    )


async def rollup_reconciled(db: AsyncSession, day: date) -> int:
    """Reconcile every person who has intervals on `day`. Runs under bypass RLS
    (it spans orgs), after the legacy rollups. Idempotent upsert. Returns how
    many person-days were written."""
    w0, w1 = day_window(day, settings.rollup_timezone)
    pairs = [
        (str(r.org_id), str(r.user_id))
        for r in (
            await db.execute(_DAY_USERS, {"lo": _dt(w0 - MAX_DURATION_MS), "hi": _dt(w1), "s": _dt(w0)})
        ).all()
    ]
    written = 0
    for i in range(0, len(pairs), _CHUNK):
        chunk = pairs[i : i + _CHUNK]
        for (org, user), t in (await _load(db, chunk, w0, w1, day)).items():
            await _write(db, org, user, day, t)
            written += 1
    return written


# Person-days whose intervals arrived AFTER their day was last reconciled. The server
# accepts intervals up to 7 days old (a laptop closed over a weekend delivers Friday's on
# Monday), but the periodic roller only revisits today and yesterday, so without this those
# intervals were stored and never counted (found in Phase 7: 30 min shown instead of 60).
# Exact, not time-windowed, apart from `since`, which only bounds the index range scanned.
_LATE = text(
    """
    SELECT i.org_id, i.user_id, (i.started_at AT TIME ZONE :tz)::date AS day
      FROM activity_intervals i
      JOIN activity_daily a
        ON a.org_id = i.org_id AND a.user_id = i.user_id
       AND a.day = (i.started_at AT TIME ZONE :tz)::date
     WHERE i.received_at > :since
       AND a.reconciled_at IS NOT NULL AND a.reconciled_at < i.received_at
       -- Never re-reconcile a day whose derived rows may already be pruned: the recompute would
       -- see less input than the original did and overwrite a complete day with a smaller one.
       AND i.started_at > now() - make_interval(days => :keep)
     GROUP BY 1, 2, 3
    """
)


async def rollup_late(db: AsyncSession, since: datetime) -> int:
    """Re-reconcile person-days that received intervals after they were reconciled.
    `since` is how far back to look for such arrivals (the caller's roll interval,
    with margin). Returns person-days rewritten."""
    by_day: dict[date, list[tuple[str, str]]] = {}
    for r in (await db.execute(_LATE, {"since": since, "tz": settings.rollup_timezone,
                                      "keep": min(settings.derived_interval_retention_days, settings.interval_retention_days) - 1})).all():
        by_day.setdefault(r.day, []).append((str(r.org_id), str(r.user_id)))
    written = 0
    for day, pairs in by_day.items():
        w0, w1 = day_window(day, settings.rollup_timezone)
        for i in range(0, len(pairs), _CHUNK):
            for (org, user), t in (await _load(db, pairs[i : i + _CHUNK], w0, w1, day)).items():
                await _write(db, org, user, day, t)
                written += 1
    return written
