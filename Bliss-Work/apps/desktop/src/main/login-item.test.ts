import { describe, expect, it, vi } from "vitest";

vi.mock("electron", () => ({ app: { getPath: () => "/nonexistent" } }));

import { shouldRegisterLoginItem, wasStartedAtLogin } from "./login-item";

describe("shouldRegisterLoginItem", () => {
  it("Windows and Linux register on every launch, exactly as before", () => {
    for (const platform of ["win32", "linux"] as const) {
      expect(shouldRegisterLoginItem(platform, false)).toBe(true);
      expect(shouldRegisterLoginItem(platform, true)).toBe(true);
    }
  });

  it("macOS registers on first launch", () => {
    expect(shouldRegisterLoginItem("darwin", false)).toBe(true);
  });

  it("macOS does not re-add an item the user may have removed in System Settings", () => {
    expect(shouldRegisterLoginItem("darwin", true)).toBe(false);
  });
});

describe("wasStartedAtLogin", () => {
  it("honours --auto-start everywhere", () => {
    for (const platform of ["win32", "linux", "darwin"] as const) {
      expect(wasStartedAtLogin(["BlissWork", "--auto-start"], platform, false)).toBe(true);
    }
  });

  it("macOS 13+ login launch carries no argument, so wasOpenedAtLogin decides", () => {
    expect(wasStartedAtLogin(["BlissWork"], "darwin", true)).toBe(true);
  });

  it("an ordinary Mac launch shows the window", () => {
    expect(wasStartedAtLogin(["BlissWork"], "darwin", false)).toBe(false);
  });

  it("wasOpenedAtLogin is ignored off macOS", () => {
    expect(wasStartedAtLogin(["BlissWork"], "win32", true)).toBe(false);
    expect(wasStartedAtLogin(["BlissWork"], "linux", true)).toBe(false);
  });
});
