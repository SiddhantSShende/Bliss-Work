import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { beginNav, endNav, queryFinished, queryStarted, setActiveModule, startTiming, summarize } from "./navPerf";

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

  it("does not attribute a query that starts long after the click to the navigation", () => {
    vi.useFakeTimers();
    try {
      setActiveModule("idle");
      beginNav("idle");
      endNav("idle");
      vi.spyOn(performance, "now").mockReturnValue(performance.now() + 469_000);
      queryStarted("q1");
      queryFinished("q1", "tasks", performance.now() - 30_000, false, 0);
      const names = summarize().map((s) => s.name);
      expect(names).not.toContain("nav:idle:firstRequest");
      expect(names).not.toContain("nav:idle:firstData");
      // The query itself is still reported, with its own duration.
      expect(summarize().find((s) => s.name === "query:idle:tasks")).toMatchObject({ count: 1, failed: 1 });
    } finally {
      vi.useRealTimers();
    }
  });

  it("still records firstRequest for a query that starts right after the click", () => {
    setActiveModule("prompt");
    beginNav("prompt");
    queryStarted("q2");
    expect(summarize().some((s) => s.name === "nav:prompt:firstRequest")).toBe(true);
  });

  it("Settings case: a page that makes no request on mount does not adopt an unrelated query 21 s later", () => {
    // Reproduces the reported "nav:settings:firstRequest slow after 21262ms /
    // firstData slow after 21360ms" (98 ms apart: a healthy query that merely
    // started late). Settings commits, asks for nothing; 21 s later something else
    // in the shell (a poll, a socket-driven refetch) starts a query.
    let t = 1_000;
    vi.spyOn(performance, "now").mockImplementation(() => t);
    setActiveModule("settings-case");
    beginNav("settings-case");
    t += 40; // chunk + mount
    endNav("settings-case");
    t += 21_222; // …nothing happens…
    queryStarted("unrelated");
    t += 98;
    queryFinished("unrelated", "directory", t - 98, true, 0);

    const names = summarize().map((s) => s.name);
    expect(names).toContain("nav:settings-case"); // the shell was visible after 40 ms
    expect(names).toContain("nav:settings-case:settled"); // and nothing was left loading
    expect(names).not.toContain("nav:settings-case:firstRequest");
    expect(names).not.toContain("nav:settings-case:firstData");
    expect(summarize().find((s) => s.name === "nav:settings-case:settled")!.max).toBeLessThan(100);
    // The query is still visible on its own, with its real 98 ms.
    expect(summarize().find((s) => s.name === "query:settings-case:directory")).toMatchObject({ count: 1, max: 98 });
  });

  it("a query started within the window of the commit still counts as the navigation's firstRequest/firstData", () => {
    let t = 5_000;
    vi.spyOn(performance, "now").mockImplementation(() => t);
    setActiveModule("within-window");
    beginNav("within-window");
    t += 50;
    endNav("within-window");
    t += 2_500; // late, but inside the 3 s attribution window (a page that had to wait for something first)
    queryStarted("q");
    t += 300;
    queryFinished("q", "projects", t - 300, true, 0);
    expect(summarize().find((s) => s.name === "nav:within-window:firstRequest")).toBeDefined();
    expect(summarize().find((s) => s.name === "nav:within-window:firstData")?.max).toBeGreaterThanOrEqual(2_800);
  });

  it("exposes the console accessor the packaged app is diagnosed with", () => {
    const api = (window as unknown as { __bwNavPerf: { summary: () => unknown[]; entries: () => unknown[] } }).__bwNavPerf;
    expect(typeof api.summary).toBe("function");
    expect(Array.isArray(api.entries())).toBe(true);
  });
});
