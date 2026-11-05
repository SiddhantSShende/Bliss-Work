import { describe, expect, it } from "vitest";
import { activityPlatformOf, hasOsActivityTracking, hasOsInputCounter } from "./os-activity";

describe("hasOsActivityTracking", () => {
  it("is true only where the main-process tracker runs (Windows)", () => {
    expect(hasOsActivityTracking("win32")).toBe(true);
    expect(hasOsActivityTracking("darwin")).toBe(false);
    expect(hasOsActivityTracking("linux")).toBe(false);
  });
});

describe("hasOsInputCounter / activityPlatformOf", () => {
  it("trusts the OS idle counter on Windows and macOS only — never on Linux", () => {
    expect(hasOsInputCounter("win32")).toBe(true);
    expect(hasOsInputCounter("darwin")).toBe(true);
    // Under Wayland the counter is absent or stuck at 0, which would read as "always active".
    expect(hasOsInputCounter("linux")).toBe(false);
  });

  it("labels intervals with the OS the client actually runs on", () => {
    expect(activityPlatformOf("win32")).toBe("windows");
    expect(activityPlatformOf("darwin")).toBe("macos");
    expect(activityPlatformOf("linux")).toBe("linux");
  });
});
