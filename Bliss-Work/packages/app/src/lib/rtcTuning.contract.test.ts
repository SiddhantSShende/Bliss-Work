/**
 * The client's half of the media_quality telemetry contract.
 *
 * The cases live in services/messaging-svc/testdata/media_quality_contract.json
 * and are ALSO run by the Go messaging-svc (internal/api/calls_media_quality_test.go)
 * and the Rust one (calls_api.rs / metrics.rs tests). The server decides what is
 * accepted; what the client must guarantee is that it never produces a body the
 * server would reject, never sends fields the contract says are ignored
 * (timestamps, identity), and sends the contract's units (ms / percent).
 */
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { QUALITY_LIMITS, sanitizeSample, type QualitySample } from "./rtcTuning";

interface Case {
  name: string;
  valid: boolean;
  body?: Record<string, unknown>;
  raw?: string;
}
const contract = JSON.parse(
  // vitest runs with packages/app as the working directory (import.meta.url is not a file: URL under jsdom).
  readFileSync(resolve(process.cwd(), "../../services/messaging-svc/testdata/media_quality_contract.json"), "utf8"),
) as { limits: Record<string, number>; cases: Case[] };

const KNOWN = ["avSyncMs", "audioJitterBufferMs", "videoJitterBufferMs", "rttMs", "audioLossPct", "videoLossPct"] as const;

/** The sample fields of a case body, if it is the shape a client could produce at all
 *  (known keys, finite numbers). Cases about wrong types or alien keys are the server's. */
function clientShaped(c: Case): QualitySample | null {
  if (!c.body) return null;
  const sample: Record<string, number> = {};
  for (const [k, v] of Object.entries(c.body)) {
    if (k === "event") continue;
    if (!(KNOWN as readonly string[]).includes(k)) return null;
    if (typeof v !== "number") return null;
    sample[k] = v;
  }
  return sample as QualitySample;
}

const inBounds = (k: (typeof KNOWN)[number], v: number) => {
  switch (k) {
    case "avSyncMs":
      return Math.abs(v) <= contract.limits.avSyncAbsMs!;
    case "audioJitterBufferMs":
    case "videoJitterBufferMs":
      return v >= 0 && v <= contract.limits.jitterBufferMs!;
    case "rttMs":
      return v >= 0 && v <= contract.limits.rttMs!;
    default:
      return v >= 0 && v <= contract.limits.lossPct!;
  }
};

describe("media_quality contract — client side", () => {
  it("uses the same bounds as the server", () => {
    expect(QUALITY_LIMITS.avSyncAbsMs).toBe(contract.limits.avSyncAbsMs);
    expect(QUALITY_LIMITS.jitterBufferMs).toBe(contract.limits.jitterBufferMs);
    expect(QUALITY_LIMITS.rttMs).toBe(contract.limits.rttMs);
    expect(QUALITY_LIMITS.lossPct).toBe(contract.limits.lossPct);
  });

  it("passes every sample the contract accepts through unchanged (nothing it would be right to send is dropped)", () => {
    const accepted = contract.cases.filter((c) => c.valid).map((c) => [c, clientShaped(c)] as const).filter(([, s]) => s);
    expect(accepted.length).toBeGreaterThan(5);
    for (const [c, sample] of accepted) {
      expect(sanitizeSample(sample!), c.name).toEqual(sample);
    }
  });

  it("never emits a field the contract says would be rejected — an out-of-range field is dropped, not clamped", () => {
    const rejected = contract.cases.filter((c) => !c.valid).map((c) => [c, clientShaped(c)] as const).filter(([, s]) => s);
    expect(rejected.length).toBeGreaterThan(5);
    for (const [c, sample] of rejected) {
      const out = sanitizeSample(sample!);
      for (const [k, v] of Object.entries(out ?? {})) {
        expect(inBounds(k as (typeof KNOWN)[number], v as number), `${c.name}: ${k}=${v}`).toBe(true);
      }
      // And the surviving value is the ORIGINAL one — dropped fields never come back altered.
      for (const [k, v] of Object.entries(out ?? {})) expect((sample as Record<string, number>)[k], c.name).toBe(v);
    }
  });

  it("only ever emits the six measurement fields — no timestamp, no identity", () => {
    const out = sanitizeSample({
      avSyncMs: 1,
      rttMs: 2,
      // @ts-expect-error a caller cannot add these through the type; prove the runtime drops them too
      timestamp: 5,
      orgId: "x",
    });
    expect(Object.keys(out ?? {}).every((k) => (KNOWN as readonly string[]).includes(k))).toBe(true);
  });

  it("a sample whose every field is invalid is not sent at all", () => {
    expect(sanitizeSample({ avSyncMs: 99_999, audioLossPct: -3, rttMs: Number.NaN })).toBeNull();
  });
});
