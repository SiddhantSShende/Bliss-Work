"""Aggregates: per-member summary, org-wide summary, and the .xlsx export feed.

Reads the daily rollups, then tops up TODAY from the raw stream — today has not
been rolled up yet (the job runs at 01:30 for the previous day), and a dashboard
that showed nothing until tomorrow would be useless on the day anyone actually
looks at it. Every other day inside the retention window is guaranteed to have a
rollup, because the prune job refuses to drop a day that was never rolled up.

DB-querying helpers live in `analytics_sql.py`; pure date/DTO helpers live in
`analytics_dto.py`.
"""
from __future__ import annotations

from fastapi import APIRouter, Depends, Query, Request, Response
from sqlalchemy import text

from ..auth import Principal, require_principal
from ..config import settings
from ..db import session, set_org_context
from ..rate_limit import limiter
from ..schemas import ExportRow, OrgSummaryDTO, SummaryDTO
from .analytics_dto import _day_bounds, _iso, _merge_days, _range, _today, _top_key
from .analytics_sql import (
    _LIVE_SESSION_TOTALS,
    _daily_rows_by_user,
    _summary_for,
    _summary_from_rollup,
    _today_live,
    _today_live_batch,
)
from .subject import require_admin, resolve_subject

router = APIRouter(prefix="/telemetry", tags=["analytics"])

# One call must never be able to scan the whole history. 20k rollup rows is ~2
# years for a 30-person org, which is far past what a spreadsheet is useful for.
MAX_EXPORT_ROWS = 20_000


@router.get("/members/{user_id}/summary", response_model=SummaryDTO)
async def member_summary(
    user_id: str,
    from_: str | None = Query(default=None, alias="from"),
    to: str | None = Query(default=None),
    principal: Principal = Depends(require_principal),
) -> SummaryDTO:
    subject = resolve_subject(principal, user_id)
    start, end = _range(from_, to)
    async with session() as db:
        await set_org_context(db, principal.org_id)
        return await _summary_for(db, principal.org_id, subject, start, end)


# The org grid reads each member's TOTALS and the org-wide `days`, never a member's own
# per-day buckets, so the cursor-primary additions to those buckets (and the per-member
# source/task breakdowns, which the member view serves) are left out here. Serialising them
# for every member-day roughly doubled this response (Phase 7: 1,000 members, 30 days:
# 3.2 MB -> 6.8 MB, 1.35 s -> 2.59 s). Member totals and the aggregate `days` still carry them.
_ORG_MEMBER_SLIM = {
    "members": {
        "__all__": {
            "days": {"__all__": {"awayMs", "meetingMs", "taskActiveMs", "unknownMs", "measurement"}},
            "sourceBreakdown": True,
            "byTask": True,
        }
    }
}


@router.get("/org/summary", response_model=OrgSummaryDTO, response_model_exclude=_ORG_MEMBER_SLIM)
async def org_summary(
    from_: str | None = Query(default=None, alias="from"),
    to: str | None = Query(default=None),
    principal: Principal = Depends(require_principal),
) -> OrgSummaryDTO:
    """Every member's totals over the range, for the all-members analytics grid."""
    require_admin(principal)
    start, end = _range(from_, to)
    async with session() as db:
        await set_org_context(db, principal.org_id)
        # activity_daily alone is not the member set.
        #
        # Only the nightly rollup writes that table, so anyone whose activity is
        # entirely from TODAY has no row in it yet and was missing from this
        # grid altogether — a brand-new workspace showed nobody on its first
        # day, and an admin who was idle yesterday could not find themselves.
        # _summary_for already tops up today's live numbers, but it only ran for
        # users this query had already found, so the gap was self-perpetuating.
        #
        # Union today's live sources in, and only when the requested range
        # actually reaches today (the same condition _summary_for uses before
        # bothering with the live top-up).
        today = _today()
        sql = (
            "SELECT DISTINCT user_id FROM activity_daily "
            "WHERE org_id = :org AND day BETWEEN :s AND :e"
        )
        params: dict[str, object] = {"org": principal.org_id, "s": start, "e": end}
        if start <= today <= end:
            sql += (
                " UNION SELECT DISTINCT user_id FROM user_sessions"
                " WHERE org_id = :org AND started_at < :today_end"
                " AND COALESCE(ended_at, now()) >= :today_start"
                " UNION SELECT DISTINCT user_id FROM activity_events"
                " WHERE org_id = :org AND occurred_at >= :today_start"
            )
            params["today_start"], params["today_end"] = _day_bounds(today)
        user_ids = [str(r.user_id) for r in (await db.execute(text(sql), params)).all()]

        # Batched, not one _summary_for call per member: that was up to 3
        # sequential DB round trips (1 rollup fetch + 2 _today_live queries)
        # PER USER, which for a 100-person org meant ~300 queries in one
        # admin-page request. _daily_rows_by_user and _today_live_batch fetch
        # every member's rows in one GROUP BY user_id query each — the same
        # shape roster() (routes/timeline.py) already uses for the identical
        # problem — and _summary_from_rollup then builds each member's DTO
        # from the slice already in memory, with no further queries.
        rows_by_user = await _daily_rows_by_user(db, principal.org_id, user_ids, start, end)
        live_by_user = (
            await _today_live_batch(db, principal.org_id, user_ids, today)
            if start <= today <= end
            else {}
        )
        members = [
            _summary_from_rollup(uid, start, end, rows_by_user.get(uid, []), live_by_user.get(uid))
            for uid in user_ids
        ]
        days = _merge_days(members)
    return OrgSummaryDTO(**{"from": start.isoformat(), "to": end.isoformat()},
                         members=members, days=days)


@router.get("/export", response_model=list[ExportRow])
@limiter.limit("10/minute")
async def export(
    request: Request,   # noqa: ARG001 — slowapi reads the key off the request
    response: Response,  # required by slowapi (headers_enabled) to inject rate-limit headers
    scope: str = Query(default="member", pattern="^(member|org)$"),
    userId: str | None = Query(default=None),
    from_: str | None = Query(default=None, alias="from"),
    to: str | None = Query(default=None),
    principal: Principal = Depends(require_principal),
) -> list[ExportRow]:
    """Flat per-member-per-day rows for the spreadsheet builder.

    Returns rollups, not raw events: a year of raw activity is millions of rows
    and no use in a spreadsheet, while a row per person per day is exactly what
    someone opening this in Excel wants to pivot on.
    """
    start, end = _range(from_, to)
    if scope == "org":
        require_admin(principal)
        subject = None
    else:
        subject = resolve_subject(principal, userId)

    async with session() as db:
        await set_org_context(db, principal.org_id)
        rows = (
            await db.execute(
                text(
                    """
                    SELECT d.user_id, d.day, d.active_ms, d.idle_ms, d.online_ms,
                           d.sessions_count, d.events_count, d.first_seen_at, d.last_seen_at,
                           d.by_surface, d.rec_active_ms, d.rec_idle_ms, d.rec_away_ms,
                           d.rec_meeting_ms, d.rec_task_active_ms, d.rec_online_ms, d.reconciled_at
                      FROM activity_daily d
                     WHERE d.org_id = :org AND d.day BETWEEN :s AND :e
                       AND (CAST(:uid AS uuid) IS NULL OR d.user_id = CAST(:uid AS uuid))
                     ORDER BY d.day DESC, d.user_id
                     LIMIT :lim
                    """
                ),
                {"org": principal.org_id, "s": start, "e": end, "uid": subject,
                 "lim": MAX_EXPORT_ROWS},
            )
        ).all()

    return [_export_row(r) for r in rows]


def _export_row(r) -> ExportRow:
    """A reconciled day exports its deduplicated figures; any other day exports
    the legacy counters exactly as recorded. `measurement` says which."""
    rec = r.reconciled_at is not None
    return ExportRow(
        userId=str(r.user_id),
        day=r.day.isoformat(),
        activeMs=int((r.rec_active_ms if rec else r.active_ms) or 0),
        idleMs=int((r.rec_idle_ms if rec else r.idle_ms) or 0),
        onlineMs=int((r.rec_online_ms if rec else r.online_ms) or 0),
        sessions=int(r.sessions_count or 0),
        events=int(r.events_count or 0),
        firstSeenAt=_iso(r.first_seen_at),
        lastSeenAt=_iso(r.last_seen_at),
        topSurface=_top_key(r.by_surface),
        awayMs=int(r.rec_away_ms or 0) if rec else 0,
        meetingMs=int(r.rec_meeting_ms or 0) if rec else 0,
        taskActiveMs=int(r.rec_task_active_ms or 0) if rec else 0,
        measurement="reconciled" if rec else "legacy",
    )
