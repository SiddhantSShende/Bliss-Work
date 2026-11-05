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
