"""Source precedence and cross-device reconciliation (app/reconcile.py).

Pure functions: no database, no clock. These tests ARE the specification of the
precedence rules, so each one is named for the rule it pins.
"""
from __future__ import annotations

import random
from datetime import date

import pytest

from app.reconcile import Iv, Segment, day_window, reconcile, summarize

M = 60_000
H = 60 * M
W0, W1 = 0, 24 * H


def iv(source, state, a, b, *, dev="A", conf=80, task=None, reason=None, meeting=False, session=None):
    return Iv(source, state, a * M, b * M, dev, session, conf, task, reason, meeting)


def totals(intervals, window=(W0, W1)):
    segs = reconcile(intervals, *window)
    return segs, summarize(segs)


# ── The five examples from the requirements ──────────────────────────────────
def test_example_1_legacy_idle_cursor_active_is_active():
    segs, t = totals([iv("legacy_renderer", "IDLE", 0, 60), iv("cursor_primary", "ACTIVE", 10, 40)])
    assert t.active_ms == 30 * M
    # the legacy IDLE survives only where the cursor engine saw nothing
    assert t.idle_ms == 30 * M
    assert t.by_source["cursor_primary"]["ACTIVE"] == 30 * M


def test_example_2_legacy_active_cursor_idle_is_idle():
    segs, t = totals([iv("legacy_os", "ACTIVE", 0, 60), iv("cursor_primary", "IDLE", 0, 60)])
    assert t.active_ms == 0
    assert t.idle_ms == 60 * M
    assert {s.source for s in segs} == {"cursor_primary"}


def test_example_3_durations_are_never_added():
    # Legacy says 60 active minutes; the cursor engine observed all 60 and says 35.
    both = [
        iv("legacy_os", "ACTIVE", 0, 60),
        iv("cursor_primary", "ACTIVE", 0, 35),
        iv("cursor_primary", "IDLE", 35, 60),
    ]
    _, t = totals(both)
    assert (t.active_ms, t.idle_ms) == (35 * M, 25 * M)
    assert t.active_ms + t.idle_ms == 60 * M  # not 95, not 120

    # If the cursor engine only observed 35 minutes, the remaining 25 come from
    # legacy as a labelled fallback — still 60 minutes in total, never 95.
    _, t = totals([iv("legacy_os", "ACTIVE", 0, 60), iv("cursor_primary", "ACTIVE", 0, 35)])
    assert t.active_ms == 60 * M
    assert t.by_source["cursor_primary"]["ACTIVE"] == 35 * M
    assert t.by_source["legacy_os"]["ACTIVE"] == 25 * M


def test_example_4_cursor_unavailable_uses_legacy_and_says_so():
    segs, t = totals([iv("legacy_os", "ACTIVE", 0, 20), iv("legacy_os", "IDLE", 20, 30)])
    assert (t.active_ms, t.idle_ms) == (20 * M, 10 * M)
    assert {s.source for s in segs} == {"legacy_os"}


def test_example_5_the_same_interval_reported_twice_counts_once():
    a = iv("cursor_primary", "ACTIVE", 0, 30)
    _, t = totals([a, a, iv("cursor_primary", "ACTIVE", 0, 30, conf=95)])
    assert t.active_ms == 30 * M


def test_cursor_resumes_authority_immediately_after_a_gap():
    segs, _ = totals(
        [
            iv("legacy_os", "ACTIVE", 0, 60),
            iv("cursor_primary", "IDLE", 0, 10),
            iv("cursor_primary", "IDLE", 40, 60),
        ]
    )
    by = [(s.start // M, s.end // M, s.source, s.state) for s in segs]
    assert by == [
        (0, 10, "cursor_primary", "IDLE"),
        (10, 40, "legacy_os", "ACTIVE"),
        (40, 60, "cursor_primary", "IDLE"),
    ]


def test_legacy_source_order_os_beats_renderer():
    _, t = totals([iv("legacy_renderer", "IDLE", 0, 30), iv("legacy_os", "ACTIVE", 0, 30)])
    assert (t.active_ms, t.idle_ms) == (30 * M, 0)


# ── Cross-device ──────────────────────────────────────────────────────────────
def test_overlapping_activity_on_two_devices_is_counted_once():
    _, t = totals([iv("cursor_primary", "ACTIVE", 0, 30, dev="A"), iv("cursor_primary", "ACTIVE", 15, 45, dev="B")])
    assert t.active_ms == 45 * M


def test_active_on_any_device_beats_idle_on_another():
    _, t = totals([iv("cursor_primary", "IDLE", 0, 60, dev="A"), iv("cursor_primary", "ACTIVE", 20, 30, dev="B")])
    assert (t.active_ms, t.idle_ms) == (10 * M, 50 * M)


def test_precedence_is_per_device_not_global():
    # Device A has a cursor engine and is idle; device B (an old client) only has
    # legacy and is active. B's activity is real activity on a different device.
    _, t = totals([iv("cursor_primary", "IDLE", 0, 30, dev="A"), iv("legacy_os", "ACTIVE", 0, 30, dev="B")])
    assert t.active_ms == 30 * M
    # …but on the SAME device the legacy tracker cannot contradict the cursor engine.
    _, t = totals([iv("cursor_primary", "IDLE", 0, 30, dev="A"), iv("legacy_os", "ACTIVE", 0, 30, dev="A")])
    assert t.active_ms == 0


def test_declared_break_outranks_idle_but_a_lock_does_not():
    _, t = totals([iv("cursor_primary", "AWAY", 0, 30, dev="A", reason="break"), iv("cursor_primary", "IDLE", 0, 30, dev="B")])
    assert (t.away_ms, t.break_ms, t.idle_ms) == (30 * M, 30 * M, 0)
    _, t = totals([iv("cursor_primary", "AWAY", 0, 30, dev="A", reason="lock"), iv("cursor_primary", "IDLE", 0, 30, dev="B")])
    assert (t.away_ms, t.idle_ms) == (0, 30 * M)


def test_old_clients_without_a_device_id_resolve_per_session():
    # Two sessions with no device id are two devices; they must not shadow each other.
    a = iv("legacy_renderer", "IDLE", 0, 30, dev=None, session="s1")
    b = iv("legacy_renderer", "ACTIVE", 10, 20, dev=None, session="s2")
    _, t = totals([a, b])
    assert (t.active_ms, t.idle_ms) == (10 * M, 20 * M)


# ── Meeting, task, server-derived ─────────────────────────────────────────────
def test_meeting_is_not_idleness_and_interaction_in_a_meeting_is_both():
    _, t = totals(
        [
            iv("cursor_primary", "MEETING", 0, 30),
            iv("cursor_primary", "ACTIVE", 30, 40, meeting=True),
            iv("cursor_primary", "IDLE", 40, 50),
        ]
    )
    assert t.idle_ms == 10 * M
    assert t.meeting_ms == 40 * M
    assert t.active_ms == 10 * M


def test_meeting_time_is_a_union_across_devices():
    _, t = totals(
        [
            iv("cursor_primary", "MEETING", 0, 30, dev="A"),
            iv("cursor_primary", "ACTIVE", 10, 40, dev="B"),
        ]
    )
    assert t.meeting_ms == 30 * M  # not 30 + 0 double-counted, not lost to B's ACTIVE
    assert t.active_ms == 30 * M


def test_task_attribution_splits_active_time():
    _, t = totals(
        [
            iv("cursor_primary", "FOCUS", 0, 20, task="t1"),
            iv("cursor_primary", "ACTIVE", 20, 50),
            iv("cursor_primary", "FOCUS", 50, 60, task="t2"),
        ]
    )
    assert t.active_ms == 60 * M
    assert t.task_active_ms == 30 * M
    assert t.by_task == {"t1": 20 * M, "t2": 10 * M}
    assert t.active_ms - t.task_active_ms == 30 * M  # the unattributed remainder


def test_server_derived_fills_only_what_no_device_observed():
    segs, t = totals(
        [
            iv("cursor_primary", "ACTIVE", 10, 20),
            iv("server_derived", "UNKNOWN", 0, 30, dev=None, conf=20),
        ]
    )
    assert t.active_ms == 10 * M
    assert t.unknown_ms == 20 * M
    assert sum(s.ms for s in segs) == 30 * M


# ── Windowing and arithmetic ─────────────────────────────────────────────────
def test_intervals_are_clipped_to_the_window():
    _, t = totals([iv("cursor_primary", "ACTIVE", -30, 30), iv("cursor_primary", "ACTIVE", 20 * 60 - 10, 20 * 60 + 600)], window=(0, 12 * H))
    assert t.active_ms == 30 * M


def test_output_does_not_depend_on_input_order():
    base = [
        iv("legacy_os", "ACTIVE", 0, 60),
        iv("cursor_primary", "IDLE", 5, 15),
        iv("cursor_primary", "ACTIVE", 10, 30, dev="B"),
        iv("legacy_renderer", "IDLE", 40, 90, dev="C"),
    ]
    want = reconcile(base, W0, W1)
    for seed in range(20):
        shuffled = base[:]
        random.Random(seed).shuffle(shuffled)
        assert reconcile(shuffled, W0, W1) == want


@pytest.mark.parametrize("seed", range(8))
def test_totals_can_never_exceed_the_window(seed):
    rnd = random.Random(seed)
    sources = ["cursor_primary", "legacy_os", "legacy_renderer", "server_derived"]
    states = ["ACTIVE", "IDLE", "AWAY", "MEETING", "FOCUS", "UNKNOWN"]
    intervals = []
    for _ in range(400):
        a = rnd.randrange(0, 24 * 60)
        b = a + rnd.randrange(1, 90)
        st = rnd.choice(states)
        src = rnd.choice(sources)
        intervals.append(
            Iv(src, st if src != "server_derived" else "UNKNOWN", a * M, b * M,
               rnd.choice(["A", "B", "C", None]), "s1", rnd.randrange(0, 100),
               "t" if st == "FOCUS" else None, "lock" if st == "AWAY" else None, rnd.random() < 0.2)
        )
    segs = reconcile(intervals, W0, W1)
    # a partition: sorted, disjoint, inside the window
    for p, q in zip(segs, segs[1:]):
        assert p.end <= q.start
    assert all(W0 <= s.start < s.end <= W1 for s in segs)
    t = summarize(segs)
    assert t.observed_ms <= 24 * H
    assert t.active_ms <= 24 * H
    assert sum(t.by_hour) == t.active_ms
    assert t.task_active_ms <= t.active_ms
    assert t.meeting_ms <= 24 * H


def test_two_busy_devices_cannot_inflate_a_day_past_24_hours():
    # The failure mode the counters had: N sessions each claiming a full day.
    many = [iv("cursor_primary", "ACTIVE", 0, 24 * 60, dev=f"D{i}") for i in range(10)]
    _, t = totals(many)
    assert t.active_ms == 24 * H


# ── Timezones ─────────────────────────────────────────────────────────────────
def test_hour_buckets_follow_the_local_timezone():
    # 03:30–04:30 UTC is 22:30–23:30 the previous evening in New York (EST, -5).
    seg = [Segment(3 * H + 30 * M, 4 * H + 30 * M, "ACTIVE", "cursor_primary", 90)]
    t = summarize(seg, "America/New_York")
    assert t.by_hour[22] == 30 * M and t.by_hour[23] == 30 * M
    assert sum(t.by_hour) == H


def test_half_hour_offset_zones_split_correctly():
    seg = [Segment(0, H, "ACTIVE", "cursor_primary", 90)]
    t = summarize(seg, "Asia/Kolkata")  # +05:30
    assert t.by_hour[5] == 30 * M and t.by_hour[6] == 30 * M


def test_dst_days_have_23_and_25_hours():
    s, e = day_window(date(2026, 3, 8), "America/New_York")  # spring forward
    assert (e - s) == 23 * H
    s, e = day_window(date(2026, 11, 1), "America/New_York")  # fall back
    assert (e - s) == 25 * H
    s, e = day_window(date(2026, 6, 1), "UTC")
    assert (e - s) == 24 * H


# ── 30-minute slots (rec_by_slot) ─────────────────────────────────────────────
def _slots(t):
    """Non-zero slots as (index, minutes)."""
    return [(i, ms // M) for i, ms in enumerate(t.by_slot) if ms]


def _seg(a_ms, b_ms):
    return Segment(a_ms, b_ms, "ACTIVE", "cursor_primary", 90)


def test_slots_follow_interval_overlap_not_start_time():
    at = lambda h, m=0: h * H + m * M  # noqa: E731
    assert _slots(summarize([_seg(at(9), at(10))])) == [(18, 30), (19, 30)]
    assert _slots(summarize([_seg(at(9, 30), at(10, 30))])) == [(19, 30), (20, 30)]
    # 11:45-14:15 = 15 + 4x30 + 15 minutes over SIX slots (the brief says five; the arithmetic says six)
    assert _slots(summarize([_seg(at(11, 45), at(14, 15))])) == [(23, 15), (24, 30), (25, 30), (26, 30), (27, 30), (28, 15)]
    assert _slots(summarize([_seg(at(18), at(19))])) == [(36, 30), (37, 30)]
    assert _slots(summarize([_seg(at(8, 30), at(9, 30))])) == [(17, 30), (18, 30)]


def test_slots_keep_millisecond_precision_and_sum_to_active():
    segs = [
        _seg(9 * H + 7, 9 * H + 1_001),
        _seg(9 * H + 5_000, 9 * H + 29 * M + 59_999),  # overlaps nothing of the first
        _seg(9 * H + 29 * M + 59_999, 9 * H + 30 * M + 3),
    ]
    t = summarize(segs)
    assert sum(t.by_slot) == t.active_ms
    assert t.by_slot[18] == (1_001 - 7) + (29 * M + 59_999 - 5_000) + 1  # +1 ms of the third before 09:30
    assert t.by_slot[19] == 3


def test_overlapping_sources_and_devices_count_a_minute_once():
    ivs = [
        iv("legacy_os", "ACTIVE", 9 * 60, 10 * 60, dev="d1"),
        iv("cursor_primary", "ACTIVE", 9 * 60 + 15, 9 * 60 + 45, dev="d1"),
        iv("cursor_primary", "ACTIVE", 9 * 60, 9 * 60 + 30, dev="d2"),
    ]
    _, t = totals(ivs)
    assert t.active_ms == H and sum(t.by_slot) == H
    assert (t.by_slot[18], t.by_slot[19]) == (30 * M, 30 * M)


def test_reconciling_twice_gives_identical_slots():
    ivs = [iv("cursor_primary", "ACTIVE", 100, 200), iv("legacy_os", "ACTIVE", 150, 260)]
    a = summarize(reconcile(ivs, W0, W1))
    b = summarize(reconcile(list(reversed(ivs)), W0, W1))
    assert a.by_slot == b.by_slot and sum(a.by_slot) == a.active_ms


def test_utc_midnight_crossing_splits_across_two_day_windows():
    ivs = [Iv("cursor_primary", "ACTIVE", 24 * H - 15 * M, 24 * H + 15 * M, "A", None, 90)]
    first = summarize(reconcile(ivs, 0, 24 * H), "UTC", 0)
    second = summarize(reconcile(ivs, 24 * H, 48 * H), "UTC", 24 * H)
    assert (first.by_slot[47], first.active_ms) == (15 * M, 15 * M)
    assert (second.by_slot[0], second.active_ms) == (15 * M, 15 * M)


def test_slots_are_counted_from_the_window_start_in_a_half_hour_zone():
    w0, _ = day_window(date(2026, 12, 1), "Asia/Kolkata")  # 18:30 UTC the day before
    t = summarize([_seg(w0 + 9 * H, w0 + 10 * H)], "Asia/Kolkata", w0)
    assert (t.by_slot[18], t.by_slot[19]) == (30 * M, 30 * M)
    assert t.by_hour[9] == H  # the hourly view of the same time is unchanged


def test_a_dst_fall_back_day_gets_more_than_48_slots():
    w0, w1 = day_window(date(2026, 11, 1), "America/New_York")  # 25-hour day
    t = summarize([_seg(w1 - 30 * M, w1)], "America/New_York", w0)
    assert len(t.by_slot) == 50 and t.by_slot[49] == 30 * M and sum(t.by_slot) == t.active_ms
