import { describe, expect, it } from "vitest";
import { hasLocationSettingsPage, locationSettingsUrl } from "./location-settings";

describe("locationSettingsUrl", () => {
  it("returns the Windows privacy-location deep link", () => {
    expect(locationSettingsUrl("win32")).toBe("ms-settings:privacy-location");
  });

  it("returns the macOS System Preferences deep link", () => {
    expect(locationSettingsUrl("darwin")).toBe(
      "x-apple.systempreferences:com.apple.preference.security?Privacy_LocationServices",
    );
  });

  it("returns null on Linux, which has no OS location provider to authorize", () => {
    expect(locationSettingsUrl("linux")).toBeNull();
  });
});

describe("hasLocationSettingsPage", () => {
  it("is true wherever a settings page exists", () => {
    expect(hasLocationSettingsPage("win32")).toBe(true);
    expect(hasLocationSettingsPage("darwin")).toBe(true);
  });

  it("is false on Linux", () => {
    expect(hasLocationSettingsPage("linux")).toBe(false);
  });
});
