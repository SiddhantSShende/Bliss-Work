import { describe, expect, it } from "vitest";
import { hasMediaSettingsPage, mediaSettingsUrl } from "./media-settings";

describe("mediaSettingsUrl", () => {
  it("returns the Windows camera-privacy deep link", () => {
    expect(mediaSettingsUrl("camera", "win32")).toBe("ms-settings:privacy-webcam");
  });

  it("returns the Windows microphone-privacy deep link", () => {
    expect(mediaSettingsUrl("microphone", "win32")).toBe("ms-settings:privacy-microphone");
  });

  it("returns the macOS camera-privacy deep link", () => {
    expect(mediaSettingsUrl("camera", "darwin")).toBe(
      "x-apple.systempreferences:com.apple.preference.security?Privacy_Camera",
    );
  });

  it("returns the macOS microphone-privacy deep link", () => {
    expect(mediaSettingsUrl("microphone", "darwin")).toBe(
      "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
    );
  });

  it("returns null on Linux for either kind", () => {
    expect(mediaSettingsUrl("camera", "linux")).toBeNull();
    expect(mediaSettingsUrl("microphone", "linux")).toBeNull();
  });
});

describe("hasMediaSettingsPage", () => {
  it("is true wherever a settings page exists", () => {
    expect(hasMediaSettingsPage("camera", "win32")).toBe(true);
    expect(hasMediaSettingsPage("microphone", "darwin")).toBe(true);
  });

  it("is false on Linux", () => {
    expect(hasMediaSettingsPage("camera", "linux")).toBe(false);
  });
});
