"""Pure date/DTO-assembly helpers for the analytics routes.

Split out of `analytics.py`: no DB access here, so these are testable without
a database (see tests/test_bug_regressions.py, test_api_roundtrip.py).
"""
from __future__ import annotations

from datetime import date, datetime, time, timedelta, timezone
from zoneinfo import ZoneInfo

from ..config import settings
from ..schemas import AnomalyIndicator, DayBucket, DaySlots, NamedCount, SourceShare, SummaryDTO
from ..reconcile import SLOTS_PER_DAY

MAX_RANGE_DAYS = 400


def _is_reconciled(r) -> bool:
    return getattr(r, "reconciled_at", None) is not None


def _bucket_from_row(r) -> DayBucket:
    """One stored day. A reconciled day reads its rec_* columns — the deduplicated
    cursor-primary figures; any other day reads the legacy counters exactly as they
    were recorded (we never reinterpret history)."""
    if _is_reconciled(r):
        return DayBucket(
            day=r.day.isoformat(), activeMs=int(r.rec_active_ms or 0), idleMs=int(r.rec_idle_ms or 0),
            onlineMs=int(r.rec_online_ms or 0), sessions=int(r.sessions_count or 0),
            events=int(r.events_count or 0), awayMs=int(r.rec_away_ms or 0),
            meetingMs=int(r.rec_meeting_ms or 0), taskActiveMs=int(r.rec_task_active_ms or 0),
            unknownMs=int(r.rec_unknown_ms or 0), measurement="reconciled",
        )
    return DayBucket(
        day=r.day.isoformat(), activeMs=int(r.active_ms or 0), idleMs=int(r.idle_ms or 0),
        onlineMs=int(r.online_ms or 0), sessions=int(r.sessions_count or 0),
        events=int(r.events_count or 0),
    )


# reconcile.py state → SourceShare field
_SHARE_FIELD = {
    "ACTIVE": "activeMs", "IDLE": "idleMs", "AWAY": "awayMs", "MEETING": "meetingRestMs",
    "UNKNOWN": "unknownMs", "DISCONNECTED": "unknownMs",
}


def _summary_from_rollup(
    user_id: str, start: date, end: date, rows, live: DayBucket | None,
    *, apps: list[NamedCount] | None = None, with_slots: bool = False,
) -> SummaryDTO:
    """Builds a member's SummaryDTO from already-fetched activity_daily rows
    plus an already-fetched `live` (today's) bucket.

    Shared by _summary_for (one user, its own two queries) and org_summary
    (every member's rows/live buckets fetched once each, in bulk, by
    _daily_rows_by_user/_today_live_batch) so the two call sites can never
    compute a member's totals differently.
    """
    days = [_bucket_from_row(r) for r in rows]
    by_surface: dict[str, int] = {}
    by_action: dict[str, int] = {}
    by_task: dict[str, int] = {}
    shares: dict[str, SourceShare] = {}
    flags: dict[str, dict] = {}
    hourly = [[0] * 24 for _ in range(7)]
    for r in rows:
        _accumulate(by_surface, r.by_surface)
        _accumulate(by_action, r.by_action)
        weekday = r.day.weekday()  # Monday = 0, matching the grid's first row
        reconciled = _is_reconciled(r)
        # A reconciled day's heatmap is ACTIVE time by hour; a legacy day's is the
        # sum of every span's duration (which mixes idle and overlapping spans).
        for hour, ms in ((r.rec_by_hour if reconciled else r.by_hour) or {}).items():
            if str(hour).isdigit() and 0 <= int(hour) < 24:
                hourly[weekday][int(hour)] += int(ms or 0)
        if reconciled:
            for a in r.rec_anomalies or []:
                f = flags.setdefault(a["code"], {"level": "info", "days": 0, "value": 0})
                f["days"] += 1
                f["value"] = max(f["value"], int(a.get("value", 0)))
                if a.get("level") == "review":
                    f["level"] = "review"
            _accumulate(by_task, r.rec_by_task)
            for source, per_state in (r.rec_by_source or {}).items():
                share = shares.setdefault(source, SourceShare(source=source))
                for state, ms in per_state.items():
                    field = _SHARE_FIELD.get(state)
                    if field:
                        setattr(share, field, getattr(share, field) + int(ms or 0))
        else:
            share = shares.setdefault("legacy_unreconciled", SourceShare(source="legacy_unreconciled"))
            share.activeMs += int(r.active_ms or 0)
            share.idleMs += int(r.idle_ms or 0)

    if live is not None:
        existing = next((d for d in days if d.day == live.day), None)
        if existing is not None and existing.measurement == "reconciled" and live.measurement != "reconciled":
            # Today already has a reconciled row (the roller refreshes it every
            # few minutes). The live bucket is the LEGACY computation: it must not
            # replace the better number, but its fresher session/event counts may.
            existing.sessions, existing.events = live.sessions, live.events
        else:
            days = [d for d in days if d.day != live.day] + [live]
            days.sort(key=lambda d: d.day)

    reconciled_days = [d for d in days if d.measurement == "reconciled"]
    measurement = (
        "legacy" if not reconciled_days
        else "reconciled" if len(reconciled_days) == len(days)
        else "mixed"
    )
    return SummaryDTO(
        **{"from": start.isoformat(), "to": end.isoformat()},
        userId=user_id,
        timeZone=settings.rollup_timezone,
        totalActiveMs=sum(d.activeMs for d in days),
        totalIdleMs=sum(d.idleMs for d in days),
        totalOnlineMs=sum(d.onlineMs for d in days),
        sessions=sum(d.sessions for d in days),
        events=sum(d.events for d in days),
        totalAwayMs=sum(d.awayMs for d in days),
        totalMeetingMs=sum(d.meetingMs for d in days),
        totalTaskActiveMs=sum(d.taskActiveMs for d in days),
        totalUnattributedActiveMs=sum(max(0, d.activeMs - d.taskActiveMs) for d in reconciled_days),
        totalUnknownMs=sum(d.unknownMs for d in days),
        measurement=measurement,
        sourceBreakdown=sorted(shares.values(), key=lambda s: -(s.activeMs + s.idleMs + s.awayMs)),
        anomalies=[
            AnomalyIndicator(code=c, **f)
            for c, f in sorted(flags.items(), key=lambda kv: (kv[1]["level"] != "review", -kv[1]["days"]))
        ],
        byTask=[
            NamedCount(key=k, label="", valueMs=v, count=v)
            for k, v in sorted(by_task.items(), key=lambda kv: -kv[1])[:12]
        ],
        days=days,
        bySurface=_named(by_surface),
        byAction=_named(by_action),
        topApps=apps or [],
        hourly=hourly,
        bucketSizeMinutes=30,
        bucketBasis="UTC",
        dailySlots=_daily_slots(rows) if with_slots else [],
    )


_MAX_SLOTS = 50  # a 25-hour local day in a non-UTC rollup zone


def _dense_slots(sparse) -> list[int]:
    """Sparse {"<slot>": ms} -> a dense list, at least a day long. Keys that are not slot numbers and
    negative values are ignored; a slot past _MAX_SLOTS is dropped."""
    dense = [0] * SLOTS_PER_DAY
    for key, ms in (sparse or {}).items():
        if str(key).isdigit() and int(key) < _MAX_SLOTS:
            index = int(key)
            if index >= len(dense):
                dense.extend([0] * (index + 1 - len(dense)))
            dense[index] += max(0, int(ms or 0))
    return dense


def _daily_slots(rows) -> list[DaySlots]:
    """One entry per stored day, in day order. activeSlots is None — never a guess — for a legacy day and for
    a reconciled day whose rec_by_slot is NULL (written before slot support)."""
    out = []
    for r in sorted(rows, key=lambda r: r.day):
        reconciled = _is_reconciled(r)
        sparse = getattr(r, "rec_by_slot", None) if reconciled else None
        start, _ = _day_bounds(r.day)
        out.append(DaySlots(
            date=r.day.isoformat(), startsAt=_iso(start) or "",
            activeSlots=_dense_slots(sparse) if sparse is not None else None,
            measurement="reconciled" if reconciled else "legacy",
        ))
    return out


def _accumulate(into: dict[str, int], src) -> None:
    for k, v in (src or {}).items():
        into[str(k)] = into.get(str(k), 0) + int(v or 0)


def _named(counts: dict[str, int]) -> list[NamedCount]:
    return [
        NamedCount(key=k, label=k, valueMs=v, count=v)
        for k, v in sorted(counts.items(), key=lambda kv: -kv[1])[:12]
    ]


_SUMMED = ("activeMs", "idleMs", "onlineMs", "sessions", "events", "awayMs", "meetingMs", "taskActiveMs", "unknownMs")


def _merge_days(members: list[SummaryDTO]) -> list[DayBucket]:
    # Plain dicts, then one DayBucket per day. Adding into DayBucket attributes did
    # ~10 pydantic __setattr__ calls per member-day (300k for 1,000 members x 30 days,
    # ~2.5 s of the org summary); this does the same sums on ints.
    sums: dict[str, dict[str, int]] = {}
    kinds: dict[str, set[str]] = {}
    for m in members:
        for d in m.days:
            acc = sums.setdefault(d.day, dict.fromkeys(_SUMMED, 0))
            for f in _SUMMED:
                acc[f] += getattr(d, f)
            kinds.setdefault(d.day, set()).add(d.measurement)
    out = []
    for day in sorted(sums):
        k = kinds[day]
        # A day summed across members is only "reconciled" if every member's was;
        # one legacy member means the total mixes two different bases.
        out.append(DayBucket(day=day, **sums[day], measurement=next(iter(k)) if len(k) == 1 else "mixed"))
    return out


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
        # The calendar date as written, whatever offset follows it (the Rust service does the same).
        return datetime.fromisoformat(value.replace("Z", "+00:00")).date()
    except ValueError:
        return None
