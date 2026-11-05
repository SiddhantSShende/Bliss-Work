import { createRequire } from "node:module";
import { describe, expect, it } from "vitest";

const require_ = createRequire(__filename);
const pkg = require_("../../package.json") as { build: Record<string, any> };
const macArm64 = require_("../../electron-builder.mac-arm64.cjs") as Record<string, any>;

// The arm64 release config is the shared `build` block plus two mac-only
// overrides. These tests are the proof that it cannot change what Windows and
// Linux package: nothing but `mac` may differ.
describe("electron-builder.mac-arm64.cjs", () => {
  it("builds only arm64, for every mac target", () => {
    const targets = macArm64.mac.target as Array<{ target: string; arch: string[] }>;
    expect(targets.map((t) => t.target).sort()).toEqual(["dmg", "zip"]);
    for (const t of targets) expect(t.arch).toEqual(["arm64"]);
  });

  it("leaves every non-mac setting identical to package.json", () => {
    const { mac: _a, ...rest } = macArm64;
    const { mac: _b, ...baseRest } = pkg.build;
    expect(rest).toEqual(baseRest);
  });

  it("leaves win, nsis, appx and linux byte-for-byte equal", () => {
    for (const key of ["win", "nsis", "appx", "linux", "files", "publish", "afterPack", "afterSign"]) {
      expect(macArm64[key]).toEqual(pkg.build[key]);
    }
  });

  it("changes only mac.target and mac.files inside mac", () => {
    const { target: _t, files: _f, ...rest } = macArm64.mac;
    const { target: _bt, files: _bf, ...baseRest } = pkg.build.mac;
    expect(rest).toEqual(baseRest);
  });

  it("keeps signing, hardened runtime, entitlements and the notarize hook wiring", () => {
    expect(macArm64.mac.hardenedRuntime).toBe(true);
    expect(macArm64.mac.entitlements).toBe("build/entitlements.mac.plist");
    expect(macArm64.mac.entitlementsInherit).toBe("build/entitlements.mac.plist");
    expect(macArm64.afterSign).toBe("build/notarize.cjs");
    expect(macArm64.afterPack).toBe("build/fuses.cjs");
  });

  it("drops every koffi prebuild except darwin_arm64, and keeps the shared exclusions", () => {
    const files = macArm64.mac.files as string[];
    expect(files).toContain("!node_modules/koffi/build/koffi/darwin_x64/**");
    expect(files).toContain("!node_modules/koffi/build/koffi/{win32_x64,linux_x64,linux_arm64}/**");
    expect(files.join("\n")).not.toMatch(/darwin_arm64/);
    expect(macArm64.files).toEqual(pkg.build.files);
  });
});
