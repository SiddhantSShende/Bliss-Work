"""Pure date/DTO-assembly helpers for the analytics routes.

Split out of `analytics.py`: no DB access here, so these are testable without
a database (see tests/test_bug_regressions.py, test_api_roundtrip.py).
"""
from __future__ import annotations

from datetime import date, datetime, time, timedelta, timezone
from zoneinfo import ZoneInfo

from ..config import settings
from ..schemas import DayBucket, NamedCount, SummaryDTO

MAX_RANGE_DAYS = 400


def _summary_from_rollup(
    user_id: str, start: date, end: date, rows, live: DayBucket | None,
    *, apps: list[NamedCount] | None = None,
) -> SummaryDTO:
    """Builds a member's SummaryDTO from already-fetched activity_daily rows
    plus an already-fetched `live` (today's) bucket.

    Shared by _summary_for (one user, its own two queries) and org_summary
    (every member's rows/live buckets fetched once each, in bulk, by
    _daily_rows_by_user/_today_live_batch) so the two call sites can never
    compute a member's totals differently.
    """
    days = [
        DayBucket(
            day=r.day.isoformat(), activeMs=int(r.active_ms or 0), idleMs=int(r.idle_ms or 0),
            onlineMs=int(r.online_ms or 0), sessions=int(r.sessions_count or 0),
            events=int(r.events_count or 0),
        )
        for r in rows
    ]
    by_surface: dict[str, int] = {}
    by_action: dict[str, int] = {}
    hourly = [[0] * 24 for _ in range(7)]
    for r in rows:
        _accumulate(by_surface, r.by_surface)
        _accumulate(by_action, r.by_action)
        weekday = r.day.weekday()  # Monday = 0, matching the grid's first row
        for hour, ms in (r.by_hour or {}).items():
            if str(hour).isdigit() and 0 <= int(hour) < 24:
                hourly[weekday][int(hour)] += int(ms or 0)

    if live is not None:
        days = [d for d in days if d.day != live.day] + [live]
        days.sort(key=lambda d: d.day)

    return SummaryDTO(
        **{"from": start.isoformat(), "to": end.isoformat()},
        userId=user_id,
        totalActiveMs=sum(d.activeMs for d in days),
        totalIdleMs=sum(d.idleMs for d in days),
        totalOnlineMs=sum(d.onlineMs for d in days),
        sessions=sum(d.sessions for d in days),
        events=sum(d.events for d in days),
        days=days,
        bySurface=_named(by_surface),
        byAction=_named(by_action),
        topApps=apps or [],
        hourly=hourly,
    )


def _accumulate(into: dict[str, int], src) -> None:
    for k, v in (src or {}).items():
        into[str(k)] = into.get(str(k), 0) + int(v or 0)


def _named(counts: dict[str, int]) -> list[NamedCount]:
    return [
        NamedCount(key=k, label=k, valueMs=v, count=v)
        for k, v in sorted(counts.items(), key=lambda kv: -kv[1])[:12]
    ]


def _merge_days(members: list[SummaryDTO]) -> list[DayBucket]:
    merged: dict[str, DayBucket] = {}
    for m in members:
        for d in m.days:
            cur = merged.setdefault(d.day, DayBucket(day=d.day))
            cur.activeMs += d.activeMs
            cur.idleMs += d.idleMs
            cur.onlineMs += d.onlineMs
            cur.sessions += d.sessions
            cur.events += d.events
    return [merged[k] for k in sorted(merged)]


def _top_key(blob) -> str | None:
    if not blob:
        return None
    top = max(blob.items(), key=lambda kv: int(kv[1] or 0), default=None)
    return str(top[0]) if top else None


def _iso(dt: datetime | None) -> str | None:
    return dt.strftime("%Y-%m-%dT%H:%M:%S.%f")[:-3] + "Z" if dt else None


def _today() -> date:
    return datetime.now(ZoneInfo(settings.rollup_timezone)).date()


def _day_bounds(day: date) -> tuple[datetime, datetime]:
    """Return the configured local calendar day's UTC half-open interval."""
    zone = ZoneInfo(settings.rollup_timezone)
    start = datetime.combine(day, time.min, tzinfo=zone).astimezone(timezone.utc)
    end = datetime.combine(day + timedelta(days=1), time.min, tzinfo=zone).astimezone(
        timezone.utc
    )
    return start, end


def _range(from_: str | None, to: str | None) -> tuple[date, date]:
    """Parse the range, defaulting to the last 30 days and bounding its width.

    The client sends absolute dates it computed in the VIEWER's timezone (the
    same thing the tasks export does) — the server never interprets "last week",
    because only the client knows where the user is.
    """
    end = _parse_day(to) or _today()
    start = _parse_day(from_) or (end - timedelta(days=29))
    if start > end:
        start, end = end, start
    if (end - start).days > MAX_RANGE_DAYS:
        start = end - timedelta(days=MAX_RANGE_DAYS)
    return start, end


def _parse_day(value: str | None) -> date | None:
    if not value:
        return None
    try:
        return datetime.fromisoformat(value.replace("Z", "+00:00")).date()
    except ValueError:
        return None
