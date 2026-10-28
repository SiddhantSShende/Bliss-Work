import { app } from "electron";
import { readFileSync, renameSync, writeFileSync, existsSync, mkdirSync, unlinkSync } from "node:fs";
import { dirname, join } from "node:path";

/**
 * Persistence mechanics for sticky-state.ts's on-disk record:
 *   userData/sticky-state.json:
 *     {
 *       version: 1,
 *       geometry: { [taskId|threadId]: StickyGeometry },
 *       pinned: string[],
 *       unpinned: string[],
 *       main?: MainWindowBounds
 *     }
 *
 * Writes are 200ms-debounced. Atomic-rename (temp→final) so a SIGKILL during
 * write can't leave a half-written JSON the next launch trips over. On parse
 * failure we MERGE defaults instead of nuking the file outright.
 *
 * This module owns the shared in-memory record (`mem`) and its load/save
 * lifecycle; sticky-state.ts owns the pinned/unpinned/geometry business rules
 * that read and mutate it via `getState()`/`scheduleFlush()`.
 */

const SCHEMA_VERSION = 1;
const DEBOUNCE_MS = 200;

export interface StickyGeometry {
  x: number;
  y: number;
  width: number;
  height: number;
  minimized: boolean;
  lastSeenAt: number; // ms since epoch — drives the 30-day GC.
  /** Collapsed-to-pill state (task widgets only). Survives relaunch so a
   *  pinned note that the user shrank comes back as a pill, not full size. */
  collapsed?: boolean;
  /** Last full (expanded) size, captured on collapse so expand can restore it
   *  instead of snapping to the default 320×200. */
  expandedWidth?: number;
  expandedHeight?: number;
}

/**
 * The MAIN window's last geometry. Deliberately not stored as a `geometry`
 * entry: that map is GC'd on age and clamped to the primary display, both of
 * which are right for a desktop note and wrong for the app window, which may
 * legitimately live on a second monitor and must survive a month of not being
 * opened.
 */
export interface MainWindowBounds {
  x: number;
  y: number;
  width: number;
  height: number;
  /** Restored maximized rather than at the stored rectangle. */
  maximized: boolean;
}

export interface OnDisk {
  version: number;
  geometry: Record<string, StickyGeometry>;
  /** Absent until the window has been moved or resized at least once. */
  main?: MainWindowBounds;
  /** Task ids the user has explicitly pinned to the desktop. The single source
   *  of truth for which acknowledged tasks float (StickyManager gates on this ∩
   *  ACKNOWLEDGED). Persisted so a pinned note re-floats after relaunch — the
   *  "only Complete removes it" promise must survive a restart. */
  pinned: string[];
  /** Task ids the user explicitly unpinned. Auto-pin skips these so an Unpin is
   *  not undone by the next server push — see sticky-state.ts. */
  unpinned: string[];
}

let filePath = "";
let mem: OnDisk = { version: SCHEMA_VERSION, geometry: {}, pinned: [], unpinned: [] };
let dirty = false;
let flushTimer: NodeJS.Timeout | null = null;

export function initStickyState(): void {
  filePath = join(app.getPath("userData"), "sticky-state.json");
  if (!existsSync(filePath)) {
    try {
      mkdirSync(dirname(filePath), { recursive: true });
    } catch {
      /* userData always exists in practice */
    }
    return;
  }
  try {
    const raw = readFileSync(filePath, "utf8");
    const parsed = JSON.parse(raw) as Partial<OnDisk>;
    mem = {
      version: SCHEMA_VERSION,
      geometry:
        parsed.geometry && typeof parsed.geometry === "object"
          ? parsed.geometry
          : {},
      pinned: stringList(parsed.pinned),
      unpinned: stringList(parsed.unpinned),
      main: isMainBounds(parsed.main) ? parsed.main : undefined,
    };
    // A note recorded as minimized cannot be brought back: the window is built
    // minimizable:false + skipTaskbar:true, so there is no taskbar button and
    // no show path. Clearing it on load is what rescues an install that already
    // has one — otherwise that task's note is invisible for good.
    for (const g of Object.values(mem.geometry)) {
      if (g && g.minimized) g.minimized = false;
    }
  } catch {
    // Don't crash on a corrupted file; merge defaults instead.
    mem = { version: SCHEMA_VERSION, geometry: {}, pinned: [], unpinned: [] };
  }
}

function stringList(v: unknown): string[] {
  return Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : [];
}

function isMainBounds(v: unknown): v is MainWindowBounds {
  if (!v || typeof v !== "object") return false;
  const b = v as Record<string, unknown>;
  return (
    Number.isFinite(b.x) &&
    Number.isFinite(b.y) &&
    // A zero or negative size would open an invisible window that the user then
    // has no way to grab — reject the whole record rather than half-apply it.
    typeof b.width === "number" && b.width > 0 &&
    typeof b.height === "number" && b.height > 0 &&
    typeof b.maximized === "boolean"
  );
}

/** The shared live record. Callers mutate it directly, then call `scheduleFlush`. */
export function getState(): OnDisk {
  return mem;
}

/** Last known main-window geometry, or undefined for a first run. */
export function getMainWindowBounds(): MainWindowBounds | undefined {
  return mem.main ? { ...mem.main } : undefined;
}

/** Record the main window's geometry (debounced, atomic — same writer as the
 *  sticky geometry). */
export function saveMainWindowBounds(b: MainWindowBounds): void {
  mem.main = { ...b };
  scheduleFlush();
}

/** Force-flush any pending write — call on `before-quit`. */
export function flushSync(): void {
  if (flushTimer) {
    clearTimeout(flushTimer);
    flushTimer = null;
  }
  if (!dirty) return;
  writeAtomic();
}

/** Mark the record dirty and (re)arm the debounced write. */
export function scheduleFlush(): void {
  dirty = true;
  if (flushTimer) return;
  flushTimer = setTimeout(() => {
    flushTimer = null;
    writeAtomic();
  }, DEBOUNCE_MS);
}

function writeAtomic(): void {
  if (!filePath) return;
  const tmp = filePath + ".tmp";
  try {
    writeFileSync(tmp, JSON.stringify(mem), "utf8");
    renameSync(tmp, filePath);
    dirty = false;
  } catch {
    // Best-effort. A future write will retry.
    try {
      unlinkSync(tmp);
    } catch {
      /* ignore */
    }
  }
}
