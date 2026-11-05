import { describe, expect, it, vi } from "vitest";
import type { BrowserWindow } from "electron";
import {
  applyMacDesktopLevel,
  attachToMacDesktopLevel,
  CG_DESKTOP_ICON_WINDOW_LEVEL,
  MAC_NOTE_WINDOW_LEVEL,
} from "./desktop-level-mac";

function fakeWindow() {
  const handlers = new Map<string, () => void>();
  const win = {
    destroyed: false,
    isDestroyed() {
      return this.destroyed;
    },
    setAlwaysOnTop: vi.fn(),
    setVisibleOnAllWorkspaces: vi.fn(),
    on: (event: string, cb: () => void) => void handlers.set(event, cb),
  };
  return { win, handlers, asWindow: win as unknown as BrowserWindow };
}

describe("macOS desktop window level", () => {
  it("matches CoreGraphics' kCGDesktopIconWindowLevel (+1)", () => {
    // INT32_MIN + 5 (reserved base levels) + 20 (desktop) + 20 (desktop icons).
    expect(CG_DESKTOP_ICON_WINDOW_LEVEL).toBe(-2_147_483_603);
    expect(MAC_NOTE_WINDOW_LEVEL).toBe(-2_147_483_602);
  });

  it("is strictly between the desktop icons and every ordinary window", () => {
    expect(MAC_NOTE_WINDOW_LEVEL).toBeGreaterThan(CG_DESKTOP_ICON_WINDOW_LEVEL);
    expect(MAC_NOTE_WINDOW_LEVEL).toBeLessThan(0); // NSNormalWindowLevel
    expect(MAC_NOTE_WINDOW_LEVEL).toBeGreaterThanOrEqual(-(2 ** 31)); // fits the int32 Electron parses
  });

  it("applies the level relative to the 'normal' level, so the offset is absolute", () => {
    const { win, asWindow } = fakeWindow();

    applyMacDesktopLevel(asWindow);

    expect(win.setAlwaysOnTop).toHaveBeenCalledExactlyOnceWith(true, "normal", MAC_NOTE_WINDOW_LEVEL);
  });

  it("does nothing to a destroyed window", () => {
    const { win, asWindow } = fakeWindow();
    win.destroyed = true;

    applyMacDesktopLevel(asWindow);

    expect(win.setAlwaysOnTop).not.toHaveBeenCalled();
  });

  it("attaches: sets the level and the all-workspaces policy up front", () => {
    const { win, asWindow } = fakeWindow();

    attachToMacDesktopLevel(asWindow);

    expect(win.setAlwaysOnTop).toHaveBeenCalledWith(true, "normal", MAC_NOTE_WINDOW_LEVEL);
    expect(win.setVisibleOnAllWorkspaces).toHaveBeenCalledWith(true, {
      visibleOnFullScreen: true,
      skipTransformProcessType: true,
    });
  });

  it("re-asserts the level on show, and reacts to no focus or activation event", () => {
    const { win, asWindow, handlers } = fakeWindow();
    attachToMacDesktopLevel(asWindow);
    win.setAlwaysOnTop.mockClear();

    handlers.get("show")?.();

    expect(win.setAlwaysOnTop).toHaveBeenCalledExactlyOnceWith(true, "normal", MAC_NOTE_WINDOW_LEVEL);
    expect([...handlers.keys()]).toEqual(["show"]);
  });
});
