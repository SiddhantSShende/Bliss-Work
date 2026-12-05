"""Reconciliation: many overlapping, differently-trusted observations → one
timeline in which every instant is counted exactly once.

This is the ONLY place source precedence is decided. Dashboards, the rollup and
the live summary all call it; none of them re-implements a tie-break.

── The rules ────────────────────────────────────────────────────────────────
1. PER DEVICE, the most authoritative source that observed an instant wins that
   instant (cursor_primary > legacy_os > legacy_renderer > server_derived). A
   lesser source is consulted only for instants the better one did not observe —
   which is exactly "legacy is a fallback, and the cursor engine resumes
   authority the moment it is back": the choice is made instant by instant, so
   there is no mode to switch and nothing to get stuck in.
   A better source reporting IDLE beats a lesser one reporting ACTIVE. That is
   deliberate (the legacy renderer cannot see input that goes to other windows).
2. ACROSS DEVICES the states are unioned by strength: a person interacting on any
   device is active, whatever another device thinks. Strength order:
       ACTIVE/FOCUS > MEETING > AWAY(break) > IDLE > AWAY(other) > DISCONNECTED > UNKNOWN
   A declared break outranks idleness (it must stay distinguishable); being
   locked on one machine does not outrank another machine merely sitting idle.
3. `server_derived` intervals are not a device's observation but the server's own
   inference (a heartbeat with nothing behind it). They fill only instants that
   NO device observed, and only ever as UNKNOWN/DISCONNECTED.
4. Durations are never added. The output is a partition of the window into
   non-overlapping segments, so totals cannot exceed the window and two sources
   reporting the same minute produce one minute.
5a. MEETING comes ONLY from `server_meeting` intervals: messaging-svc's record of when
   a person was in a call (meeting_sync.py), treated as one more pseudo-device. Because
   MEETING outranks IDLE/AWAY/UNKNOWN in rule 2 but not ACTIVE, sitting through a call is
   not idleness, and typing during one is ACTIVE *and* in a meeting. A client can no longer
   claim MEETING (intervals.validate refuses it), so a member cannot invent meeting time and
   a real meeting is counted even if their client is closed.
5. Meeting time is an overlay, not a state: a person who is ACTIVE in a meeting
   is ACTIVE *and* in a meeting. `Segment.meeting` carries it, and meeting_ms
   sums it across all devices.

Pure: no I/O, no clock, deterministic. Times are epoch milliseconds.
"""
from __future__ import annotations

from dataclasses import dataclass, field, replace
from datetime import datetime, timedelta, timezone
from zoneinfo import ZoneInfo

SLOT_MS = 1_800_000
SLOTS_PER_DAY = 48
SOURCE_TIER = {"cursor_primary": 0, "server_meeting": 0, "legacy_os": 1, "legacy_renderer": 2, "server_derived": 3}
_NO_DEVICE = "~"


@dataclass(frozen=True, slots=True)
class Iv:
    """One observation. `device` falls back to the session (then to a shared
    pseudo-device) so that rows from clients that send no device id still resolve
    against *something* rather than colliding with every other such client."""

    source: str
    state: str
    start: int
    end: int
    device: str | None = None
    session: str | None = None
    confidence: int = 50
    task: str | None = None
    reason: str | None = None
    meeting: bool = False

    @property
    def device_key(self) -> str:
        return self.device or (f"s:{self.session}" if self.session else _NO_DEVICE)


@dataclass(frozen=True, slots=True)
class Segment:
    start: int
    end: int
    state: str
    source: str
    confidence: int
    task: str | None = None
    reason: str | None = None
    meeting: bool = False

    @property
    def ms(self) -> int:
        return self.end - self.start


def _rank(state: str, reason: str | None) -> int:
    """Lower is stronger."""
    if state in ("ACTIVE", "FOCUS"):
        return 0
    if state == "MEETING":
        return 1
    if state == "AWAY":
        return 2 if reason == "break" else 4
    if state == "IDLE":
        return 3
    if state == "DISCONNECTED":
        return 5
    return 6  # UNKNOWN


def _key(iv: Iv, *, by_tier: bool) -> tuple:
    """Sort key for 'which of these covering intervals wins'. Smaller wins."""
    tier = SOURCE_TIER.get(iv.source, 9)
    rank = _rank(iv.state, iv.reason)
    # A task-bearing FOCUS beats a bare ACTIVE of the same strength so the
    # attribution is not lost to a tie.
    focus = 0 if iv.task else 1
    if by_tier:
        return (tier, rank, focus, -iv.confidence)
    return (rank, focus, tier, -iv.confidence)


def _sweep(intervals: list[Iv]) -> list[tuple[int, int, list[Iv]]]:
    """Yield (start, end, covering) for each maximal stretch with a constant
    covering set, using a sorted-boundary sweep (O(n log n), small active set)."""
    events: list[tuple[int, int, int]] = []  # (time, +1 add / -1 remove, index)
    for i, iv in enumerate(intervals):
        if iv.end > iv.start:
            events.append((iv.start, 1, i))
            events.append((iv.end, -1, i))
    events.sort(key=lambda e: (e[0], e[1]))  # removals before additions at a tie
    out: list[tuple[int, int, list[Iv]]] = []
    active: dict[int, Iv] = {}
    prev: int | None = None
    n = len(events)
    i = 0
    while i < n:
        t = events[i][0]
        if prev is not None and active and t > prev:
            out.append((prev, t, list(active.values())))
        while i < n and events[i][0] == t:
            _, kind, idx = events[i]
            if kind == 1:
                active[idx] = intervals[idx]
            else:
                active.pop(idx, None)
            i += 1
        prev = t
    return out


@dataclass(slots=True)
class _Seg:
    start: int
    end: int
    iv: Iv  # the winning observation
    meeting: bool


def _per_device(intervals: list[Iv]) -> list[_Seg]:
    """Rule 1: within one device, the best source wins each instant."""
    segs: list[_Seg] = []
    for stretch in _sweep(intervals):
        start, end, covering = stretch
        best_tier = min(SOURCE_TIER.get(c.source, 9) for c in covering)
        tier_group = [c for c in covering if SOURCE_TIER.get(c.source, 9) == best_tier]
        winner = min(tier_group, key=lambda c: _key(c, by_tier=False))
        meeting = any(c.meeting or c.state == "MEETING" for c in tier_group)
        segs.append(_Seg(start, end, winner, meeting))
    return segs


def reconcile(intervals: list[Iv], window_start: int, window_end: int) -> list[Segment]:
    """The deduplicated timeline of [window_start, window_end)."""
    clipped: list[Iv] = []
    for iv in intervals:
        s, e = max(iv.start, window_start), min(iv.end, window_end)
        if e > s:
            clipped.append(replace(iv, start=s, end=e))

    by_device: dict[str, list[Iv]] = {}
    server: list[Iv] = []
    for iv in clipped:
        if iv.source == "server_derived":
            server.append(iv)
        else:
            by_device.setdefault(iv.device_key, []).append(iv)

    # Rule 1, then flatten every device's winning segments into one pool.
    pool: list[Iv] = []
    for dev_intervals in by_device.values():
        for seg in _per_device(dev_intervals):
            w = seg.iv
            pool.append(
                Iv(
                    source=w.source, state=w.state, start=seg.start, end=seg.end,
                    device=w.device_key, confidence=w.confidence, task=w.task,
                    reason=w.reason, meeting=seg.meeting,
                )
            )

    # Rule 2: union across devices by strength.
    segments: list[Segment] = []
    for start, end, covering in _sweep(pool):
        winner = min(covering, key=lambda c: _key(c, by_tier=False))
        meeting = any(c.meeting or c.state == "MEETING" for c in covering)
        segments.append(
            Segment(start, end, winner.state, winner.source, winner.confidence,
                    winner.task, winner.reason, meeting)
        )

    # Rule 3: the server's inference fills only what no device observed.
    if server:
        observed = [(s.start, s.end) for s in segments]
        # Union the inferences first: two concurrent sessions (two tabs) or a
        # duplicated row would otherwise each fill the same unobserved minute and
        # count it twice (found in Phase 7 validation: 2 sessions x 1 h = 120 min).
        for iv in _union_server(server):
            segments.extend(_uncovered(iv, observed))

    segments.sort(key=lambda s: s.start)
    return _merge(segments)


def _union_server(server: list[Iv]) -> list[Iv]:
    """Merge overlapping server inferences into disjoint ones (strongest state and
    highest confidence win the merged stretch; the server only ever infers
    UNKNOWN/DISCONNECTED, so this is a plain interval union)."""
    merged: list[Iv] = []
    for iv in sorted(server, key=lambda i: (i.start, i.end)):
        if merged and iv.start <= merged[-1].end:
            p = merged[-1]
            state = p.state if _rank(p.state, None) <= _rank(iv.state, None) else iv.state
            merged[-1] = replace(p, end=max(p.end, iv.end), state=state, confidence=max(p.confidence, iv.confidence))
        else:
            merged.append(iv)
    return merged


def _uncovered(iv: Iv, observed: list[tuple[int, int]]) -> list[Segment]:
    """The parts of `iv` that overlap none of `observed` (sorted, non-overlapping)."""
    out: list[Segment] = []
    cursor = iv.start
    for s, e in observed:
        if e <= cursor:
            continue
        if s >= iv.end:
            break
        if s > cursor:
            out.append(_server_segment(iv, cursor, s))
        cursor = max(cursor, e)
        if cursor >= iv.end:
            break
    if cursor < iv.end:
        out.append(_server_segment(iv, cursor, iv.end))
    return out


def _server_segment(iv: Iv, start: int, end: int) -> Segment:
    return Segment(start, end, iv.state, "server_derived", iv.confidence, None, None, False)


def _merge(segments: list[Segment]) -> list[Segment]:
    merged: list[Segment] = []
    for s in segments:
        if merged:
            p = merged[-1]
            if (
                p.end == s.start and p.state == s.state and p.source == s.source
                and p.task == s.task and p.reason == s.reason and p.meeting == s.meeting
            ):
                merged[-1] = Segment(
                    p.start, s.end, p.state, p.source, min(p.confidence, s.confidence),
                    p.task, p.reason, p.meeting,
                )
                continue
        merged.append(s)
    return merged


# ── Totals ────────────────────────────────────────────────────────────────────
@dataclass
class Totals:
    active_ms: int = 0
    idle_ms: int = 0
    away_ms: int = 0
    meeting_ms: int = 0
    task_active_ms: int = 0
    unknown_ms: int = 0
    # Time known to be BREAK (a subset of away_ms): kept separate so a declared
    # break is never reported as idleness, and idleness is never reported as one.
    break_ms: int = 0
    by_source: dict[str, dict[str, int]] = field(default_factory=dict)
    by_hour: list[int] = field(default_factory=lambda: [0] * 24)
    # ACTIVE ms per 30-minute slot of the day window (slot 0 starts at the window start; 00:00 UTC in
    # production). At least SLOTS_PER_DAY long (a 25-hour local day has 50). Every ms of active_ms lands in
    # exactly one slot: sum(by_slot) == active_ms.
    by_slot: list[int] = field(default_factory=lambda: [0] * SLOTS_PER_DAY)
    by_task: dict[str, int] = field(default_factory=dict)
    # Indicators from anomaly.detect() — statistical flags about the data, set by the store layer.
    anomalies: list[dict] = field(default_factory=list)

    @property
    def observed_ms(self) -> int:
        return self.active_ms + self.idle_ms + self.away_ms + self.unknown_ms


def summarize(segments: list[Segment], tz: str = "UTC", window_start: int = 0) -> Totals:
    """Fold a reconciled timeline into the numbers the dashboards show.

    `active_ms` counts ACTIVE and FOCUS; `task_active_ms` is the part of it with
    a task attached, so unattributed active time is simply the difference.
    MEETING-state time (sitting in a call without interacting) is NOT idle and is
    reported as meeting_ms; ACTIVE time inside a meeting is counted in BOTH
    active_ms and meeting_ms, because it is both.
    """
    zone = ZoneInfo(tz)
    t = Totals()
    for s in segments:
        ms = s.ms
        state = s.state
        label = "ACTIVE" if state in ("ACTIVE", "FOCUS") else state
        t.by_source.setdefault(s.source, {})
        t.by_source[s.source][label] = t.by_source[s.source].get(label, 0) + ms
        if state in ("ACTIVE", "FOCUS"):
            t.active_ms += ms
            _add_hours(t.by_hour, s.start, s.end, zone)
            _add_slots(t.by_slot, window_start, s.start, s.end)
            if s.task:
                t.task_active_ms += ms
                t.by_task[s.task] = t.by_task.get(s.task, 0) + ms
        elif state == "IDLE":
            t.idle_ms += ms
        elif state == "AWAY":
            t.away_ms += ms
            if s.reason == "break":
                t.break_ms += ms
        elif state in ("UNKNOWN", "DISCONNECTED"):
            t.unknown_ms += ms
        if s.meeting or state == "MEETING":
            t.meeting_ms += ms
    return t


def _add_slots(slots: list[int], window_start: int, start: int, end: int) -> None:
    """Spread [start, end) over 30-minute slots counted from `window_start`, splitting at each slot boundary.

    Pure interval overlap at millisecond precision — nothing rounded, nothing copied — so the slots receive
    exactly `end - start` (the part at or after the window start; segments are clipped to the window upstream).
    """
    t = max(start, window_start)
    while t < end:
        index = (t - window_start) // SLOT_MS
        boundary = window_start + (index + 1) * SLOT_MS
        step = min(end, boundary) - t
        if index >= len(slots):
            slots.extend([0] * (index + 1 - len(slots)))
        slots[index] += step
        t += step


def _add_hours(buckets: list[int], start: int, end: int, zone: ZoneInfo) -> None:
    """Spread [start, end) over local hours, splitting at each hour boundary."""
    t = start
    while t < end:
        local = datetime.fromtimestamp(t / 1000, tz=timezone.utc).astimezone(zone)
        off_ms = int(local.utcoffset().total_seconds() * 1000) if local.utcoffset() else 0
        local_ms = t + off_ms
        hour = (local_ms // 3_600_000) % 24
        boundary = ((local_ms // 3_600_000) + 1) * 3_600_000 - off_ms
        step = min(end, boundary) - t
        buckets[int(hour)] += step
        t += step


def day_window(day, tz: str) -> tuple[int, int]:
    """[start, end) of a local calendar day as epoch milliseconds."""
    zone = ZoneInfo(tz)
    start = datetime(day.year, day.month, day.day, tzinfo=zone)
    # The end is the next calendar date's midnight, not start + 24 h, so a
    # 23- or 25-hour day across a DST change is exact.
    nxt = day + timedelta(days=1)
    end = datetime(nxt.year, nxt.month, nxt.day, tzinfo=zone)
    return int(start.timestamp() * 1000), int(end.timestamp() * 1000)
