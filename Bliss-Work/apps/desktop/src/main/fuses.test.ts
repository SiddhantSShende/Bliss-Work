import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const source = readFileSync(join(__dirname, "../../build/fuses.cjs"), "utf8");

describe("afterPack fuse configuration", () => {
  // The renderer is loaded via loadFile(); with this fuse off the navigation
  // into app.asar fails with ERR_FILE_NOT_FOUND and the window is black (0.3.26).
  it("keeps GrantFileProtocolExtraPrivileges on while the renderer loads over file://", () => {
    expect(source).toMatch(/GrantFileProtocolExtraPrivileges\]:\s*true/);
  });

  it("still disables the Node escape hatches", () => {
    expect(source).toMatch(/RunAsNode\]:\s*false/);
    expect(source).toMatch(/EnableNodeOptionsEnvironmentVariable\]:\s*false/);
    expect(source).toMatch(/EnableNodeCliInspectArguments\]:\s*false/);
  });
});

// Apple Silicon kills a Mach-O whose page hashes no longer match its signature,
// and flipping a fuse rewrites a page of the Electron Framework. Only an arm64
// mac target needs the ad-hoc signature re-applied; nothing else may change.
describe("afterPack ad-hoc signature reset (macOS arm64)", () => {
  const { adHocResetDecision } = createRequire(__filename)("../../build/fuses.cjs") as {
    adHocResetDecision: (isDarwinArm64: boolean, hostPlatform: string) => string;
  };

  it("re-signs ad hoc for an arm64 mac target built on a Mac", () => {
    expect(adHocResetDecision(true, "darwin")).toBe("reset");
  });

  it("flags an arm64 mac target built off a Mac, where codesign does not exist", () => {
    expect(adHocResetDecision(true, "linux")).toBe("unsupported-host");
    expect(adHocResetDecision(true, "win32")).toBe("unsupported-host");
  });

  it("leaves every other target exactly as it was", () => {
    for (const host of ["darwin", "linux", "win32"]) {
      expect(adHocResetDecision(false, host)).toBe("none");
    }
  });

  it("only asks about the arch for a mac target, so win32/linux packaging never reaches it", () => {
    expect(source).toMatch(/electronPlatformName === "darwin" &&\s*context\.arch/);
  });
});
