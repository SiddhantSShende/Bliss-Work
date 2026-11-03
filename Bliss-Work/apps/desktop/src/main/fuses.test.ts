import { readFileSync } from "node:fs";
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
