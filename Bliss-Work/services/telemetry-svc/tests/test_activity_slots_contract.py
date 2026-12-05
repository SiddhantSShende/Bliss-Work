"""The member summary's real 30-minute slots: contract, legacy honesty, and the org-wide exclusion."""
from __future__ import annotations

from datetime import date, datetime, timezone
from types import SimpleNamespace

from app.routes.analytics_dto import _summary_from_rollup

H = 3_600_000


def _row(day, *, reconciled, slots=None, active=H):
    return SimpleNamespace(
        day=date.fromisoformat(day), active_ms=active, idle_ms=0, online_ms=active, sessions_count=1,
        events_count=1, by_surface={}, by_action={}, by_hour={"14": 7},
        rec_active_ms=active, rec_idle_ms=0, rec_away_ms=0, rec_meeting_ms=0, rec_task_active_ms=0,
        rec_unknown_ms=0, rec_online_ms=active, rec_by_source={}, rec_by_hour={"14": active},
        rec_by_task={}, rec_anomalies=[], rec_by_slot=slots,
        reconciled_at=datetime(2026, 12, 2, tzinfo=timezone.utc) if reconciled else None,
    )


def test_member_summary_carries_dense_utc_slots_and_the_contract():
    rows = [_row("2026-12-01", reconciled=True, slots={"18": 1_800_000, "19": 1_800_000, "x": 5, "99": 5})]
    s = _summary_from_rollup("u1", date(2026, 12, 1), date(2026, 12, 1), rows, None, with_slots=True)
    assert (s.bucketSizeMinutes, s.bucketBasis, s.timeZone) == (30, "UTC", "UTC")
    day = s.dailySlots[0]
    assert (day.date, day.startsAt, day.measurement) == ("2026-12-01", "2026-12-01T00:00:00.000Z", "reconciled")
    assert len(day.activeSlots) == 48
    assert (day.activeSlots[18], day.activeSlots[19], sum(day.activeSlots)) == (1_800_000, 1_800_000, 3_600_000)
    assert s.hourly[1][14] == H  # the legacy hourly grid keeps its meaning


def test_legacy_and_slotless_days_are_null_never_fabricated():
    rows = [_row("2026-11-30", reconciled=False), _row("2026-12-01", reconciled=True, slots=None)]
    s = _summary_from_rollup("u1", date(2026, 11, 30), date(2026, 12, 1), rows, None, with_slots=True)
    assert [(d.date, d.activeSlots, d.measurement) for d in s.dailySlots] == [
        ("2026-11-30", None, "legacy"), ("2026-12-01", None, "reconciled"),
    ]


def test_the_org_wide_summary_does_not_carry_slots():
    rows = [_row("2026-12-01", reconciled=True, slots={"18": 1})]
    assert _summary_from_rollup("u1", date(2026, 12, 1), date(2026, 12, 1), rows, None).dailySlots == []


def test_slot_total_reconciles_with_the_reconciled_active_total():
    rows = [_row("2026-12-01", reconciled=True, slots={"20": 600_000, "21": 3_000_000}, active=3_600_000)]
    s = _summary_from_rollup("u1", date(2026, 12, 1), date(2026, 12, 1), rows, None, with_slots=True)
    assert sum(s.dailySlots[0].activeSlots) == s.days[0].activeMs
