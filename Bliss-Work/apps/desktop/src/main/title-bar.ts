import type { BrowserWindow } from "electron";

/**
 * The OS title bar is hidden and the app's own top bar (TopNavbar) takes its
 * place, so there is ONE header instead of two. The native min/max/close
 * buttons are kept — Electron draws them over the right edge of that bar
 * (`titleBarOverlay`), so they stay the real OS controls, snap layouts and all.
 * This height must equal TopNavbar's own height (h-12 = 48px) or the controls
 * and the bar disagree. macOS has no right-hand overlay: its traffic lights stay
 * at the left, inside the bar, and TopNavbar leaves room for them.
 */
export const MAIN_TITLE_BAR_HEIGHT = 48;

/**
 * The bar's height in WINDOW pixels at a given page zoom. TopNavbar's `h-12` is
 * CSS pixels, so View > Zoom scales it, while the overlay height is in window
 * pixels and would stay 48 — controls shorter/taller than the bar they sit in.
 * (The OS draws each button at a fixed width regardless; only height can follow.)
 */
export function mainTitleBarHeight(zoomFactor: number): number {
  const z = Number.isFinite(zoomFactor) && zoomFactor > 0 ? zoomFactor : 1;
  return Math.round(MAIN_TITLE_BAR_HEIGHT * z);
}

/** Re-fit the native window controls to the bar at the window's current zoom. */
export function syncMainTitleBarZoom(win: BrowserWindow): void {
  const height = mainTitleBarHeight(win.webContents.getZoomFactor());
  if (process.platform === "darwin") {
    // Traffic lights have a fixed size; just keep them centred in the bar.
    win.setWindowButtonPosition({ x: 16, y: Math.round((height - 14) / 2) });
  } else {
    // Partial update: Electron keeps the colours the theme sync last set.
    win.setTitleBarOverlay({ height });
  }
}

/** Narrowest main window the top bar can lay out in (see minWidth below). */
export const MAIN_MIN_WIDTH = 520;

/** Colours the overlay is drawn in until the renderer reports the active
 *  theme's (main/index.ts "window:title-bar-theme") — matches backgroundColor. */
export const INITIAL_OVERLAY = { color: "#16181f", symbolColor: "#e5e7eb" };
