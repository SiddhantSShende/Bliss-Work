import { BrowserWindow } from "electron";
import { trustedOn } from "./ipc-sender";
import { syncMainTitleBarZoom } from "./windows";
import { getMainWindow } from "./main-window-lifecycle";

/** The main window's top bar reporting its resolved theme colours / page zoom,
 *  so the native min/max/close overlay drawn over its right edge follows. */
export function registerWindowThemeIpc(): void {
  // Only the main window has an overlay — the meeting window shares the
  // preload but keeps its OS frame — and macOS has none either (its traffic
  // lights are not recolourable this way).
  trustedOn("window:title-bar-theme", (e, p: unknown) => {
    if (process.platform === "darwin" || !p || typeof p !== "object") return;
    const { color, symbolColor } = p as { color?: unknown; symbolColor?: unknown };
    if (typeof color !== "string" || typeof symbolColor !== "string") return;
    if (!color || !symbolColor || color.length > 64 || symbolColor.length > 64) return;
    const win = BrowserWindow.fromWebContents(e.sender);
    if (!win || win !== getMainWindow() || win.isDestroyed()) return;
    try {
      // Colours only: the height follows page zoom (window:title-bar-zoom) and a
      // full update here would snap it back to the 100% value.
      win.setTitleBarOverlay({ color, symbolColor });
    } catch (err) {
      console.error("[window] window:title-bar-theme failed", err);
    }
  });
  // The renderer reporting that its page zoom changed (View > Zoom, or restored
  // from the last session): the native controls are sized in window pixels, so
  // they have to be re-fitted to the zoomed bar. The factor is read here from the
  // sender, not taken from the renderer.
  trustedOn("window:title-bar-zoom", (e) => {
    const win = BrowserWindow.fromWebContents(e.sender);
    if (!win || win !== getMainWindow() || win.isDestroyed()) return;
    try {
      syncMainTitleBarZoom(win);
    } catch (err) {
      console.error("[window] window:title-bar-zoom failed", err);
    }
  });
}
