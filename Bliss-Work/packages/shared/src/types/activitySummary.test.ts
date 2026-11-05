import { describe, expect, it } from "vitest";
import { ActivitySummaryDTO, ActivityExportRow, DayBucket } from "./domain";

const old = {
  userId: "u1", from: "2026-09-01", to: "2026-09-30",
  totalActiveMs: 100, totalIdleMs: 5, totalOnlineMs: 120, sessions: 2, events: 3,
  days: [{ day: "2026-09-01", activeMs: 100, idleMs: 5, onlineMs: 120, sessions: 2, events: 3 }],
  bySurface: [], byAction: [], topApps: [], topSites: [], hourly: [],
};

describe("activity DTOs stay backward compatible", () => {
  it("parses a summary from a server that predates cursor-primary measurement", () => {
    const parsed = ActivitySummaryDTO.parse(old);
    expect(parsed.totalActiveMs).toBe(100);
    expect(parsed.measurement).toBeUndefined();
    expect(parsed.sourceBreakdown).toBeUndefined();
  });

  it("parses the additive fields when the server sends them", () => {
    const parsed = ActivitySummaryDTO.parse({
      ...old, measurement: "reconciled", totalAwayMs: 7, totalUnknownMs: 9,
      sourceBreakdown: [{ source: "cursor_primary", activeMs: 100 }],
    });
    expect(parsed.measurement).toBe("reconciled");
    expect(parsed.sourceBreakdown![0]).toMatchObject({ source: "cursor_primary", activeMs: 100, idleMs: 0 });
  });

  it("treats an unrecognised measurement basis as legacy rather than failing the whole summary", () => {
    expect(ActivitySummaryDTO.parse({ ...old, measurement: "quantum" }).measurement).toBe("legacy");
  });

  it("keeps day buckets and export rows valid without the new fields", () => {
    expect(DayBucket.parse(old.days[0]).awayMs).toBeUndefined();
    expect(ActivityExportRow.parse({ userId: "u", day: "2026-09-01" }).measurement).toBeUndefined();
  });
});
