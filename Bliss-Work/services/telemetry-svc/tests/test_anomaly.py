"""Indicators of implausible reported activity (app/anomaly.py). Pure.

The first duty of an indicator is to stay quiet about an ordinary day; the second is to speak up about
an implausible one. Neither claims to know whether a person was present."""
from __future__ import annotations

from app.anomaly import Indicator, detect, longest_active_run_ms, uncorroborated_ms
from app.reconcile import Segment, Totals, summarize

MIN = 60_000
H = 60 * MIN


def seg(state, a, b, source="cursor_primary"):
    return Segment(start=a, end=b, state=state, source=source, confidence=90)


def day(segments, **kw):
    t = summarize(segments)
    cursor = sum(s.end - s.start for s in segments if s.state in ("ACTIVE", "FOCUS") and s.source == "cursor_primary")
    args = dict(segments=segments, totals=t, cursor_active_ms=cursor, uncorroborated_active_ms=0, late_bulk_ms=0,
                active_devices=1, shared_devices=0, accepted=100, rejected=0, quota_hits=0)
    args.update(kw)
    return detect(**args)


def codes(inds):
    return {i.code for i in inds}


def test_an_ordinary_workday_raises_nothing():
    # 09:00-17:30 with a lunch hour, a few 10-20 minute breaks and idle stretches between bursts
    segs = []
    t = 9 * H
    while t < 17 * H + 30 * MIN:
        if 12 * H <= t < 13 * H:
            segs.append(seg("AWAY", t, t + 20 * MIN)); t += 20 * MIN; continue
        segs.append(seg("ACTIVE", t, t + 40 * MIN)); t += 40 * MIN
        segs.append(seg("IDLE", t, t + 12 * MIN)); t += 12 * MIN
    assert day(segs) == []


def test_the_longest_run_survives_short_pauses_but_not_real_breaks():
    segs = [seg("ACTIVE", 0, 2 * H), seg("IDLE", 2 * H, 2 * H + 4 * MIN), seg("ACTIVE", 2 * H + 4 * MIN, 4 * H)]
    assert longest_active_run_ms(segs) == 4 * H            # a 4-minute pause does not end it
    segs = [seg("ACTIVE", 0, 2 * H), seg("IDLE", 2 * H, 2 * H + 6 * MIN), seg("ACTIVE", 2 * H + 6 * MIN, 4 * H)]
    assert longest_active_run_ms(segs) == 2 * H            # a six-minute break does: the longer half is 2 h


def test_unbroken_input_for_most_of_a_day_is_flagged_for_review_and_five_hours_is_only_information():
    assert Indicator("continuous_active", "review", 9 * H) in day([seg("ACTIVE", 6 * H, 15 * H)])
    inds = day([seg("ACTIVE", 6 * H, 11 * H + 30 * MIN)])
    assert [i.level for i in inds if i.code == "continuous_active"] == ["info"]
    assert "continuous_active" not in codes(day([seg("ACTIVE", 6 * H, 10 * H)]))   # four hours is unremarkable


def test_a_very_long_active_day_is_graded():
    split = [seg("ACTIVE", i * 3 * H, i * 3 * H + 2 * H + 50 * MIN) for i in range(0, 6)]   # ~17 h with 10-min gaps
    inds = day(split)
    assert [i.level for i in inds if i.code == "very_long_active_day"] == ["review"]
    twelve = [seg("ACTIVE", i * 3 * H, i * 3 * H + 2 * H + 50 * MIN) for i in range(0, 4)]  # ~11.3 h
    assert "very_long_active_day" not in codes(day(twelve))


def test_activity_with_no_server_observed_connection_is_flagged_and_offline_work_is_the_stated_innocent_reading():
    a = [(9 * H, 12 * H)]
    assert uncorroborated_ms(a, []) == 3 * H                                  # no connection at all
    assert uncorroborated_ms(a, [(9 * H, 12 * H)]) == 0                       # fully covered
    assert uncorroborated_ms(a, [(9 * H + 2 * MIN, 11 * H + 58 * MIN)]) == 0  # the slack covers a missed beat
    assert uncorroborated_ms(a, [(10 * H, 11 * H)]) == 2 * H - 2 * 3 * MIN    # padded session covers 1h + slack each side
    inds = day([seg("ACTIVE", 9 * H, 12 * H)], uncorroborated_active_ms=3 * H)
    assert Indicator("active_without_connection", "review", 3 * H) in inds
    small = day([seg("ACTIVE", 9 * H, 12 * H)], uncorroborated_active_ms=70 * MIN)
    assert [i.level for i in small if i.code == "active_without_connection"] == ["info"]
    assert "active_without_connection" not in codes(day([seg("ACTIVE", 9 * H, 12 * H)], uncorroborated_active_ms=40 * MIN))


def test_each_secondary_indicator_has_its_own_threshold():
    base = [seg("ACTIVE", 9 * H, 10 * H)]
    assert "late_bulk_delivery" in codes(day(base, late_bulk_ms=2 * H)) and "late_bulk_delivery" not in codes(day(base, late_bulk_ms=H))
    assert "many_devices" in codes(day(base, active_devices=6)) and "many_devices" not in codes(day(base, active_devices=5))
    assert "shared_device" in codes(day(base, shared_devices=1))
    assert "many_rejected_intervals" in codes(day(base, rejected=100)) and "many_rejected_intervals" in codes(day(base, rejected=20, accepted=10))
    assert "many_rejected_intervals" not in codes(day(base, rejected=10, accepted=5))
    assert "daily_quota_reached" in codes(day(base, quota_hits=1))


def test_indicators_are_graded_information_or_review_never_a_verdict():
    inds = day([seg("ACTIVE", 0, 20 * H)], uncorroborated_active_ms=20 * H, rejected=500, quota_hits=2, shared_devices=2)
    assert inds and {i.level for i in inds} <= {"info", "review"}
    for i in inds:
        assert set(i.as_json()) == {"code", "level", "value"}   # no free text, so nothing can read as an accusation
