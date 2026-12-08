import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { describe, expect, it } from "vitest";

/**
 * livekit-client is ~600 kB of minified JS. It belongs in the lazily loaded call-room chunk and must
 * not be pulled into the signed-in shell, where every user would download it without ever joining a
 * meeting. (Measured 2026-12-07: before the split, the shell's static closure carried a 578 kB chunk,
 * 152 kB gzipped, with livekit in it; after, the shell is 574 kB / 150 kB gz lighter.)
 *
 * This is a SOURCE-level tripwire, cheap enough for every test run: it only stops a new VALUE import
 * of the library from appearing in an unexpected module. It cannot see who imports the allowed modules
 * — the bundle's static-closure walk (docs/performance-remediation/BLISSWORK_BEFORE_AFTER_BENCHMARK.md)
 * is the authoritative check. `import type` is erased at build time and is always fine.
 */
const SRC = join(__dirname, "..");
const ALLOWED_VALUE_IMPORTERS = new Set([
  "lib/useCallRoom.ts", // the call-room hook (CallRoom chunk)
  "lib/rtcTuningLivekit.ts", // SDK-preset-derived publish defaults (CallRoom chunk)
  "lib/rtcQuality.ts", // call-quality telemetry (CallRoom chunk)
  "lib/micDiagnostics.ts", // mic diagnostics (CallRoom chunk)
]);

function sourceFiles(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) return name === "node_modules" ? [] : sourceFiles(p);
    return /\.(ts|tsx)$/.test(name) && !/\.test\.(ts|tsx)$/.test(name) ? [p] : [];
  });
}

describe("livekit-client stays out of the shell", () => {
  it("is only value-imported by the call-room modules", () => {
    const valueImport = /^import\s+(?!type\b)[^;]*?from\s+["']livekit-client["']|\bimport\(\s*["']livekit-client["']\s*\)/ms;
    const offenders = sourceFiles(SRC)
      .filter((f) => valueImport.test(readFileSync(f, "utf8")))
      .map((f) => relative(SRC, f))
      .filter((f) => !ALLOWED_VALUE_IMPORTERS.has(f));
    expect(offenders).toEqual([]);
  });

  it("rtcTuning.ts (imported by shell-reachable code) does not import the library at all", () => {
    const src = readFileSync(join(SRC, "lib/rtcTuning.ts"), "utf8");
    expect(src).not.toMatch(/from\s+["']livekit-client["']/);
  });
});
