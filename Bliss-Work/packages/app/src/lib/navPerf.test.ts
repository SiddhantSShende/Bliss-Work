import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { beginNav, endNav, startTiming, summarize } from "./navPerf";

describe("navPerf", () => {
  beforeEach(() => {
    vi.spyOn(console, "warn").mockImplementation(() => {});
  });
  afterEach(() => vi.restoreAllMocks());

  it("pairs a rail click with the commit of the same section", () => {
    const before = summarize().find((s) => s.name === "nav:pairs")?.count ?? 0;
    beginNav("pairs");
    endNav("pairs");
    expect(summarize().find((s) => s.name === "nav:pairs")?.count).toBe(before + 1);
  });

  it("ignores a commit nobody clicked for (deep link, back button)", () => {
    endNav("never-clicked");
    expect(summarize().some((s) => s.name === "nav:never-clicked")).toBe(false);
  });

  it("records a failed chunk as failed, and reports percentiles per name", () => {
    for (const ok of [true, true, true, false]) startTiming("chunk:Percentiles")(ok);
    const row = summarize().find((s) => s.name === "chunk:Percentiles")!;
    expect(row).toMatchObject({ count: 4, failed: 1 });
    expect(row.p50).toBeLessThanOrEqual(row.p95);
    expect(row.p95).toBeLessThanOrEqual(row.p99);
  });

  it("forgets a click that never committed instead of pairing it with a later commit", () => {
    vi.useFakeTimers();
    try {
      beginNav("stale");
      vi.setSystemTime(Date.now() + 61_000);
      vi.spyOn(performance, "now").mockReturnValue(performance.now() + 61_000);
      endNav("stale");
      expect(summarize().some((s) => s.name === "nav:stale")).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  it("exposes the console accessor the packaged app is diagnosed with", () => {
    const api = (window as unknown as { __bwNavPerf: { summary: () => unknown[]; entries: () => unknown[] } }).__bwNavPerf;
    expect(typeof api.summary).toBe("function");
    expect(Array.isArray(api.entries())).toBe(true);
  });
});
