import { describe, expect, it } from "vitest";
import type { ActivityDaySlots } from "@taskboard/shared";
import fixture from "./__fixtures__/memberWeekSlots.json";
import {
  DEFAULT_WORKING_WINDOW,
  isValidTimeZone,
  peakLocalHours,
  slotLabel,
  toLocalSlotGrid,
  viewerTimeZone,
  windowSlotRange,
  windowSplit,
} from "./heatmapSlots";

const MIN = 60_000;
const HOUR = 60 * MIN;

/** One UTC day with `minutes` of ACTIVE time starting at each given UTC `HH:MM` slot start. */
function day(date: string, active: Record<string, number> = {}, measurement: "reconciled" | "legacy" = "reconciled"): ActivityDaySlots {
  const slots = new Array<number>(48).fill(0);
  for (const [hhmm, minutes] of Object.entries(active)) {
    const [h, m] = hhmm.split(":").map(Number) as [number, number];
    slots[h * 2 + (m >= 30 ? 1 : 0)]! += minutes * MIN;
  }
  return { date, startsAt: `${date}T00:00:00.000Z`, activeSlots: slots, measurement };
}
const nonZero = (row: number[]) => row.map((ms, i) => [i, ms / MIN] as const).filter(([, ms]) => ms > 0);

describe("toLocalSlotGrid — time zones", () => {
  // 2026-12-01 is a Tuesday (index 1).
  it("Asia/Kolkata (+05:30): 09:00–10:00 local is 03:30–04:30 UTC and lands on local slots 18 and 19", () => {
    const g = toLocalSlotGrid([day("2026-12-01", { "03:30": 30, "04:00": 30 })], "Asia/Kolkata");
    expect(nonZero(g.grid[1]!)).toEqual([[18, 30], [19, 30]]);
    expect(g.measuredMs).toBe(HOUR);
  });

  it.each([
    ["09:30–10:30", { "04:00": 30, "04:30": 30 }, [[19, 30], [20, 30]]],
    ["18:00–19:00", { "12:30": 30, "13:00": 30 }, [[36, 30], [37, 30]]],
    ["08:30–09:30", { "03:00": 30, "03:30": 30 }, [[17, 30], [18, 30]]],
  ] as const)("IST %s", (_label, active, expected) => {
    const g = toLocalSlotGrid([day("2026-12-01", active)], "Asia/Kolkata");
    expect(nonZero(g.grid[1]!)).toEqual(expected);
  });

  it("IST 11:45–14:15 spreads 15 + 4x30 + 15 minutes over SIX local slots", () => {
    // UTC 06:15–08:45, stored as the server stores it: whole-slot overlap durations.
    const g = toLocalSlotGrid([day("2026-12-01", { "06:00": 15, "06:30": 30, "07:00": 30, "07:30": 30, "08:00": 30, "08:30": 15 })], "Asia/Kolkata");
    expect(nonZero(g.grid[1]!)).toEqual([[23, 15], [24, 30], [25, 30], [26, 30], [27, 30], [28, 15]]);
    expect(g.measuredMs).toBe(150 * MIN);
  });

  it("UTC viewer: the slot index is the UTC slot index", () => {
    const g = toLocalSlotGrid([day("2026-12-01", { "09:00": 30, "09:30": 30 })], "UTC");
    expect(nonZero(g.grid[1]!)).toEqual([[18, 30], [19, 30]]);
  });

  it("America/Los_Angeles (UTC-8 in December): 03:30 UTC Tuesday is 19:30 Monday", () => {
    const g = toLocalSlotGrid([day("2026-12-01", { "03:30": 30 })], "America/Los_Angeles");
    expect(nonZero(g.grid[0]!)).toEqual([[39, 30]]); // Monday
    expect(g.grid[1]!.every((ms) => ms === 0)).toBe(true);
  });

  it("the local weekday changes when local midnight is crossed (UTC Tuesday 20:00 is Wednesday 01:30 in IST)", () => {
    const g = toLocalSlotGrid([day("2026-12-01", { "20:00": 30 })], "Asia/Kolkata");
    expect(nonZero(g.grid[2]!)).toEqual([[3, 30]]);
  });

  it("a stretch crossing local midnight is split between two weekdays, losing nothing", () => {
    // 18:00–19:00 UTC Tuesday = 23:30–00:30 IST: slot 47 of Tuesday and slot 0 of Wednesday.
    const g = toLocalSlotGrid([day("2026-12-01", { "18:00": 30, "18:30": 30 })], "Asia/Kolkata");
    expect(nonZero(g.grid[1]!)).toEqual([[47, 30]]);
    expect(nonZero(g.grid[2]!)).toEqual([[0, 30]]);
    expect(g.measuredMs).toBe(HOUR);
  });

  it("Asia/Kathmandu (+05:45): a quarter-hour zone keeps the total and moves a slot by at most 15 minutes", () => {
    const g = toLocalSlotGrid([day("2026-12-01", { "03:30": 30 })], "Asia/Kathmandu");
    // 03:30–04:00 UTC is 09:15–09:45 local; its midpoint 09:30 puts it in local slot 19.
    expect(nonZero(g.grid[1]!)).toEqual([[19, 30]]);
    expect(g.measuredMs).toBe(30 * MIN);
  });

  it("DST spring forward (America/New_York, Sunday 2026-03-08): the skipped hour is empty, nothing is lost", () => {
    // 06:30–07:30 UTC = 01:30 EST, then 03:00–03:30 EDT (02:00–03:00 does not exist).
    const g = toLocalSlotGrid([day("2026-03-08", { "06:30": 30, "07:00": 30 })], "America/New_York");
    expect(nonZero(g.grid[6]!)).toEqual([[3, 30], [6, 30]]);
    expect(g.measuredMs).toBe(HOUR);
  });

  it("DST fall back (Sunday 2026-11-01): the repeated local hour folds into one cell and keeps both passes", () => {
    // 05:30 UTC = 01:30 EDT, 06:30 UTC = 01:30 EST — the same local slot, twice.
    const g = toLocalSlotGrid([day("2026-11-01", { "05:30": 30, "06:30": 30 })], "America/New_York");
    expect(nonZero(g.grid[6]!)).toEqual([[3, 60]]);
  });

  it("falls back to UTC for an unknown zone instead of throwing", () => {
    const g = toLocalSlotGrid([day("2026-12-01", { "09:00": 30 })], "Mars/Olympus");
    expect(g.timeZone).toBe("UTC");
    expect(isValidTimeZone("Mars/Olympus")).toBe(false);
    expect(isValidTimeZone("Asia/Kolkata")).toBe(true);
  });

  it("is a pure function of its input (calling twice, or reversing the days, gives the same grid)", () => {
    const days = [day("2026-12-01", { "04:00": 30 }), day("2026-12-02", { "05:00": 12 })];
    const a = toLocalSlotGrid(days, "Asia/Kolkata");
    const b = toLocalSlotGrid([...days].reverse(), "Asia/Kolkata");
    expect(a.grid).toEqual(b.grid);
    expect(toLocalSlotGrid(days, "Asia/Kolkata").grid).toEqual(a.grid);
  });
});

describe("toLocalSlotGrid — honesty about missing slots", () => {
  it("counts unmeasured days and never fabricates half-hour data for them", () => {
    const legacy: ActivityDaySlots = { date: "2026-11-30", startsAt: "2026-11-30T00:00:00.000Z", activeSlots: null, measurement: "legacy" };
    const slotless: ActivityDaySlots = { date: "2026-11-29", startsAt: "2026-11-29T00:00:00.000Z", activeSlots: null, measurement: "reconciled" };
    const g = toLocalSlotGrid([legacy, slotless, day("2026-12-01", { "04:00": 30 })], "UTC");
    expect(g.unmeasuredDays).toBe(2);
    expect(g.measuredDays).toBe(1);
    expect(g.measuredMs).toBe(30 * MIN);
  });

  it("an older server (no dailySlots at all) yields an empty, fully-unmeasured result", () => {
    const g = toLocalSlotGrid(undefined, "UTC");
    expect(g).toMatchObject({ measuredMs: 0, measuredDays: 0, unmeasuredDays: 0 });
  });
});

describe("windowSplit — outside-hours arithmetic", () => {
  it("is exactly total − inside and never negative", () => {
    const g = toLocalSlotGrid([day("2026-12-01", { "02:30": 30, "04:00": 30, "13:30": 30 })], "Asia/Kolkata");
    // IST: 08:00 (outside), 09:30 (inside), 19:00 (outside: the window ends at 19:00 exclusive)
    expect(windowSplit(g.grid)).toEqual({ totalMs: 90 * MIN, insideMs: 30 * MIN, outsideMs: 60 * MIN });
    expect(windowSplit(g.grid, { startMinute: 0, endMinute: 24 * 60 }).outsideMs).toBe(0);
  });

  it("includes the 18:00–19:00 hour in the default window (09:00–19:00)", () => {
    expect(windowSlotRange(DEFAULT_WORKING_WINDOW)).toEqual({ from: 18, to: 38 });
    const g = toLocalSlotGrid([day("2026-12-01", { "12:30": 30, "13:00": 30 })], "Asia/Kolkata"); // 18:00–19:00 IST
    expect(windowSplit(g.grid).outsideMs).toBe(0);
  });

  it("an empty grid has nothing outside", () => {
    expect(windowSplit(toLocalSlotGrid([], "UTC").grid)).toEqual({ totalMs: 0, insideMs: 0, outsideMs: 0 });
  });
});

describe("regression: the affected member's week (sanitised fixture)", () => {
  const days = fixture.dailySlots as ActivityDaySlots[];
  const totalMs = days.reduce((n, d) => n + d.activeSlots!.reduce((a, b) => a + b, 0), 0);

  it("reconciles with the raw total (≈34.06 h) in every zone", () => {
    for (const tz of ["Asia/Kolkata", "UTC", "America/Los_Angeles"]) {
      expect(toLocalSlotGrid(days, tz).measuredMs).toBe(totalMs);
    }
    expect(totalMs / HOUR).toBeCloseTo(34.06, 1);
  });

  it("Asia/Kolkata viewer: all of it is inside 09:00–19:00 and nothing is outside", () => {
    const g = toLocalSlotGrid(days, "Asia/Kolkata");
    const split = windowSplit(g.grid);
    expect(split.outsideMs).toBe(0);
    expect(split.insideMs).toBe(totalMs);
  });

  it("Asia/Kolkata viewer: the afternoon is where it belongs (≈16.3 h from 14:00 on)", () => {
    const g = toLocalSlotGrid(days, "Asia/Kolkata");
    const afterTwo = g.grid.reduce((n, row) => n + row.slice(28).reduce((a, b) => a + b, 0), 0);
    expect(afterTwo / HOUR).toBeGreaterThan(16);
    expect(afterTwo / HOUR).toBeLessThan(16.6);
    // and nothing after 19:00 or before 09:00
    const early = g.grid.reduce((n, row) => n + row.slice(0, 18).reduce((a, b) => a + b, 0), 0);
    expect(early).toBe(0);
  });

  it("the old 19 h figure is what a UTC reading of the same data gives — and only for a UTC viewer", () => {
    const utc = windowSplit(toLocalSlotGrid(days, "UTC").grid);
    expect(utc.outsideMs / HOUR).toBeGreaterThan(18.5);
    expect(utc.outsideMs / HOUR).toBeLessThan(19.5);
    expect(utc.insideMs + utc.outsideMs).toBe(totalMs);
  });

  it("the peak hours are read in the viewer's clock, so they fall inside the working day", () => {
    const ist = peakLocalHours(toLocalSlotGrid(days, "Asia/Kolkata").grid)!;
    expect(ist.start).toBeGreaterThanOrEqual(9);
    expect(ist.end).toBeLessThanOrEqual(19);
  });
});

describe("misc helpers", () => {
  it("slotLabel formats a local slot start", () => {
    expect(slotLabel(19, "en")).toMatch(/9:30\s?AM/);
    expect(slotLabel(36, "en")).toMatch(/6:00\s?PM/);
  });
  it("viewerTimeZone returns a usable IANA id", () => {
    expect(isValidTimeZone(viewerTimeZone())).toBe(true);
  });
});
