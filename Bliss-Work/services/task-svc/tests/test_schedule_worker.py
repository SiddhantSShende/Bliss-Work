from __future__ import annotations

from datetime import datetime, timedelta, timezone

import asyncio
from types import SimpleNamespace

from app import schedule_worker
from app.schedule_worker import first_occurrence, next_occurrence


UTC = timezone.utc


def test_daily_recurrence_uses_interval() -> None:
    current = datetime(2026, 9, 30, 10, 0, tzinfo=UTC)
    assert next_occurrence(
        current,
        start_at=current,
        frequency="DAILY",
        interval=2,
        weekdays=[],
        monthly_rule=None,
        monthly_day=None,
        monthly_ordinal=None,
        monthly_weekday=None,
    ) == current + timedelta(days=2)


def test_weekly_recurrence_skips_to_selected_weekday() -> None:
    current = datetime(2026, 9, 28, 10, 0, tzinfo=UTC)  # Monday
    result = next_occurrence(
        current,
        start_at=current,
        frequency="WEEKLY",
        interval=1,
        weekdays=[2],
        monthly_rule=None,
        monthly_day=None,
        monthly_ordinal=None,
        monthly_weekday=None,
    )
    assert result == datetime(2026, 9, 30, 10, 0, tzinfo=UTC)


def test_monthly_day_rule_advances_month() -> None:
    current = datetime(2026, 9, 30, 10, 0, tzinfo=UTC)
    result = next_occurrence(
        current,
        start_at=current,
        frequency="MONTHLY",
        interval=1,
        weekdays=[],
        monthly_rule="DAY_OF_MONTH",
        monthly_day=30,
        monthly_ordinal=None,
        monthly_weekday=None,
    )
    assert result == datetime(2026, 10, 30, 10, 0, tzinfo=UTC)


def test_monthly_weekday_pattern_advances_to_first_monday() -> None:
    current = datetime(2026, 9, 7, 10, 0, tzinfo=UTC)
    result = next_occurrence(
        current,
        start_at=current,
        frequency="MONTHLY",
        interval=1,
        weekdays=[],
        monthly_rule="WEEKDAY_PATTERN",
        monthly_day=None,
        monthly_ordinal=1,
        monthly_weekday=0,
    )
    assert result == datetime(2026, 10, 5, 10, 0, tzinfo=UTC)

def _first(start_at: datetime, **kw):
    base = dict(frequency="MONTHLY", weekdays=[], monthly_rule=None, monthly_day=None,
                monthly_ordinal=None, monthly_weekday=None)
    base.update(kw)
    return first_occurrence(start_at, **base)


def test_first_occurrence_skips_months_without_the_requested_day() -> None:
    # Regression (DA-01): Jan 30 + "the 31st" -> February has no 31st. This used to
    # return None, which left the schedule at the head of the claim queue forever.
    start = datetime(2026, 1, 30, 9, 0, tzinfo=UTC)
    assert _first(start, monthly_rule="DAY_OF_MONTH", monthly_day=31) == datetime(2026, 3, 31, 9, 0, tzinfo=UTC)


def test_first_occurrence_skips_months_without_a_fifth_weekday() -> None:
    # "5th Monday": Jan 2026 and Feb 2026 have only four Mondays, March has five (Mar 30).
    start = datetime(2026, 1, 31, 9, 0, tzinfo=UTC)
    result = _first(start, monthly_rule="WEEKDAY_PATTERN", monthly_ordinal=5, monthly_weekday=0)
    assert result == datetime(2026, 3, 30, 9, 0, tzinfo=UTC)


def test_first_occurrence_without_a_usable_rule_is_none() -> None:
    assert _first(datetime(2026, 1, 30, 9, 0, tzinfo=UTC), monthly_rule=None) is None


class _FakeDb:
    def __init__(self) -> None:
        self.executed: list[str] = []
        self.rolled_back = False
        self.committed = False

    async def execute(self, statement, params=None):  # noqa: ANN001
        self.executed.append(str(statement))

    async def rollback(self) -> None:
        self.rolled_back = True

    async def commit(self) -> None:
        self.committed = True


def test_unschedulable_recurring_row_is_parked_not_left_at_queue_head() -> None:
    # Regression (DA-01): _materialize used to rewrite next_run_at to the same value,
    # commit, and return None; run_due_schedules_once breaks on None, so every later
    # due schedule (all orgs) starved behind that row.
    row = SimpleNamespace(
        id="00000000-0000-0000-0000-0000000000aa", kind="RECURRING", occurrence_count=0,
        next_run_at=datetime(2026, 1, 30, 9, 0, tzinfo=UTC), start_at=datetime(2026, 1, 30, 9, 0, tzinfo=UTC),
        frequency="MONTHLY", weekdays=[], monthly_rule=None, monthly_day=None,
        monthly_ordinal=None, monthly_weekday=None,
    )
    db = _FakeDb()
    schedule_worker._parked_until.clear()
    result = asyncio.run(schedule_worker._materialize(db, row))
    assert result is schedule_worker._PARKED
    assert db.rolled_back and not db.committed and db.executed == []
    assert str(row.id) in schedule_worker._parked_ids()
    schedule_worker._parked_until.clear()
