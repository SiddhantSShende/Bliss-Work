import { BrowserWindow } from "electron";
import { selectFloatingTasks, type PinResult, type StickyTaskDTO } from "@taskboard/shared";
import { createStickyWindow } from "./windows";
import { gc, getGeometry, getPinned } from "./sticky-state";
import { reclampGroupToPrimary, snapBackIfOffPrimary } from "./sticky-window-group";
import { beginNoteDrag, endNoteDrag, setStickyMaximumSize, type NoteDrag } from "./sticky-resize";
import { CONTAINER_ID } from "./sticky-manager-constants";
import { setCollapsedSize } from "./sticky-collapse";
import { positionStickyWidget, wireStickyGeometryPersistence } from "./sticky-widget-geometry";
import { carouselWindow, preserveCarouselPosition } from "./sticky-carousel";
import { StickyTaskStore } from "./sticky-task-store";
import { StickyPinSync } from "./sticky-pin-sync";
import { applyStickyBackgroundColor } from "./sticky-background";

/**
 * Owns the floating task widget windows — the product differentiator.
 *
 * A task floats iff it is PINNED AND still actionable (SENT or ACKNOWLEDGED).
 * Actionable tasks auto-pin on every live server push (see
 * StickyPinSync.autopinActionable), so a freshly ALLOCATED task pops up on its
 * own showing Acknowledge / Ignore — no manual pin or prior acknowledge needed.
 *
 * The note is a persistent desktop overlay: always on top of every other
 * application, on every workspace, and never hidden because focus moved
 * elsewhere (see createStickyWindow). Nothing here reacts to which application
 * is in front.
 *
 * ── What removes a note ──────────────────────────────────────────────────────
 * Completing, ignoring or leaving the task, or the user's explicit Unpin
 * (unpin()). That is the whole list: an allocation you have not dealt with does
 * not go away because you read it, closed the app, or restarted the machine.
 * The server decides the first three — a terminal status drops the task from
 * /tasks/sticky and prunePinned then tears the window down.
 *
 * Unpin is persisted (see ./sticky-state's `unpinned`) and respected by every
 * automatic path, so it holds across server pushes and restarts. Opening a task
 * never unpins it: an earlier version retired a note whenever its task was
 * merely read in the inbox, with the task still outstanding.
 *
 * Lifecycle on the note: a SENT note offers Acknowledge / Ignore. Ignoring drops
 * it from the server's actionable list → prunePinned tears the window down.
 * Acknowledging keeps it floating but locks it (Complete only) — the user can
 * COLLAPSE it to a pill (setCollapsed). The pinned set persists across relaunches
 * so an unfinished commitment comes back.
 *
 * This class is the orchestrator: window/carousel lifecycle lives here; pin-set
 * bookkeeping is delegated to ./sticky-pin-sync.ts (the `pinSync` hooks below),
 * geometry to ./sticky-widget-geometry.ts, the task list to ./sticky-task-store.ts.
 */
export class StickyManager {
  /** The single carousel window, or null while nothing is pinned/floating. */
  private win: BrowserWindow | null = null;
  /** The complete floating set as of the last reconcile(). The renderer only
   *  receives a small window from this list, but navigation uses the full set. */
  private visible: StickyTaskDTO[] = [];
  /** Which entry of `visible` the carousel currently shows. */
  private currentIndex = 0;
  private store = new StickyTaskStore();
  /** A just-re-pinned task the carousel should page to as soon as it can. */
  private pendingFocus: string | undefined;
  private pinSync = new StickyPinSync({
    reconcile: () => this.reconcile(),
    showTask: (taskId) => this.showTask(taskId),
    setPendingFocus: (taskId) => {
      this.pendingFocus = taskId;
    },
    getWin: () => this.win,
    setCollapsed: (collapsed) => this.setCollapsed(collapsed),
    ensurePlaceholder: (taskId) => this.store.ensurePlaceholder(taskId),
  });

  /** Latest known actionable task list (server returns only SENT/ACKNOWLEDGED).
   *  Stored whole so taskCount()/tray reflect ALL active tasks, while only the
   *  pinned∩actionable subset is actually floated.
   *
   *  `live` distinguishes a real server push (which can auto-pin freshly
   *  allocated tasks) from the bootstrap cache push (possibly stale — its
   *  already-pinned tasks still restore via reconcile(), but we don't auto-pin
   *  off a stale snapshot). */
  setTasks(tasks: StickyTaskDTO[], opts: { live?: boolean } = {}): void {
    this.store.setAll(tasks);
    if (opts.live) this.pinSync.autopinActionable(this.store.all());
    this.reconcile();
    if (this.pendingFocus) {
      this.showTask(this.pendingFocus);
      this.pendingFocus = undefined;
    }
  }

  /** Mirror the user's durable pin state from sticky-svc — see StickyPinSync. */
  applyServerPinState(state: { pinned: readonly string[]; unpinned: readonly string[] }): void {
    this.pinSync.applyServerPinState(state);
  }

  /** Explicit Unpin, from the note's own Unpin button — see StickyPinSync. */
  unpin(taskId: string): void {
    this.pinSync.unpin(taskId);
  }

  taskFor(id: string): StickyTaskDTO | undefined {
    return this.store.find(id);
  }

  taskCount(): number {
    return this.store.count();
  }

  /** Pin a task to the desktop on request — see StickyPinSync. */
  pin(taskId: string): PinResult {
    return this.pinSync.pin(taskId);
  }

  /** Point the carousel at a specific task, if it's currently floating.
   *  No-op (silently) if the task isn't in the visible set — callers only
   *  invoke this right after a reconcile that should have put it there. */
  private showTask(taskId: string): void {
    const i = this.visible.findIndex((t) => t.taskId === taskId);
    if (i === -1) return;
    this.currentIndex = i;
    this.pushCurrent();
  }

  /** Task ids currently pinned to the desktop (the in-app cards mirror this to
   *  lock an acknowledged pinned task to Complete-only). */
  listPinned(): string[] {
    return getPinned();
  }

  /**
   * A note's renderer has registered its "sticky:task" listener and signalled
   * readiness. Push the freshest task to it now.
   *
   * The window is created with a one-shot did-finish-load push, but that event
   * can fire before the renderer's React effect subscribes — dropping the push
   * (ipcRenderer doesn't buffer) and leaving the note on "Loading…" until the
   * next task list change, which may never come after a lone acknowledge. This
   * handshake guarantees the note paints its task as soon as it's ready.
   */
  onRendererReady(): void {
    this.pushCurrent();
  }

  /** Drop pinned ids no longer in the latest LIVE list — see StickyPinSync. */
  prunePinned(liveIds: Iterable<string>): void {
    this.pinSync.prunePinned(liveIds);
  }

  /** Collapse a note to a small pill, or expand it back — see ./sticky-collapse.ts. */
  setCollapsed(collapsed: boolean): void {
    setCollapsedSize(this.win, collapsed);
  }

  /** Re-confine the note to the primary display. Called on display
   *  add/remove/metrics-change so unplugging the monitor it drifted toward
   *  can't strand it off the main desktop screen. */
  reclampAll(): void {
    if (this.win && !this.win.isDestroyed()) setStickyMaximumSize(this.win);
    reclampGroupToPrimary(this.win ? [this.win] : []);
  }

  /** Advance the carousel to the next pinned task, wrapping around. A no-op
   *  with 0 or 1 floating tasks (arrows are hidden in that case anyway). */
  next(): void {
    if (this.visible.length <= 1) return;
    this.currentIndex = (this.currentIndex + 1) % this.visible.length;
    this.pushCurrent();
  }

  /** Retreat the carousel to the previous pinned task, wrapping around. */
  prev(): void {
    if (this.visible.length <= 1) return;
    this.currentIndex = (this.currentIndex - 1 + this.visible.length) % this.visible.length;
    this.pushCurrent();
  }

  private reconcile(): void {
    // Keep the complete pinned/actionable set here. pushCurrent() windows the
    // payload sent to the renderer without discarding navigation targets.
    const visible = selectFloatingTasks(this.store.all(), getPinned(), -1);

    if (visible.length === 0) {
      if (this.win && !this.win.isDestroyed()) this.win.close();
      this.win = null;
      this.visible = [];
      this.currentIndex = 0;
      gc([CONTAINER_ID]);
      return;
    }

    const newIndex = preserveCarouselPosition(this.visible, this.currentIndex, visible);
    this.visible = visible;
    this.currentIndex = newIndex;

    if (!this.win || this.win.isDestroyed()) {
      const collapsed = getGeometry(CONTAINER_ID)?.collapsed ?? false;
      const win = createStickyWindow(collapsed);
      this.win = win;
      positionStickyWidget(win);
      wireStickyGeometryPersistence(win);
      // Look up the freshest carousel state when the page finishes loading
      // (not a captured snapshot), and fire once so an HMR reload can't
      // re-push stale data over a newer render.
      win.webContents.once("did-finish-load", () => this.pushCurrent());
    } else {
      this.pushCurrent();
    }

    // GC against the container's own key so sticky-state.json doesn't grow
    // forever. There's exactly one entry for it (unlike the old per-task
    // scheme), so this just keeps it exempt from the age-out sweep for as
    // long as something is pinned.
    gc([CONTAINER_ID]);
  }

  /** Sync the note's native background to its renderer's theme — see ./sticky-background.ts. */
  setBackgroundColor(color: string): void {
    applyStickyBackgroundColor(this.win, color);
  }

  private pushCurrent(): void {
    const w = this.win;
    if (w && !w.isDestroyed()) {
      w.webContents.send("sticky:tasks", carouselWindow(this.visible, this.currentIndex));
    }
  }

  /** Start a renderer-driven move or resize (Linux — see ./sticky-resize).
   *  A collapsed pill has a fixed size, so it can be moved but never resized. */
  beginDrag(drag: NoteDrag): void {
    const w = this.win;
    if (!w || w.isDestroyed()) return;
    if (drag !== "move" && getGeometry(CONTAINER_ID)?.collapsed) return;
    beginNoteDrag(w, drag);
  }

  endDrag(): void {
    const w = this.win;
    if (!w || w.isDestroyed()) return;
    endNoteDrag(w);
    // Windows/macOS do this on 'moved', which Linux never emits: a note let go
    // on a secondary monitor returns to the primary display. The move/resize
    // events persist the corrected bounds.
    snapBackIfOffPrimary(w);
  }

  destroyAll(): void {
    if (this.win && !this.win.isDestroyed()) this.win.destroy();
    this.win = null;
  }
}
