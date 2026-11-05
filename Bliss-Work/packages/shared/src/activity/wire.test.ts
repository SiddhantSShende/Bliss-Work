import { describe, expect, it } from "vitest";
import { resolveActivityConfig, DEFAULT_ACTIVITY_CONFIG } from "./config";
import { IntervalBatchSchema, parseWireInterval, toWireInterval } from "./wire";
import type { ActivityInterval } from "./types";

const iv: ActivityInterval = {
  id: "7b0f6a52-7c1a-4a65-9f1a-3d6f2d6b1111",
  state: "ACTIVE",
  source: "cursor_primary",
  startedAt: 1_700_000_000_000,
  endedAt: 1_700_000_060_000,
  confidence: 94.6,
  evidence: ["key", "pointer"],
};

describe("wire", () => {
  it("round-trips an interval", () => {
    const wire = toWireInterval(iv);
    expect(wire.confidence).toBe(95);
    expect(parseWireInterval(wire)).toEqual(wire);
  });

  it("rejects zero-length, reversed, and legacy-source intervals", () => {
    const wire = toWireInterval(iv);
    expect(parseWireInterval({ ...wire, endedAt: wire.startedAt })).toBeNull();
    expect(parseWireInterval({ ...wire, endedAt: "2000-01-01T00:00:00Z" })).toBeNull();
    // A client may not claim to be a legacy or server source.
    expect(parseWireInterval({ ...wire, source: "legacy_os" })).toBeNull();
    expect(parseWireInterval({ ...wire, state: "UNKNOWN" })).toBeNull();
  });

  it("carries nothing beyond the contract: no coordinates, titles, urls", () => {
    const keys = Object.keys(toWireInterval({ ...iv, taskId: "7b0f6a52-7c1a-4a65-9f1a-3d6f2d6b2222" }));
    expect(keys.sort()).toEqual(
      ["confidence", "endedAt", "evidence", "id", "source", "startedAt", "state", "taskId"].sort(),
    );
  });

  it("caps a batch", () => {
    const base = {
      deviceId: "7b0f6a52-7c1a-4a65-9f1a-3d6f2d6b3333",
      batchId: "7b0f6a52-7c1a-4a65-9f1a-3d6f2d6b4444",
      clientNow: new Date().toISOString(),
      platform: "web" as const,
    };
    expect(IntervalBatchSchema.safeParse({ ...base, intervals: [] }).success).toBe(false);
    expect(
      IntervalBatchSchema.safeParse({ ...base, intervals: Array(201).fill(toWireInterval(iv)) }).success,
    ).toBe(false);
    expect(IntervalBatchSchema.safeParse({ ...base, intervals: [toWireInterval(iv)] }).success).toBe(true);
  });
});

describe("resolveActivityConfig", () => {
  it("clamps the idle threshold into the org-settable range", () => {
    expect(resolveActivityConfig({ idleThresholdMs: 1 }).idleThresholdMs).toBe(60_000);
    expect(resolveActivityConfig({ idleThresholdMs: 10 ** 9 }).idleThresholdMs).toBe(3_600_000);
    expect(resolveActivityConfig({ idleThresholdMs: NaN }).idleThresholdMs).toBe(
      DEFAULT_ACTIVITY_CONFIG.idleThresholdMs,
    );
  });
});
