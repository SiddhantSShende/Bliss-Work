import type { BrowserWindow } from "electron";

/**
 * macOS only: keep the pinned task note on the DESKTOP layer — above the
 * wallpaper and the Finder's icons, below every ordinary application window.
 * The macOS counterpart of ./desktop-layer.ts (Windows).
 *
 * macOS orders windows strictly by NSWindow level, whatever the application's
 * activation state, so the note needs a level between the desktop icons and
 * `NSNormalWindowLevel` (0). Electron has no named level for that, but
 * `setAlwaysOnTop(true, "normal", n)` sets the level to exactly `0 + n` (clamped
 * to the valid range; verified against native_window_mac.mm,
 * NativeWindowMac::SetAlwaysOnTop/SetWindowLevel), so a plain BrowserWindow call
 * reaches it — no native module, and the note stays an ordinary focusable window
 * (dragging, resizing, the Comments composer).
 *
 * Why not the alternatives:
 *   • `setAlwaysOnTop(true, "screen-saver")` — what macOS used to get — floats
 *     the note over every application and fullscreen app.
 *   • `type: "desktop"` — Electron puts that at kCGDesktopWindowLevel - 1, i.e.
 *     behind the wallpaper, and disables key/main status, so the note could
 *     neither be seen reliably nor take keyboard input.
 *   • `alwaysOnTop: false` — the ordinary level; the next click elsewhere
 *     buries the note and it never comes back until the user clicks it.
 */

// CoreGraphics' CGWindowLevel.h, which Electron does not export:
//   kCGMinimumWindowLevel     = INT32_MIN + 5   (kCGNumReservedBaseWindowLevels)
//   kCGDesktopWindowLevel     = kCGMinimumWindowLevel + 20   (wallpaper)
//   kCGDesktopIconWindowLevel = kCGDesktopWindowLevel + 20   (Finder icons)
const CG_MINIMUM_WINDOW_LEVEL = -2_147_483_648 + 5;
const CG_DESKTOP_WINDOW_LEVEL = CG_MINIMUM_WINDOW_LEVEL + 20;
export const CG_DESKTOP_ICON_WINDOW_LEVEL = CG_DESKTOP_WINDOW_LEVEL + 20;

/** One above the icons so the note is never under (or click-blocked by) them. */
export const MAC_NOTE_WINDOW_LEVEL = CG_DESKTOP_ICON_WINDOW_LEVEL + 1;

/** Put the note on the desktop layer. Idempotent. */
export function applyMacDesktopLevel(win: BrowserWindow): void {
  if (win.isDestroyed()) return;
  // The level is relative to "normal" (0), so the offset is the absolute level.
  win.setAlwaysOnTop(true, "normal", MAC_NOTE_WINDOW_LEVEL);
}

/**
 * Attach the note to the desktop layer for as long as the window lives.
 *
 * Also re-applied on every `show`, as the Windows module does: Electron mirrors
 * the level into Chromium's widget (see SetWindowLevel's own comment), so a
 * hide/show cycle cannot leave the note at a stale level. Deliberately NOT tied
 * to focus/blur — nothing about the note may react to which app is in front.
 */
export function attachToMacDesktopLevel(win: BrowserWindow): void {
  applyMacDesktopLevel(win);
  // Stays on every Space, like a desktop object. visibleOnFullScreen and
  // skipTransformProcessType are the note's existing workspace settings —
  // skipTransformProcessType keeps macOS from flickering the Dock icon away.
  win.setVisibleOnAllWorkspaces(true, {
    visibleOnFullScreen: true,
    skipTransformProcessType: true,
  });
  win.on("show", () => applyMacDesktopLevel(win));
}
