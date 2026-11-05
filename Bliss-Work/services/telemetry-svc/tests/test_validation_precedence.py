"""Phase 7 validation: source precedence, written from the requirement list
rather than from the implementation. Pure (no database). Each test names the
scenario number from the validation brief."""
from __future__ import annotations

import itertools
import random

from app.reconcile import Iv, reconcile, summarize

MIN = 60_000
W0, W1 = 0, 60 * MIN


def iv(source, state, a, b, device="A", reason=None, meeting=False, conf=None):
    default = {"cursor_primary": 90, "legacy_os": 60, "legacy_renderer": 55, "server_derived": 20}
    return Iv(source=source, state=state, start=a * MIN, end=b * MIN, device=device,
              confidence=conf or default[source], reason=reason, meeting=meeting)


def totals(ivs):
    return summarize(reconcile(ivs, W0, W1))


def test_1_cursor_active_beats_legacy_idle():
    t = totals([iv("cursor_primary", "ACTIVE", 0, 10), iv("legacy_renderer", "IDLE", 0, 10)])
    assert (t.active_ms, t.idle_ms) == (10 * MIN, 0)
    assert t.by_source == {"cursor_primary": {"ACTIVE": 10 * MIN}}


def test_2_cursor_idle_beats_legacy_active():
    # The legacy renderer cannot see input that goes to other windows.
    t = totals([iv("cursor_primary", "IDLE", 0, 10), iv("legacy_os", "ACTIVE", 0, 10)])
    assert (t.active_ms, t.idle_ms) == (0, 10 * MIN)


def test_3_cursor_unavailable_legacy_active_fills():
    t = totals([iv("legacy_renderer", "ACTIVE", 0, 10)])
    assert t.active_ms == 10 * MIN and t.by_source == {"legacy_renderer": {"ACTIVE": 10 * MIN}}


def test_4_cursor_unavailable_legacy_idle_fills():
    t = totals([iv("legacy_os", "IDLE", 0, 10)])
    assert (t.active_ms, t.idle_ms) == (0, 10 * MIN)


def test_5_identical_intervals_count_once():
    t = totals([iv("cursor_primary", "ACTIVE", 0, 10), iv("legacy_os", "ACTIVE", 0, 10),
                iv("legacy_renderer", "ACTIVE", 0, 10), iv("cursor_primary", "ACTIVE", 0, 10)])
    assert t.active_ms == 10 * MIN
    assert t.observed_ms == 10 * MIN


def test_6_conflicting_different_timestamps_legacy_fills_only_the_remainder():
    t = totals([iv("cursor_primary", "ACTIVE", 0, 10), iv("legacy_renderer", "ACTIVE", 5, 20)])
    assert t.active_ms == 20 * MIN
    assert t.by_source["cursor_primary"]["ACTIVE"] == 10 * MIN
    assert t.by_source["legacy_renderer"]["ACTIVE"] == 10 * MIN  # 10..20 only

    t = totals([iv("cursor_primary", "IDLE", 0, 10), iv("legacy_renderer", "ACTIVE", 5, 20)])
    assert t.idle_ms == 10 * MIN and t.active_ms == 10 * MIN  # legacy active only 10..20
    assert t.by_source["cursor_primary"] == {"IDLE": 10 * MIN}


def test_7_missing_cursor_events_are_filled_by_legacy_only_in_the_gap():
    t = totals([iv("cursor_primary", "ACTIVE", 0, 5), iv("cursor_primary", "ACTIVE", 10, 15),
                iv("legacy_renderer", "IDLE", 0, 15)])
    assert (t.active_ms, t.idle_ms) == (10 * MIN, 5 * MIN)
    assert t.by_source["legacy_renderer"] == {"IDLE": 5 * MIN}


def test_8_10_delayed_duplicated_and_out_of_order_arrival_changes_nothing():
    base = [iv("cursor_primary", "ACTIVE", 0, 6), iv("cursor_primary", "IDLE", 6, 12),
            iv("legacy_os", "ACTIVE", 3, 20), iv("legacy_renderer", "IDLE", 0, 30),
            iv("server_derived", "UNKNOWN", 0, 40)]
    ref = totals(base)
    rng = random.Random(3)
    for _ in range(200):
        shuffled = base[:] + [rng.choice(base) for _ in range(rng.randint(0, 6))]  # duplicates
        rng.shuffle(shuffled)
        t = totals(shuffled)
        assert (t.active_ms, t.idle_ms, t.unknown_ms) == (ref.active_ms, ref.idle_ms, ref.unknown_ms)
        assert t.by_source == ref.by_source


def test_8_a_late_cursor_interval_takes_authority_from_legacy_that_arrived_first():
    legacy = [iv("legacy_renderer", "ACTIVE", 0, 30)]
    before = totals(legacy)
    after = totals(legacy + [iv("cursor_primary", "IDLE", 10, 20)])
    assert before.active_ms == 30 * MIN
    assert after.active_ms == 20 * MIN and after.idle_ms == 10 * MIN  # authority restored, nothing added


def test_11_multiple_devices_conflicting_states_are_unioned_not_summed():
    # Laptop ACTIVE and phone IDLE for the same ten minutes: ten minutes, active.
    t = totals([iv("cursor_primary", "ACTIVE", 0, 10, "A"), iv("cursor_primary", "IDLE", 0, 10, "B")])
    assert (t.active_ms, t.idle_ms) == (10 * MIN, 0)
    # Partial overlap: 0..10 and 5..15 active = 15 minutes, not 20.
    t = totals([iv("cursor_primary", "ACTIVE", 0, 10, "A"), iv("cursor_primary", "ACTIVE", 5, 15, "B")])
    assert t.active_ms == 15 * MIN
    # A locked machine does not outrank another that is merely idle.
    t = totals([iv("cursor_primary", "AWAY", 0, 10, "A", reason="lock"), iv("cursor_primary", "IDLE", 0, 10, "B")])
    assert (t.idle_ms, t.away_ms) == (10 * MIN, 0)
    # …but a declared break outranks idleness.
    t = totals([iv("cursor_primary", "AWAY", 0, 10, "A", reason="break"), iv("cursor_primary", "IDLE", 0, 10, "B")])
    assert (t.away_ms, t.idle_ms) == (10 * MIN, 0)


def test_unobserved_time_is_never_invented():
    t = totals([iv("cursor_primary", "ACTIVE", 0, 10)])
    assert t.observed_ms == 10 * MIN  # 50 minutes of the hour are simply not claimed


def test_server_inference_never_overrides_any_observation():
    t = totals([iv("cursor_primary", "IDLE", 10, 20), iv("server_derived", "UNKNOWN", 0, 60)])
    assert t.idle_ms == 10 * MIN and t.unknown_ms == 50 * MIN


def test_totals_never_exceed_the_window_under_random_mixes():
    rng = random.Random(11)
    sources = ["cursor_primary", "legacy_os", "legacy_renderer", "server_derived"]
    states = ["ACTIVE", "IDLE", "AWAY", "MEETING", "UNKNOWN"]
    for _ in range(300):
        ivs = []
        for _ in range(rng.randint(1, 40)):
            a = rng.randint(-10, 70)
            b = a + rng.randint(1, 30)
            s = rng.choice(sources)
            st = rng.choice(["UNKNOWN"] if s == "server_derived" else states)
            ivs.append(iv(s, st, a, b, rng.choice("ABC"), reason="lock" if st == "AWAY" else None))
        t = totals(ivs)
        assert t.observed_ms <= W1 - W0 + 0
        segs = reconcile(ivs, W0, W1)
        for x, y in itertools.pairwise(segs):
            assert x.end <= y.start  # no overlap, ever


def test_two_concurrent_sessions_do_not_double_count_unknown_time():
    """Phase 7 defect: two open tabs produced two overlapping server inferences and
    each filled the same unobserved hour, giving 120 minutes in a 60-minute window."""
    a = Iv(source="server_derived", state="UNKNOWN", start=0, end=60 * MIN, session="s1", confidence=20)
    b = Iv(source="server_derived", state="UNKNOWN", start=0, end=60 * MIN, session="s2", confidence=20)
    t = totals([a, b])
    assert t.unknown_ms == 60 * MIN
    assert sum(v for per in t.by_source.values() for v in per.values()) == 60 * MIN  # rec_online_ms basis
    # staggered overlap: 0..40 and 20..60 is one continuous hour
    t = totals([Iv(source="server_derived", state="UNKNOWN", start=0, end=40 * MIN, session="s1", confidence=20),
                Iv(source="server_derived", state="UNKNOWN", start=20 * MIN, end=60 * MIN, session="s2", confidence=20)])
    assert t.unknown_ms == 60 * MIN
