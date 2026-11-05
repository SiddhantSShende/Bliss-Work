"""Indicators that a day of reported activity deserves a human look.

What this is NOT. Everything the cursor engine reports is a CLAIM made by software on the
member's machine. No server can verify that a person was at a keyboard, and nothing here
claims to: these are statistical flags about the DATA ("this pattern is unusual"), never a
finding about a PERSON ("this person cheated"), and every rule below lists the ordinary,
innocent explanation it can also have. They exist so that a reader of the numbers is told
where the numbers are least trustworthy, not so that anyone is accused.

What this does NOT do: no screen contents, no input contents, no content of any kind is
examined. Every rule works on the intervals the record already holds (state, start, end,
which source, which device, when it arrived) and on counts the server kept while accepting
or refusing them.

Pure: no I/O, no clock. Times are epoch milliseconds.
"""
from __future__ import annotations

from dataclasses import dataclass

from .reconcile import Segment, Totals

H = 3_600_000
MIN = 60_000

# A pause shorter than this does not end a "continuous" stretch (people pause to think).
RUN_GAP_MS = 5 * MIN
# The connection record is the server's own; a session's end is its last beat, so allow for
# the beat interval and a missed one before calling activity "without a connection".
CONNECTION_SLACK_MS = 3 * MIN

LEVELS = ("info", "review")


@dataclass(frozen=True)
class Indicator:
    code: str
    level: str  # 'info' | 'review'
    value: int  # milliseconds for *_ms codes, otherwise a count

    def as_json(self) -> dict:
        return {"code": self.code, "level": self.level, "value": self.value}


def longest_active_run_ms(segments: list[Segment], gap_ms: int = RUN_GAP_MS) -> int:
    """Longest stretch of ACTIVE/FOCUS in which no break exceeds `gap_ms`. The stretch counts the
    time between its first and last active instant, so a run with small pauses is one run."""
    best = 0
    start: int | None = None
    last_end = 0
    for s in sorted(segments, key=lambda x: x.start):
        if s.state not in ("ACTIVE", "FOCUS"):
            continue
        if start is None or s.start - last_end > gap_ms:
            start = s.start
        last_end = s.end
        best = max(best, last_end - start)
    return best


def uncorroborated_ms(active: list[tuple[int, int]], sessions: list[tuple[int, int]]) -> int:
    """Milliseconds of `active` NOT covered by any server-observed connection (padded by the slack).

    A connection is a session the SERVER recorded from an authenticated heartbeat, so activity
    claimed while no connection existed is the one claim the server can partly cross-check.
    The innocent explanation is offline work delivered later; the indicator says so, it does not
    treat it as wrong."""
    padded = sorted((s - CONNECTION_SLACK_MS, e + CONNECTION_SLACK_MS) for s, e in sessions)
    merged: list[list[int]] = []
    for s, e in padded:
        if merged and s <= merged[-1][1]:
            merged[-1][1] = max(merged[-1][1], e)
        else:
            merged.append([s, e])
    total = 0
    for a, b in active:
        cursor = a
        for s, e in merged:
            if e <= cursor:
                continue
            if s >= b:
                break
            if s > cursor:
                total += s - cursor
            cursor = max(cursor, e)
            if cursor >= b:
                break
        if cursor < b:
            total += b - cursor
    return total


def detect(
    *,
    segments: list[Segment],
    totals: Totals,
    cursor_active_ms: int,
    uncorroborated_active_ms: int,
    late_bulk_ms: int,
    active_devices: int,
    shared_devices: int,
    accepted: int,
    rejected: int,
    quota_hits: int,
) -> list[Indicator]:
    out: list[Indicator] = []

    # Hours of input with no break longer than five minutes. Innocent: very focused work with
    # short pauses, a long call spent typing notes. Past eight hours it is rare enough to say so.
    run = longest_active_run_ms(segments)
    if run >= 8 * H:
        out.append(Indicator("continuous_active", "review", run))
    elif run >= 5 * H:
        out.append(Indicator("continuous_active", "info", run))

    # A very long active day overall. Innocent: a long shift, a crunch, or several devices.
    if totals.active_ms >= 16 * H:
        out.append(Indicator("very_long_active_day", "review", totals.active_ms))
    elif totals.active_ms >= 12 * H:
        out.append(Indicator("very_long_active_day", "info", totals.active_ms))

    # Activity claimed while the server saw no authenticated connection. Innocent: working offline
    # and delivering later (flights, bad networks) — which is exactly what the outbox is for.
    if cursor_active_ms > 0 and uncorroborated_active_ms >= 60 * MIN and uncorroborated_active_ms * 4 >= cursor_active_ms:
        out.append(Indicator("active_without_connection", "review" if uncorroborated_active_ms >= 3 * H else "info", uncorroborated_active_ms))

    # A large share of the day arrived more than a day after it happened. Innocent: offline recovery.
    if late_bulk_ms >= 2 * H:
        out.append(Indicator("late_bulk_delivery", "info", late_bulk_ms))

    # Many distinct devices claiming activity in one day. Innocent: several browsers and machines.
    if active_devices >= 6:
        out.append(Indicator("many_devices", "info", active_devices))

    # A device id that other people in the organisation also use. Innocent: a shared computer.
    if shared_devices >= 1:
        out.append(Indicator("shared_device", "info", shared_devices))

    # The server refused a lot of what this person's client sent. Innocent: a client/server version mismatch.
    if rejected >= 100 or (rejected >= 20 and rejected >= accepted):
        out.append(Indicator("many_rejected_intervals", "review", rejected))

    # The daily storage quota was reached. Innocent: almost never; an honest client emits hundreds a day.
    if quota_hits >= 1:
        out.append(Indicator("daily_quota_reached", "review", quota_hits))

    return out
