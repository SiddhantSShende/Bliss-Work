import { BrowserWindow, screen } from "electron";
import { clampToPrimary, getGeometry, saveGeometry } from "./sticky-state";
import { snapBackIfOffPrimary } from "./sticky-window-group";
import { setNoteResizable, STICKY_MIN_SIZE } from "./sticky-resize";
import { CONTAINER_ID, FULL_W, PILL_H, PILL_W, SCREEN_PAD } from "./sticky-manager-constants";

/** Restore the carousel container from sticky-state.json if present; otherwise
 *  place it at its default top-right position so first-run feels familiar. */
export function positionStickyWidget(w: BrowserWindow): void {
  const stored = getGeometry(CONTAINER_ID);
  if (stored) {
    const g = clampToPrimary(stored);
    if (g.collapsed) {
      // Lower the minimum first so setBounds isn't clamped back up, and force
      // the canonical pill size — never trust a possibly-full stored size on a
      // collapsed record (which would yield a non-resizable oversized pill).
      w.setMinimumSize(PILL_W, PILL_H);
      setNoteResizable(w, false);
      w.setBounds({ x: g.x, y: g.y, width: PILL_W, height: PILL_H });
    } else {
      // Keep older persisted sizes, but raise them only to the compact minimum.
      w.setBounds({
        x: g.x,
        y: g.y,
        width: Math.max(g.width, STICKY_MIN_SIZE.width),
        height: Math.max(g.height, STICKY_MIN_SIZE.height),
      });
    }
    // Deliberately NOT restoring a stored `minimized` flag. This window is
    // built minimizable:false + skipTaskbar:true, so a note that somehow got
    // minimised has no taskbar button to bring it back and nothing else
    // shows it either — it is invisible for good, across every restart,
    // with tasks still pinned. Older state files (and Linux WMs that
    // minimise regardless of the flag) can both carry one, so it is ignored
    // here and cleared on the next save.
    return;
  }
  const { workArea } = screen.getPrimaryDisplay();
  // Inset by the note's own width so the default position tucks it against
  // the right edge rather than half off-screen.
  const x = workArea.x + workArea.width - FULL_W - SCREEN_PAD;
  const y = workArea.y + 20;
  w.setPosition(Math.max(workArea.x + SCREEN_PAD, x), Math.max(workArea.y + SCREEN_PAD, y));
}

/** Wire move/resize/minimize listeners to keep sticky-state in sync. Preserves
 *  the collapsed flag + last-expanded size across plain move/resize events
 *  (which fire on programmatic collapse too). */
export function wireStickyGeometryPersistence(w: BrowserWindow): void {
  const persist = () => {
    if (w.isDestroyed()) return;
    const b = w.getBounds();
    const prev = getGeometry(CONTAINER_ID);
    saveGeometry(CONTAINER_ID, {
      x: b.x,
      y: b.y,
      width: b.width,
      height: b.height,
      minimized: w.isMinimized(),
      collapsed: prev?.collapsed,
      expandedWidth: prev?.expandedWidth,
      expandedHeight: prev?.expandedHeight,
    });
  };
  w.on("move", persist);
  w.on("resize", persist);
  w.on("minimize", persist);
  w.on("restore", persist);
  // Sticky notes belong on the main desktop screen only. If the user drags a
  // note onto a secondary monitor, snap it back onto the primary display once
  // the move finishes ('moved' fires once on Windows/macOS, so we never fight
  // an in-progress drag). persist() then records the corrected position.
  w.on("moved", () => {
    snapBackIfOffPrimary(w);
    persist();
  });
  // No user-facing close on a locked note; window teardown is driven by the
  // manager (unpin/complete via reconcile/prunePinned), which owns the
  // pinned-set + geometry cleanup.
}
