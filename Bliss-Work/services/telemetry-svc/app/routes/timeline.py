"""Per-member timeline, sessions, and the live roster.

Query/time helpers live in `timeline_helpers.py`.
"""
from __future__ import annotations

from datetime import datetime, timedelta

from fastapi import APIRouter, Depends, HTTPException, Query, status
from sqlalchemy import text

from ..auth import Principal, require_principal
from ..config import settings
from ..cursor import decode_cursor, encode_cursor
from ..db import session, set_org_context
from ..ingest import NON_EVENT_ACTIONS, SECURITY_MIRROR_ACTIONS
from ..schemas import (
    MemberActivityDTO,
    SessionDTO,
    SessionPage,
    TimelineEntry,
    TimelinePage,
)
from .analytics_dto import _today
from .subject import require_admin, resolve_subject
from .timeline_helpers import (
    _detail,
    _last_auth_actions,
    _now,
    _start_of_today,
    _state,
    _visible_floor,
)

router = APIRouter(prefix="/telemetry", tags=["telemetry"])

# The timeline's "Outside Activity" filter: what the person's desktop saw them do
# OUTSIDE BlissWork. It is a view over stored rows, not a stored category — no
# row carries it, and ingestion is untouched. A single `category` cannot express
# it: `app.focus` is stored as 'app', but the focus/blur/idle readings are
# stored as 'engagement', the same category as sending a message. So the filter
# is the 'app' category plus these stable action verbs (the ones the client's
# activityLabels names: an application in front, switched away from / came back
# to BlissWork, and the in-window and OS-level idle spans).
OUTSIDE_FILTER = "outside"
OUTSIDE_ACTIONS = frozenset({"app.focus", "blur", "focus", "idle.start", "idle.end", "os.idle"})


def iso_z(dt: datetime | None) -> str | None:
    if dt is None:
        return None
    return dt.strftime("%Y-%m-%dT%H:%M:%S.%f")[:-3] + "Z"


@router.get("/members", response_model=list[MemberActivityDTO])
async def roster(principal: Principal = Depends(require_principal)) -> list[MemberActivityDTO]:
    """Who is here right now, and how much they have worked today.

    Returns user ids only — this service holds no names. The client joins against
    the directory it already caches, which is also what keeps a member who was
    removed from the org out of the roster without this service having to know
    anything about membership.
    """
    require_admin(principal)
    async with session() as db:
        await set_org_context(db, principal.org_id)
        rows = (
            await db.execute(
                text(
                    """
                    SELECT user_id,
                           MAX(last_seen_at)                                    AS last_seen_at,
                           BOOL_OR(ended_at IS NULL)                            AS has_open,
                           SUM(active_ms) FILTER (WHERE started_at >= :today)   AS today_active,
                           SUM(active_ms) FILTER (WHERE started_at >= :week)    AS week_active,
                           COUNT(*)       FILTER (WHERE started_at >= :today)   AS sessions_today
                      FROM user_sessions
                     WHERE org_id = :org AND started_at >= :week
                     GROUP BY user_id
                    """
                ),
                {
                    "org": principal.org_id,
                    "today": _start_of_today(),
                    # Was a hardcoded 7. Same number, but now the SAME number as
                    # every other visibility bound, so changing the policy is
                    # one edit rather than a hunt.
                    "week": _visible_floor(),
                },
            )
        ).all()

        logins = await _last_auth_actions(db, principal.org_id)
        reconciled = await _reconciled_active(db, principal.org_id)

    out: list[MemberActivityDTO] = []
    for r in rows:
        last_login, last_logout = logins.get(str(r.user_id), (None, None))
        today_active, week_active = int(r.today_active or 0), int(r.week_active or 0)
        rec = reconciled.get(str(r.user_id))
        if rec is not None:
            # Reconciled figures replace the summed session counters, which count
            # a second open device twice. A member with no reconciled day keeps
            # the legacy numbers, as they always were.
            week_active = rec[1]
            if rec[0] is not None:
                today_active = rec[0]
        out.append(
            MemberActivityDTO(
                userId=str(r.user_id),
                state=_state(bool(r.has_open), r.last_seen_at),
                lastSeenAt=iso_z(r.last_seen_at),
                lastLoginAt=iso_z(last_login),
                lastLogoutAt=iso_z(last_logout),
                todayActiveMs=today_active,
                last7dActiveMs=week_active,
                sessionsToday=int(r.sessions_today or 0),
            )
        )
    return out


async def _reconciled_active(db, org_id: str) -> dict[str, tuple[int | None, int]]:
    """Per member: (today's reconciled active ms or None, the last 7 days' active
    ms with each reconciled day read from its reconciled figure). Only members
    with at least one reconciled day in the window appear."""
    today = _today()
    rows = (
        await db.execute(
            text(
                """
                SELECT user_id,
                       SUM(CASE WHEN reconciled_at IS NOT NULL THEN rec_active_ms ELSE active_ms END)
                           AS week_active,
                       SUM(rec_active_ms) FILTER (WHERE day = :today AND reconciled_at IS NOT NULL)
                           AS today_active,
                       BOOL_OR(reconciled_at IS NOT NULL) AS any_rec
                  FROM activity_daily
                 WHERE org_id = :org AND day BETWEEN :week AND :today
                 GROUP BY user_id
                """
            ),
            {"org": org_id, "today": today, "week": today - timedelta(days=settings.visible_window_days - 1)},
        )
    ).all()
    return {
        str(r.user_id): (None if r.today_active is None else int(r.today_active), int(r.week_active or 0))
        for r in rows
        if r.any_rec
    }


@router.get("/members/{user_id}/timeline", response_model=TimelinePage)
async def timeline(
    user_id: str,
    cursor: str | None = Query(default=None, max_length=128),
    limit: int = Query(default=50, ge=1, le=200),
    category: str | None = Query(default=None, max_length=32),
    principal: Principal = Depends(require_principal),
) -> TimelinePage:
    """One member's activity, newest first.

    `category` is a stored category, or the `outside` view (see OUTSIDE_FILTER).

    Keyset-paginated on (occurred_at DESC, id DESC) — the same tuple the index is
    built on. OFFSET would be wrong here for a reason that shows up immediately
    in use: activity arrives continuously at the head of this list, so every new
    event shifts the page boundary and the reader sees rows twice.
    """
    subject = resolve_subject(principal, user_id)
    before: tuple[datetime, str] | None = None
    if cursor is not None:
        try:
            before = decode_cursor(cursor)
        except ValueError:
            raise HTTPException(
                status.HTTP_400_BAD_REQUEST, "malformed cursor"
            ) from None
    outside = category == OUTSIDE_FILTER
    if outside:
        category = None

    async with session() as db:
        await set_org_context(db, principal.org_id)
        rows = (
            await db.execute(
                text(
                    """
                    SELECT id, occurred_at, source, category, action, surface,
                           target_kind, target_id, duration_ms, detail_enc
                      FROM activity_events
                     WHERE org_id = :org AND user_id = :uid
                       -- Only the visible window is browsable; older events are
                       -- retained but not served here. See _visible_floor.
                       AND occurred_at >= :floor
                       -- Liveness beats are not activity and are no longer
                       -- written (see NON_EVENT_ACTIONS), but rows from before
                       -- that are still inside the visible window and inside
                       -- retention. Excluded here so the timeline reads the
                       -- same before and after the old rows age out.
                       AND NOT (action = ANY(CAST(:hidden AS text[])))
                       -- CAST every nullable parameter: on the first page both
                       -- cursor values are NULL, and asyncpg cannot infer a type
                       -- for a parameter that only ever appears against NULL —
                       -- it raises AmbiguousParameterError rather than guessing.
                       AND (CAST(:cur_at AS timestamptz) IS NULL
                            OR (occurred_at, id) < (CAST(:cur_at AS timestamptz), CAST(:cur_id AS uuid)))
                       AND (CAST(:category AS text) IS NULL OR category = :category)
                       -- The security record of a file open/download is the same
                       -- act as the engagement row already in this list, so only
                       -- the Security view shows it; everywhere else it would read
                       -- as every file opened twice.
                       AND (NOT (action = ANY(CAST(:mirror AS text[])))
                            OR CAST(:category AS text) = 'security')
                       AND (NOT CAST(:outside AS boolean)
                            OR category = 'app'
                            OR action = ANY(CAST(:outside_actions AS text[])))
                       -- BlissWork's own window is reported as an app too, but
                       -- time in it is in-app activity, not outside.
                       AND NOT (CAST(:outside AS boolean)
                                AND action = 'app.focus'
                                AND lower(COALESCE(target_id, '')) = ANY(CAST(:in_app AS text[])))
                     ORDER BY occurred_at DESC, id DESC
                     LIMIT :lim
                    """
                ),
                {
                    "org": principal.org_id, "uid": subject,
                    "cur_at": before[0] if before else None,
                    "cur_id": before[1] if before else None,
                    "category": category, "lim": limit + 1,
                    "outside": outside, "outside_actions": sorted(OUTSIDE_ACTIONS),
                    "in_app": settings.in_app_executable_names,
                    "floor": _visible_floor(),
                    "hidden": sorted(NON_EVENT_ACTIONS),
                    "mirror": sorted(SECURITY_MIRROR_ACTIONS),
                },
            )
        ).all()
        page = rows[:limit]
        entries = [
            TimelineEntry(
                id=str(r.id),
                occurredAt=iso_z(r.occurred_at) or "",
                source=r.source,
                category=r.category,
                action=r.action,
                surface=r.surface,
                targetKind=r.target_kind,
                targetId=r.target_id,
                durationMs=r.duration_ms,
                detail=await _detail(db, principal.org_id, r.detail_enc),
            )
            for r in page
        ]

    return TimelinePage(
        entries=entries,
        nextCursor=(
            encode_cursor(page[-1].occurred_at, str(page[-1].id))
            if len(rows) > limit and page
            else None
        ),
    )


@router.get("/members/{user_id}/sessions", response_model=SessionPage)
async def sessions_for(
    user_id: str,
    cursor: str | None = Query(default=None, max_length=128),
    limit: int = Query(default=25, ge=1, le=100),
    principal: Principal = Depends(require_principal),
) -> SessionPage:
    subject = resolve_subject(principal, user_id)
    before: tuple[datetime, str] | None = None
    if cursor is not None:
        try:
            before = decode_cursor(cursor)
        except ValueError:
            raise HTTPException(status.HTTP_400_BAD_REQUEST, "malformed cursor")

    async with session() as db:
        await set_org_context(db, principal.org_id)
        rows = (
            await db.execute(
                text(
                    """
                    SELECT id, source, device_label, started_at, last_seen_at,
                           ended_at, end_reason, active_ms, idle_ms, ip_prefix
                      FROM user_sessions
                     WHERE org_id = :org AND user_id = :uid
                       -- Same visibility window as the timeline. See _visible_floor.
                       AND started_at >= :floor
                       AND (CAST(:cur_at AS timestamptz) IS NULL
                            OR (started_at, id) < (CAST(:cur_at AS timestamptz), CAST(:cur_id AS uuid)))
                     ORDER BY started_at DESC, id DESC
                     LIMIT :lim
                    """
                ),
                {
                    "org": principal.org_id, "uid": subject,
                    "cur_at": before[0] if before else None,
                    "cur_id": before[1] if before else None,
                    "lim": limit + 1,
                    "floor": _visible_floor(),
                },
            )
        ).all()
    page = rows[:limit]
    return SessionPage(
        sessions=[
            SessionDTO(
                id=str(r.id), source=r.source, deviceLabel=r.device_label,
                startedAt=iso_z(r.started_at) or "", lastSeenAt=iso_z(r.last_seen_at) or "",
                endedAt=iso_z(r.ended_at), endReason=r.end_reason,
                activeMs=int(r.active_ms or 0), idleMs=int(r.idle_ms or 0),
                ipPrefix=r.ip_prefix,
            )
            for r in page
        ],
        nextCursor=(
            encode_cursor(page[-1].started_at, str(page[-1].id))
            if len(rows) > limit and page
            else None
        ),
    )

