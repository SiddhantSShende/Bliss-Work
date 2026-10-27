"""DB-querying helpers for the analytics routes.

Split out of `analytics.py`: everything here issues a query; the pure
DTO/date helpers live in `analytics_dto.py`.
"""
from __future__ import annotations

from datetime import date

from sqlalchemy import text

from ..config import settings
from ..schemas import DayBucket, NamedCount, SummaryDTO
from .analytics_dto import _day_bounds, _summary_from_rollup, _today

_LIVE_SESSION_TOTALS = text(
    """
    WITH spans AS (
        SELECT user_id, active_ms, idle_ms,
               GREATEST(
                   EXTRACT(EPOCH FROM (
                       LEAST(COALESCE(ended_at, now()), :end)
                       - GREATEST(started_at, :start)
                   )) * 1000,
                   0
               ) AS day_online_ms,
               GREATEST(
                   EXTRACT(EPOCH FROM (COALESCE(ended_at, now()) - started_at)) * 1000,
                   1
               ) AS total_online_ms
          FROM user_sessions
         WHERE org_id = :org AND user_id = ANY(:uids)
           AND started_at < :end
           AND COALESCE(ended_at, now()) >= :start
    )
    SELECT user_id,
           COALESCE(SUM(active_ms * day_online_ms / total_online_ms), 0)::bigint AS a,
           COALESCE(SUM(idle_ms * day_online_ms / total_online_ms), 0)::bigint AS i,
           COUNT(*) AS n,
           COALESCE(SUM(day_online_ms), 0)::bigint AS o
      FROM spans
     GROUP BY user_id
    """
)


async def _summary_for(
    db, org_id: str, user_id: str, start: date, end: date
) -> SummaryDTO:
    rows = (
        await db.execute(
            text(
                """
                SELECT day, active_ms, idle_ms, online_ms, sessions_count, events_count,
                       by_surface, by_action, by_hour
                  FROM activity_daily
                 WHERE org_id = :org AND user_id = :uid AND day BETWEEN :s AND :e
                 ORDER BY day
                """
            ),
            {"org": org_id, "uid": user_id, "s": start, "e": end},
        )
    ).all()

    today = _today()
    live = await _today_live(db, org_id, user_id, today) if start <= today <= end else None
    apps = await _top_apps(db, org_id, user_id, start, end)

    return _summary_from_rollup(user_id, start, end, rows, live, apps=apps)


async def _top_apps(db, org_id: str, user_id: str, start: date, end: date) -> list[NamedCount]:
    """The member's most-used desktop applications over [start, end].

    Straight from the `app.focus` spans the desktop beacons (the same rows the
    Outside Activity timeline lists), so the two views can never disagree. Spans,
    not a rollup: the nightly job keeps no per-application totals, and a range is
    bounded by raw retention (90 days) here. `target_id` is the executable name,
    held in the clear so this GROUP BY is possible; grouped case-insensitively so
    `EXCEL.EXE` and `excel.exe` are one application. BlissWork's own window is
    in-app time and is left out (see settings.in_app_executables).
    """
    day_start, _ = _day_bounds(start)
    _, day_end = _day_bounds(end)
    rows = (
        await db.execute(
            text(
                "SELECT lower(target_id) k, MAX(target_id) label, "
                "COALESCE(SUM(duration_ms), 0) ms, COUNT(*) n "
                "FROM activity_events "
                "WHERE org_id = :org AND user_id = :uid "
                "AND occurred_at >= :s AND occurred_at < :e "
                "AND action = 'app.focus' AND target_kind = 'app' AND target_id IS NOT NULL "
                "AND lower(target_id) <> ALL(CAST(:in_app AS text[])) "
                "GROUP BY lower(target_id) ORDER BY ms DESC, k LIMIT 10"
            ),
            {"org": org_id, "uid": user_id, "s": day_start, "e": day_end,
             "in_app": settings.in_app_executable_names},
        )
    ).all()
    return [NamedCount(key=r.k, label=r.label, valueMs=int(r.ms or 0), count=int(r.n or 0)) for r in rows]


async def _daily_rows_by_user(
    db, org_id: str, user_ids: list[str], start: date, end: date
) -> dict[str, list]:
    """Every activity_daily row for ALL given users, in ONE query, grouped in
    Python by user_id — the org_summary equivalent of _summary_for's per-user
    fetch above. Same shape as roster()'s single GROUP BY query
    (routes/timeline.py): one round trip regardless of member count, instead
    of one per member.
    """
    if not user_ids:
        return {}
    rows = (
        await db.execute(
            text(
                """
                SELECT user_id, day, active_ms, idle_ms, online_ms, sessions_count,
                       events_count, by_surface, by_action, by_hour
                  FROM activity_daily
                 WHERE org_id = :org AND user_id = ANY(:uids) AND day BETWEEN :s AND :e
                 ORDER BY user_id, day
                """
            ),
            {"org": org_id, "uids": user_ids, "s": start, "e": end},
        )
    ).all()
    by_user: dict[str, list] = {}
    for r in rows:
        by_user.setdefault(str(r.user_id), []).append(r)
    return by_user


async def _today_live_batch(
    db, org_id: str, user_ids: list[str], today: date
) -> dict[str, DayBucket]:
    """Batched _today_live: today's totals for ALL given users from the live
    tables, in the two GROUP BY queries this needs (sessions, events) instead
    of up to 2*N single-user queries.

    A user only gets an entry when GROUP BY actually emits a row for them,
    which — same as _today_live's own `not s.n and not (e and e.n)` check —
    only happens when they have at least one matching session or event today.
    """
    if not user_ids:
        return {}
    start, end = _day_bounds(today)
    session_rows = (
        await db.execute(
            _LIVE_SESSION_TOTALS,
            {"org": org_id, "uids": user_ids, "start": start, "end": end},
        )
    ).all()
    event_rows = (
        await db.execute(
            text(
                "SELECT user_id, COUNT(*) n FROM activity_events "
                "WHERE org_id = :org AND user_id = ANY(:uids) "
                "AND occurred_at >= :s AND occurred_at < :e "
                "GROUP BY user_id"
            ),
            {"org": org_id, "uids": user_ids, "s": start, "e": end},
        )
    ).all()

    events_by_user = {str(r.user_id): int(r.n or 0) for r in event_rows}
    live: dict[str, DayBucket] = {}
    for r in session_rows:
        uid = str(r.user_id)
        live[uid] = DayBucket(
            day=today.isoformat(), activeMs=int(r.a or 0), idleMs=int(r.i or 0),
            onlineMs=int(r.o or 0), sessions=int(r.n or 0), events=events_by_user.get(uid, 0),
        )
    for uid, n in events_by_user.items():
        if uid not in live:
            live[uid] = DayBucket(day=today.isoformat(), events=n)
    return live


async def _today_live(db, org_id: str, user_id: str, today: date) -> DayBucket | None:
    """Today's totals straight from the live tables (no rollup exists yet)."""
    start, end = _day_bounds(today)
    session_rows = (
        await db.execute(
            _LIVE_SESSION_TOTALS,
            {"org": org_id, "uids": [user_id], "start": start, "end": end},
        )
    ).all()
    s = session_rows[0] if session_rows else None
    e = (
        await db.execute(
            text(
                "SELECT COUNT(*) n FROM activity_events "
                "WHERE org_id = :org AND user_id = :uid "
                "AND occurred_at >= :s AND occurred_at < :e"
            ),
            {"org": org_id, "uid": user_id, "s": start, "e": end},
        )
    ).first()
    if s is None or (not s.n and not (e and e.n)):
        return None
    return DayBucket(
        day=today.isoformat(), activeMs=int(s.a or 0), idleMs=int(s.i or 0),
        onlineMs=int(s.o or 0), sessions=int(s.n or 0), events=int(e.n if e else 0),
    )
