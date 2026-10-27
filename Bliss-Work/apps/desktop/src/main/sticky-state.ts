import { screen } from "electron";
import { getState, scheduleFlush } from "./sticky-state-io";
import type { StickyGeometry } from "./sticky-state-io";

export { initStickyState, getMainWindowBounds, saveMainWindowBounds, flushSync } from "./sticky-state-io";
export type { StickyGeometry, MainWindowBounds } from "./sticky-state-io";

const GC_MAX_AGE_MS = 30 * 24 * 60 * 60 * 1000;

/**
 * Pinned-set + per-widget geometry business rules, operating on the shared
 * on-disk record owned by sticky-state-io.ts.
 *
 * `pinned` is the load-bearing source of truth for the "pin a task to the
 * desktop" feature: StickyManager floats a note iff its id is in `pinned` AND
 * the task is still actionable (SENT or ACKNOWLEDGED). Persisting it is what
 * makes a note survive relaunch — an unfinished commitment comes back until it
 * is completed, ignored or unpinned.
 *
 * ── `unpinned`: only an EXPLICIT Unpin writes it ─────────────────────────────
 * Tasks auto-pin on every live server push, so removing an id from `pinned` is
 * not enough to make an Unpin stick — the next push would pin it straight back.
 * `unpinned` is the veto that stops that, and it is persisted so the choice
 * survives a relaunch too. It is written by StickyManager.unpin() (the note's
 * own Unpin button) and by nothing else.
 *
 * That narrowness matters. An earlier `dismissed` list was ALSO written whenever
 * a task was merely opened in the inbox, so reading an allocation retired its
 * note for good with the task still outstanding. An id leaves `unpinned` once
 * its task leaves the actionable set (StickyManager.prunePinned), so the list
 * stays bounded and a task that becomes actionable again pins again. An older
 * file may still carry the retired `dismissed` field; it is ignored on load and
 * dropped on the next write.
 *
 * `minimized` is persisted for the main window but ignored for NOTES on
 * restore, for a related reason — see positionWidget in ./sticky-manager.
 *
 * Why a separate file from taskboard-cache.json: cache.json is the last-known
 * SNAPSHOT; sticky-state is per-widget USER PREFERENCE. Different lifecycles —
 * the cache can be invalidated and rewritten on every server message; state
 * survives logouts and migrates with the user.
 *
 * GC: geometry entries whose lastSeenAt is older than 30 days AND aren't in the
 * current live snapshot are dropped on the next flush. Pinned ids are EXEMPT —
 * a pinned note must restore its geometry no matter how long the app was closed.
 */

// ── Pinned set ────────────────────────────────────────────────────────────────
// The desktop-local set of task ids the user has pinned. Kept here (alongside
// geometry) so it shares the same atomic, debounced, crash-safe writer.

/** Current pinned task ids (a copy — callers must not mutate the array). */
export function getPinned(): string[] {
  return [...getState().pinned];
}

export function isPinned(id: string): boolean {
  return getState().pinned.includes(id);
}

/** Pin a task id. Idempotent. Ignores non-string/empty ids so a malformed IPC
 *  payload can never poison the persisted set. */
export function addPinned(id: string): void {
  if (typeof id !== "string" || !id) return;
  const mem = getState();
  if (!mem.pinned.includes(id)) {
    mem.pinned.push(id);
    scheduleFlush();
  }
}

/** Unpin a task id (e.g. once it's completed). Idempotent. */
export function removePinned(id: string): void {
  const mem = getState();
  const i = mem.pinned.indexOf(id);
  if (i !== -1) {
    mem.pinned.splice(i, 1);
    scheduleFlush();
  }
}

// ── Explicit-unpin veto ───────────────────────────────────────────────────────

/** Whether the user explicitly unpinned this task (auto-pin must skip it). */
export function isUnpinned(id: string): boolean {
  return getState().unpinned.includes(id);
}

/** Record an explicit Unpin. Idempotent; ignores non-string/empty ids. */
export function addUnpinned(id: string): void {
  if (typeof id !== "string" || !id) return;
  const mem = getState();
  if (!mem.unpinned.includes(id)) {
    mem.unpinned.push(id);
    scheduleFlush();
  }
}

/** Forget an explicit Unpin, e.g. once its task is no longer actionable.
 *  Idempotent. */
export function removeUnpinned(id: string): void {
  const mem = getState();
  const i = mem.unpinned.indexOf(id);
  if (i !== -1) {
    mem.unpinned.splice(i, 1);
    scheduleFlush();
  }
}

/** Current explicit-unpin ids (a copy). */
export function getUnpinned(): string[] {
  return [...getState().unpinned];
}

/** Return geometry for a widget, or undefined if none stored. */
export function getGeometry(widgetId: string): StickyGeometry | undefined {
  return getState().geometry[widgetId];
}

/**
 * Clamp a stored position so the widget sits FULLY within the PRIMARY display's
 * work area. Sticky notes live only on the main desktop screen (product
 * requirement), so a geometry restored from a since-unplugged external monitor —
 * or one dragged onto a secondary display in a prior session — is pulled back
 * onto the primary display rather than left off-screen or on another monitor.
 */
export function clampToPrimary(g: StickyGeometry): StickyGeometry {
  const wa = screen.getPrimaryDisplay().workArea;
  // Fit within [wa.x, wa.x+width-w]; Math.max guards a widget wider/taller than
  // the work area (pin its top-left to the work-area origin).
  const x = Math.max(wa.x, Math.min(g.x, wa.x + wa.width - g.width));
  const y = Math.max(wa.y, Math.min(g.y, wa.y + wa.height - g.height));
  return { ...g, x, y };
}

/** True iff the widget's CENTER lies within the primary display's work area.
 *  Drives the "snap a note dragged onto a secondary monitor back to the main
 *  desktop screen" behaviour in the sticky managers. */
export function isOnPrimary(b: { x: number; y: number; width: number; height: number }): boolean {
  const wa = screen.getPrimaryDisplay().workArea;
  const cx = b.x + b.width / 2;
  const cy = b.y + b.height / 2;
  return cx >= wa.x && cx <= wa.x + wa.width && cy >= wa.y && cy <= wa.y + wa.height;
}

/** Stamp + persist (debounced) the geometry for a widget. */
export function saveGeometry(widgetId: string, g: Omit<StickyGeometry, "lastSeenAt">): void {
  getState().geometry[widgetId] = { ...g, lastSeenAt: Date.now() };
  scheduleFlush();
}

/** Mark this widget as still alive (no geometry change). Touches lastSeenAt. */
export function touch(widgetId: string): void {
  const cur = getState().geometry[widgetId];
  if (cur) {
    cur.lastSeenAt = Date.now();
    scheduleFlush();
  }
}

/** Remove a widget's saved geometry (e.g. on explicit unpin / close). */
export function forget(widgetId: string): void {
  const mem = getState();
  if (widgetId in mem.geometry) {
    delete mem.geometry[widgetId];
    scheduleFlush();
  }
}

/** Run GC: drop entries older than GC_MAX_AGE_MS AND not in the live snapshot.
 *  Pinned ids are always kept — a pinned note must restore its geometry on the
 *  next launch no matter how long the app was closed. */
export function gc(live: Iterable<string>): void {
  const mem = getState();
  const liveSet = new Set(live);
  const now = Date.now();
  let changed = false;
  for (const id of Object.keys(mem.geometry)) {
    const g = mem.geometry[id];
    if (!g) continue;
    if (!liveSet.has(id) && !mem.pinned.includes(id) && now - g.lastSeenAt > GC_MAX_AGE_MS) {
      delete mem.geometry[id];
      changed = true;
    }
  }
  if (changed) scheduleFlush();
}
