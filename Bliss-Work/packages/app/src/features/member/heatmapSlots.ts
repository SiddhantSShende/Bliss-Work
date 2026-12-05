import type { ActivityDaySlots } from "@taskboard/shared";

/**
 * Viewer-local heatmap data from the server's REAL half-hour slots.
 *
 * The server measures active time in 30-minute slots whose instants are UTC: slot `i` of a stored day covers
 * [startsAt + i*30min, startsAt + (i+1)*30min). It knows nothing about who is looking. This module turns those
 * instants into the VIEWER's weekday and clock slot with the zone database (`Intl`), so a half-hour offset
 * (Asia/Kolkata), a quarter-hour one (Asia/Kathmandu) and DST changes are all handled by the real rules — never
 * by `hour + offset` arithmetic.
 *
 * Nothing is invented: a day the server did not measure (`activeSlots === null`: legacy, or reconciled before slot
 * support) contributes nothing and is COUNTED so the UI can say so, and every measured millisecond lands in
 * exactly one local cell, so the grid always sums to the measured total.
 */

export const SLOT_MINUTES = 30;
export const SLOT_MS = SLOT_MINUTES * 60_000;
/** Local slots in a calendar day. */
export const LOCAL_SLOTS = (24 * 60) / SLOT_MINUTES;

/** A local time-of-day window, in minutes after local midnight; `endMinute` is exclusive. */
export interface WorkingWindow {
  startMinute: number;
  endMinute: number;
}

/** The default working window, 09:00–19:00 (the last slot shown starts at 18:30). One named setting so a future
 *  organisation or member preference replaces this value and nothing else. */
export const DEFAULT_WORKING_WINDOW: WorkingWindow = { startMinute: 9 * 60, endMinute: 19 * 60 };

export interface LocalSlotGrid {
  /** 7 weekdays (Monday first) x 48 local half-hours, in active ms, summed over the range. */
  grid: number[][];
  /** Everything the grid holds (= the sum of the measured days' slots). */
  measuredMs: number;
  /** Stored days with real slots / days without them (legacy, or reconciled before slot support). */
  measuredDays: number;
  unmeasuredDays: number;
  /** The zone the grid is in. */
  timeZone: string;
}

const formatters = new Map<string, Intl.DateTimeFormat>();

function formatterFor(timeZone: string): Intl.DateTimeFormat {
  let f = formatters.get(timeZone);
  if (!f) {
    f = new Intl.DateTimeFormat("en-US", {
      timeZone,
      hourCycle: "h23",
      year: "numeric",
      month: "numeric",
      day: "numeric",
      hour: "numeric",
      minute: "numeric",
    });
    formatters.set(timeZone, f);
  }
  return f;
}

/** The viewer's own IANA zone, or UTC where the runtime cannot say. */
export function viewerTimeZone(): string {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
  } catch {
    return "UTC";
  }
}

/** Whether the runtime's zone database knows `timeZone`. */
export function isValidTimeZone(timeZone: string): boolean {
  try {
    formatterFor(timeZone);
    return true;
  } catch {
    return false;
  }
}

interface LocalParts {
  /** 0 = Monday … 6 = Sunday. */
  weekday: number;
  /** 0..47 */
  slot: number;
}

function localParts(instantMs: number, timeZone: string): LocalParts {
  const parts = formatterFor(timeZone).formatToParts(new Date(instantMs));
  const num = (type: Intl.DateTimeFormatPartTypes) => Number(parts.find((p) => p.type === type)?.value ?? 0);
  // `Date.UTC` only turns the local calendar date into a weekday; no zone is applied to it.
  const sundayFirst = new Date(Date.UTC(num("year"), num("month") - 1, num("day"))).getUTCDay();
  return {
    weekday: (sundayFirst + 6) % 7,
    slot: (num("hour") % 24) * 2 + (num("minute") >= SLOT_MINUTES ? 1 : 0),
  };
}

/**
 * Convert the server's UTC slots to the viewer's weekday x half-hour grid.
 *
 * A slot is placed by its MIDPOINT, so in a zone whose offset is a multiple of 30 minutes (UTC, IST, most of the
 * world) every slot maps exactly onto one local slot. In a quarter-hour zone (Nepal +05:45) a UTC slot straddles
 * two local ones and the whole slot goes to the one holding its midpoint — at most 15 minutes of display
 * displacement, with the total preserved and nothing duplicated.
 *
 * On a DST "fall back" the repeated local hour folds into one cell (both passes are real activity); on "spring
 * forward" the skipped hour simply has no activity.
 */
export function toLocalSlotGrid(
  dailySlots: readonly ActivityDaySlots[] | undefined,
  timeZone: string = viewerTimeZone(),
): LocalSlotGrid {
  const zone = isValidTimeZone(timeZone) ? timeZone : "UTC";
  const grid = Array.from({ length: 7 }, () => new Array<number>(LOCAL_SLOTS).fill(0));
  let measuredMs = 0;
  let measuredDays = 0;
  let unmeasuredDays = 0;
  for (const day of dailySlots ?? []) {
    const start = Date.parse(day.startsAt);
    if (day.activeSlots == null || Number.isNaN(start)) {
      unmeasuredDays += 1;
      continue;
    }
    measuredDays += 1;
    day.activeSlots.forEach((ms, index) => {
      if (!(ms > 0)) return;
      const where = localParts(start + index * SLOT_MS + SLOT_MS / 2, zone);
      grid[where.weekday]![where.slot]! += ms;
      measuredMs += ms;
    });
  }
  return { grid, measuredMs, measuredDays, unmeasuredDays, timeZone: zone };
}

/** The local slot indexes a window covers: `[from, to)` in 0..48. */
export function windowSlotRange(window: WorkingWindow = DEFAULT_WORKING_WINDOW): { from: number; to: number } {
  const from = Math.max(0, Math.min(LOCAL_SLOTS, Math.floor(window.startMinute / SLOT_MINUTES)));
  const to = Math.max(from, Math.min(LOCAL_SLOTS, Math.ceil(window.endMinute / SLOT_MINUTES)));
  return { from, to };
}

/**
 * Active time inside / outside the working window, from the SAME converted grid the heatmap draws, so the two
 * can never disagree. `outsideMs = totalMs − insideMs`, and is never negative.
 */
export function windowSplit(
  grid: number[][],
  window: WorkingWindow = DEFAULT_WORKING_WINDOW,
): { totalMs: number; insideMs: number; outsideMs: number } {
  const { from, to } = windowSlotRange(window);
  let totalMs = 0;
  let insideMs = 0;
  for (const row of grid) {
    row.forEach((ms, slot) => {
      totalMs += ms;
      if (slot >= from && slot < to) insideMs += ms;
    });
  }
  return { totalMs, insideMs, outsideMs: Math.max(0, totalMs - insideMs) };
}

/** The busiest two consecutive local hours of the grid, or null with no measured time. */
export function peakLocalHours(grid: number[][]): { start: number; end: number; ms: number } | null {
  const perHour = Array.from({ length: 24 }, (_, h) =>
    grid.reduce((sum, row) => sum + (row[h * 2] ?? 0) + (row[h * 2 + 1] ?? 0), 0),
  );
  let best = -1;
  let bestMs = 0;
  for (let h = 0; h < 23; h++) {
    const ms = perHour[h]! + perHour[h + 1]!;
    if (ms > bestMs) {
      bestMs = ms;
      best = h;
    }
  }
  return best < 0 ? null : { start: best, end: best + 2, ms: bestMs };
}

/** Clock label for a local slot start, e.g. 570 -> "9:30 AM" (locale-formatted; no zone is applied). */
export function slotLabel(slot: number, locale?: string): string {
  const minutes = slot * SLOT_MINUTES;
  return new Date(2000, 0, 1, Math.floor(minutes / 60), minutes % 60).toLocaleTimeString(locale, {
    hour: "numeric",
    minute: "2-digit",
  });
}
