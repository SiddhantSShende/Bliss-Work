import type { BrowserWindow } from "electron";
import { canFloatTask, idsToPrune, type PinResult, type StickyTaskDTO } from "@taskboard/shared";
import {
  addPinned,
  addUnpinned,
  getGeometry,
  getPinned,
  getUnpinned,
  isPinned,
  isUnpinned,
  removePinned,
  removeUnpinned,
} from "./sticky-state";
import { CONTAINER_ID } from "./sticky-manager-constants";

/** The StickyManager operations StickyPinSync drives as a side effect of a
 *  pin-state change — kept as hooks so the pin/unpin bookkeeping here never
 *  touches `BrowserWindow`/carousel state directly. */
export interface PinSyncHooks {
  reconcile(): void;
  showTask(taskId: string): void;
  setPendingFocus(taskId: string): void;
  getWin(): BrowserWindow | null;
  setCollapsed(collapsed: boolean): void;
  ensurePlaceholder(taskId: string): void;
}

/**
 * Pin/unpin bookkeeping for StickyManager: deciding which task ids are
 * pinned, persisting that via ./sticky-state, and triggering a reconcile —
 * split out from window/carousel concerns (see StickyManager's own doc
 * comment for the product-level rules this enforces).
 */
export class StickyPinSync {
  constructor(private hooks: PinSyncHooks) {}

  /**
   * Pin every actionable (SENT/ACKNOWLEDGED) task not already pinned. This is
   * what makes an allocation auto-float: the ws-process re-fetches
   * /tasks/sticky on every `task.*` event, so a newly assigned SENT task lands
   * in the store and gets pinned + reconciled into the carousel.
   *
   * The one thing that holds a task back is the user's explicit Unpin — an
   * actionable task they have not completed, ignored or unpinned is one this is
   * supposed to keep putting back.
   */
  autopinActionable(tasks: Iterable<StickyTaskDTO>): void {
    for (const t of tasks) {
      if (isUnpinned(t.taskId)) continue;
      if (!isPinned(t.taskId) && canFloatTask(t.myStatus)) {
        addPinned(t.taskId);
      }
    }
  }

  /**
   * Mirror the user's durable pin state from sticky-svc onto this machine.
   *
   * sticky-svc is the authority on what the USER chose, because it is the one
   * thing every device of theirs shares: a pin made on the web, or on a second
   * desktop, lands here as PINNED, and an Unpin made anywhere lands as UNPINNED.
   * The local pinned/unpinned sets (./sticky-state) are only the mirror that lets
   * windows restore offline — they never overrule a successful server read:
   *
   *   server UNPINNED → drop the note and remember it as unpinned, so no
   *                     automatic path (autopin, acknowledge) puts it back;
   *   server PINNED   → clear any local unpin and float it. A task going from
   *                     unpinned to pinned is an explicit RE-pin, so the carousel
   *                     pages to it (as pin() does for a newly pinned task).
   *
   * Ids the server says nothing about are left alone — a task with no sticky-svc
   * row yet still auto-pins locally — and a failed or unconfigured read never
   * reaches this (the caller passes nothing), degrading to the local mirror
   * instead of wiping anyone's desktop. Completion/leave/ignore still only ever
   * removes a note through prunePinned, driven by task-svc's actionable list.
   */
  applyServerPinState(state: { pinned: readonly string[]; unpinned: readonly string[] }): void {
    for (const id of state.unpinned) {
      if (typeof id !== "string" || !id) continue;
      removePinned(id);
      addUnpinned(id);
    }
    let repinned: string | undefined;
    for (const id of state.pinned) {
      if (typeof id !== "string" || !id) continue;
      if (isUnpinned(id)) {
        removeUnpinned(id);
        repinned = id;
      }
      addPinned(id);
    }
    this.hooks.reconcile();
    if (repinned) {
      this.hooks.showTask(repinned);
      // The task list this push belongs with usually arrives right after (see
      // index.ts), and a freshly pinned task may not be in the list we hold yet.
      // Remember it so setTasks can page to it once it is.
      this.hooks.setPendingFocus(repinned);
    }
  }

  /**
   * Explicit Unpin, from the note's own Unpin button — and from nowhere else.
   *
   * This is the LOCAL half, applied at once so the note goes the instant the
   * button is pressed. The caller (index.ts) also writes it to sticky-svc, which
   * is what makes it durable and shared; the next server read confirms it. It
   * removes the task from the pinned set AND records the veto that keeps auto-pin
   * from putting it straight back on the next push (see ./sticky-state). The task
   * itself is untouched: this is about where its note
   * lives, not the commitment, so it stays in the in-app Tasks list with all its
   * actions.
   *
   * reconcile() then drops it from the carousel (closing the shared window if
   * it was the last one), advancing the index like any other removal.
   */
  unpin(taskId: string): void {
    if (typeof taskId !== "string" || !taskId) return;
    removePinned(taskId);
    addUnpinned(taskId);
    this.hooks.reconcile();
  }

  /**
   * Pin a task to the desktop on request (the acknowledge auto-pin in the app's
   * query bridge; actionable tasks already auto-pin via autopinActionable).
   * Returns the authoritative pinned set so the renderer reflects reality.
   *
   * - Idempotent: re-pinning a task surfaces its existing note (restoring a
   *   minimized window / expanding a collapsed pill) rather than duplicating it.
   * - There is no carousel-size cap: every actionable task can be pinned and
   *   the renderer receives only the current lazy window.
   * - Refuses (reason "unpinned") a task the user's shared pin state says is
   *   UNPINNED: acknowledging is not a request to re-pin. This is the AUTOMATIC
   *   path only. The user's own explicit Pin goes to sticky-svc
   *   (ApiClient.stickyPin), which clears the unpin on every device and arrives
   *   here through applyServerPinState — so an Unpin is never permanent.
   * - The note floats with whatever real status the task has (SENT → Acknowledge
   *   / Ignore; ACKNOWLEDGED → Complete); the next list fills in any lag.
   */
  pin(taskId: string): PinResult {
    if (typeof taskId !== "string" || !taskId) {
      return { ok: false, reason: "invalid", pinned: getPinned() };
    }
    if (isUnpinned(taskId)) {
      return { ok: false, reason: "unpinned", pinned: getPinned() };
    }
    if (isPinned(taskId)) {
      // Already pinned — bring the CONTAINER into view and page it to this
      // task, rather than creating or duplicating anything.
      const win = this.hooks.getWin();
      if (win && !win.isDestroyed() && win.isMinimized()) win.restore();
      if (getGeometry(CONTAINER_ID)?.collapsed) this.hooks.setCollapsed(false);
      this.hooks.reconcile();
      this.hooks.showTask(taskId);
      // Deliberately do NOT focus()/raise the note: it is a non-focusable
      // companion window whose z-order is the OS's business, not ours.
      // Making it visible again just means restoring/expanding it in place.
      return { ok: true, pinned: getPinned() };
    }
    // If the task isn't known yet (a very fresh assign + immediate manual
    // pin before /tasks/sticky has been re-fetched), the store synthesises a
    // placeholder row so reconcile() creates the window now rather than
    // waiting for the next list. The next setTasks fills in the real fields.
    this.hooks.ensurePlaceholder(taskId);
    addPinned(taskId);
    this.hooks.reconcile();
    // A newly pinned task is what the carousel shows now — satisfies "newly
    // pinned tasks automatically become available in the same carousel"
    // without making the user page to find it.
    this.hooks.showTask(taskId);
    return { ok: true, pinned: getPinned() };
  }

  /**
   * Drop from the pinned set any pinned id NOT present in the latest LIVE list.
   * The server's /tasks/sticky endpoint returns only SENT/ACKNOWLEDGED tasks,
   * so completion (or leave/ignore from another surface) manifests as ABSENCE.
   * The utilityProcess only emits a list after a SUCCESSFUL fetch, so absence
   * here reliably means "no longer active" — safe to unpin and forget.
   *
   * MUST be called only on a live server push, never on the bootstrap cache
   * push (a stale/empty cache would wrongly unpin an unfinished commitment).
   */
  prunePinned(liveIds: Iterable<string>): void {
    const live = [...liveIds];
    // A task that has left the actionable set can also forget it was unpinned:
    // the persisted veto stays bounded, and a task which becomes actionable
    // AGAIN (reassigned, re-opened) is free to pin itself once more.
    for (const id of idsToPrune(getUnpinned(), live)) {
      removeUnpinned(id);
    }
    for (const id of idsToPrune(getPinned(), live)) {
      removePinned(id);
    }
    // No per-task window/geometry to tear down individually any more —
    // reconcile() drops the pruned ids from the carousel's visible set and
    // closes the shared window if nothing is left floating.
    this.hooks.reconcile();
  }
}
