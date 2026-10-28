import type { BrowserWindow } from "electron";
import { getGeometry, saveGeometry } from "./sticky-state";
import { setNoteResizable, STICKY_MIN_SIZE } from "./sticky-resize";
import { CONTAINER_ID, FULL_H, FULL_W, PILL_H, PILL_W } from "./sticky-manager-constants";

/** Collapse a note to a small pill, or expand it back. The note window is
 *  resized in place — never recreated, so it keeps its owner and its place
 *  in the group.
 *  Order matters: set the matching minimum before resizing in either
 *  direction, so neither collapse nor expand gets clamped by the old size. */
export function setCollapsedSize(win: BrowserWindow | null, collapsed: boolean): void {
  const w = win;
  if (!w || w.isDestroyed()) {
    // No live window (e.g. transiently absent). Still persist the intent so
    // the flag is correct when the container re-creates, rather than
    // silently dropping the user's collapse/expand.
    const g = getGeometry(CONTAINER_ID);
    if (g) {
      saveGeometry(CONTAINER_ID, {
        x: g.x,
        y: g.y,
        width: g.width,
        height: g.height,
        minimized: g.minimized,
        collapsed,
        expandedWidth: g.expandedWidth,
        expandedHeight: g.expandedHeight,
      });
    }
    return;
  }
  const b = w.getBounds();
  if (collapsed) {
    // Save the flag + the full size to restore to BEFORE resizing, so the
    // 'resize' persist listener (which copies prev.collapsed) stays correct
    // regardless of event timing. Lower the minimum before shrinking below it.
    saveGeometry(CONTAINER_ID, {
      x: b.x,
      y: b.y,
      width: PILL_W,
      height: PILL_H,
      minimized: w.isMinimized(),
      collapsed: true,
      expandedWidth: b.width,
      expandedHeight: b.height,
    });
    w.setMinimumSize(PILL_W, PILL_H);
    setNoteResizable(w, false);
    w.setBounds({ x: b.x, y: b.y, width: PILL_W, height: PILL_H });
  } else {
    const stored = getGeometry(CONTAINER_ID);
    const fw = stored?.expandedWidth ?? FULL_W;
    const fh = Math.max(stored?.expandedHeight ?? FULL_H, STICKY_MIN_SIZE.height);
    // Save collapsed:false BEFORE setBounds so a same-tick 'resize' persist
    // can't record full bounds while the flag still reads true.
    saveGeometry(CONTAINER_ID, {
      x: b.x,
      y: b.y,
      width: fw,
      height: fh,
      minimized: w.isMinimized(),
      collapsed: false,
      expandedWidth: fw,
      expandedHeight: fh,
    });
    w.setMinimumSize(STICKY_MIN_SIZE.width, STICKY_MIN_SIZE.height);
    w.setBounds({ x: b.x, y: b.y, width: fw, height: fh });
    setNoteResizable(w, true);
  }
}
