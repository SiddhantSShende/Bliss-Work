import type { BrowserWindow } from "electron";

/**
 * Keep the note window's native background in step with its own renderer's
 * resolved theme. Only meaningful on Linux, where the window stays opaque
 * (see ./sticky-window.ts) — on Windows/macOS the window is natively
 * transparent and the renderer never calls this. The renderer computes the
 * colour itself off the DOM (never a raw theme token trusted verbatim) and
 * reports it here; a malformed value is simply dropped rather than handed
 * to the native window.
 */
export function applyStickyBackgroundColor(win: BrowserWindow | null, color: string): void {
  if (!win || win.isDestroyed()) return;
  if (!/^#[0-9a-fA-F]{6}$/.test(color)) return;
  win.setBackgroundColor(color);
}
