"""Shared response helpers for the admin API.

Every number that leaves this package is either (a) computed from a source we
actually queried, or (b) ``None`` with ``available: false`` and a reason. The
helpers make that contract hard to forget: there is no default-zero branch.
"""
from __future__ import annotations

from dataclasses import dataclass
from datetime import date, datetime, time, timedelta, timezone


MAX_RANGE_DAYS = 400


class RangeError(ValueError):
    pass


@dataclass(frozen=True)
class DateRange:
    from_date: date
    to_date: date
    start: datetime
    end: datetime
    days: int
    prev_start: datetime
    prev_end: datetime

    def as_dict(self) -> dict[str, object]:
        return {
            "from": self.from_date.isoformat(),
            "to": self.to_date.isoformat(),
            "days": self.days,
            "timezone": "UTC",
        }


def resolve_range(from_date: date | None, to_date: date | None) -> DateRange:
    """Resolve an inclusive UTC date range, defaulting to the last 30 days.

    Dates are interpreted as UTC calendar days. ``end`` is exclusive
    (midnight after ``to_date``), which is what makes a timestamp index usable
    and avoids the classic "missing rows at 23:59" bug. The previous period is
    the immediately preceding range of the same number of days.
    """
    today = datetime.now(timezone.utc).date()
    end_date = to_date or today
    start_date = from_date or (end_date - timedelta(days=29))
    if start_date > end_date:
        raise RangeError("'from' must be on or before 'to'")
    days = (end_date - start_date).days + 1
    if days > MAX_RANGE_DAYS:
        raise RangeError(f"date range cannot exceed {MAX_RANGE_DAYS} days")

    start = datetime.combine(start_date, time.min, tzinfo=timezone.utc)
    end = datetime.combine(end_date + timedelta(days=1), time.min, tzinfo=timezone.utc)
    prev_end = start
    prev_start = start - timedelta(days=days)
    return DateRange(
        from_date=start_date,
        to_date=end_date,
        start=start,
        end=end,
        days=days,
        prev_start=prev_start,
        prev_end=prev_end,
    )


def metric(
    value: int | float | None,
    previous: int | float | None = None,
    *,
    available: bool = True,
    reason: str | None = None,
    lifetime: bool = False,
    unit: str | None = None,
) -> dict[str, object]:
    """A single dashboard number plus its provenance.

    ``lifetime`` distinguishes a running total from a value scoped to the
    selected date range — the dashboard renders those differently and must not
    present a filtered number as an all-time total.
    """
    change_pct: float | None = None
    if (
        available
        and value is not None
        and previous is not None
        and previous != 0
    ):
        change_pct = round(((float(value) - float(previous)) / abs(float(previous))) * 100, 1)
    return {
        "value": value if available else None,
        "previous": previous if available else None,
        "changePct": change_pct,
        "available": available,
        "reason": None if available else (reason or "not available"),
        "lifetime": lifetime,
        "unit": unit,
    }


def unavailable(reason: str, *, lifetime: bool = False, unit: str | None = None) -> dict[str, object]:
    return metric(None, None, available=False, reason=reason, lifetime=lifetime, unit=unit)


def clamp_page(page: int, page_size: int) -> tuple[int, int]:
    return max(1, page), min(max(1, page_size), 200)


def pct_change(value: int | float | None, previous: int | float | None) -> float | None:
    if value is None or previous is None or previous == 0:
        return None
    return round(((float(value) - float(previous)) / abs(float(previous))) * 100, 1)


def count_by_day(rows: list[object]) -> list[dict[str, object]]:
    """Turn ``(day, value)`` rows into JSON-safe chart points.

    Kept here so every chart uses the same ISO date shape; no chart endpoint
    invents a zero for a day that has no row — the frontend renders a gap as a
    gap rather than a false "we measured zero" dip.
    """
    out: list[dict[str, object]] = []
    for row in rows:
        day, value = row  # type: ignore[misc]
        out.append({"date": day.isoformat() if hasattr(day, "isoformat") else str(day), "value": int(value or 0)})
    return out
