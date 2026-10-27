import { ApiClient, ApiError, type StickyTaskDTO } from "@taskboard/shared";
import { createRefreshGate, overlayPendingPins, type PinStates } from "./sticky-refresh";

/** Delays (ms) between refreshSticky's own retry attempts, on top of whatever
 *  retry api.tasksSticky() already does internally for an expired token. A
 *  task.* event fires this exactly once per change, so a single transient
 *  failure here — not "offline", just one dropped request — used to mean the
 *  ONE fetch that would have auto-pinned a freshly assigned task silently
 *  never happened, with nothing to trigger it again until some unrelated
 *  task.* event came in (or the next launch). Short and few: this gates how
 *  fast a legitimate new allocation appears, so it must not turn a real
 *  assignment into a multi-minute wait. */
const STICKY_REFRESH_RETRY_DELAYS_MS = [500, 1500];

/** Retry delays for the user's own pin/unpin write. Short and few, like the
 *  refresh retries: the note is already gone locally, this makes it durable. */
const PIN_WRITE_RETRY_DELAYS_MS = [500, 1500];

/** What one successful /tasks/sticky + /sticky/pins read produced. */
interface StickyRead {
  tasks: StickyTaskDTO[];
  /** The user's pinned / explicitly-unpinned task ids as sticky-svc holds them.
   *  null when sticky-svc is unconfigured or was unreachable. */
  pins: PinStates | null;
}

export interface StickySyncDeps {
  send(msg: unknown): void;
  getApi(): ApiClient | null;
  getToken(): string | null;
}

export interface StickySync {
  refreshSticky(): Promise<void>;
  writePin(taskId: string, pinned: boolean): Promise<void>;
  /** Drop any refresh in flight / queued pin write for a user who just signed out. */
  cancelSignedOut(): void;
}

/**
 * Task-note sync: re-reads which notes belong on this desktop (task-svc's
 * /tasks/sticky — the content authority) and the user's pin choices
 * (sticky-svc's /sticky/pins — the authority on what the USER chose, shared
 * across every device of theirs), then hands main the result.
 *
 * The pin read is advisory in one direction only: a sticky-svc outage, an
 * unconfigured build or a failed read yields `pins: null`, and main then keeps
 * whatever it has — it never wipes a desktop off an absent answer.
 */
export function createStickySync(deps: StickySyncDeps): StickySync {
  /**
   * Pin/unpin requests this process has sent and not yet seen settle, by task.
   * Only ever overlaid on a read (see overlayPendingPins); never persisted.
   */
  const pendingPinWrites = new Map<string, "PINNED" | "UNPINNED">();

  /** Only the newest refresh may publish — see createRefreshGate. */
  const stickyRefreshGate = createRefreshGate<StickyRead>();

  /** Hand a read to main, and tell sticky-svc these reached a screen. */
  function publishSticky({ tasks, pins }: StickyRead) {
    deps.send({ type: "sticky", tasks, pins: pins ?? undefined });

    // Tell sticky-svc these reached a screen, so the delivery watchdog stops
    // nudging about them. Fire-and-forget: a failure costs one redundant
    // nudge, which is far cheaper than letting it break the notes.
    if (pins) {
      const actionable = new Set(tasks.map((t) => t.taskId));
      for (const taskId of pins.pinned) {
        if (actionable.has(taskId)) void deps.getApi()?.stickyAckDelivery(taskId).catch(() => {});
      }
    }
  }

  async function refreshSticky(): Promise<void> {
    const api = deps.getApi();
    if (!api || !deps.getToken()) return;
    const ticket = stickyRefreshGate.begin();
    for (let attempt = 0; ; attempt++) {
      try {
        const [tasksResult, pinsResult] = await Promise.allSettled([
          api.tasksSticky(),
          api.stickyPinStates(),
        ]);
        // The task list is load-bearing; a failure here is a real failure and
        // takes the retry path below.
        if (tasksResult.status === "rejected") throw tasksResult.reason;

        // The pin set is advisory. A rejection is logged once and otherwise
        // ignored — it must not stop the notes appearing.
        if (pinsResult.status === "rejected") {
          console.warn(
            "[sticky] pin authority unavailable, using task list alone:",
            pinsResult.reason instanceof Error ? pinsResult.reason.message : pinsResult.reason,
          );
        }
        const read: StickyRead = {
          tasks: tasksResult.value,
          pins:
            pinsResult.status === "fulfilled" && pinsResult.value
              ? overlayPendingPins(pinsResult.value, pendingPinWrites)
              : null,
        };

        // Only the newest refresh publishes: a slower older one landing after it
        // would re-pin a task the newer list had just dropped as completed or
        // ignored. An older one is kept as a spare instead, for the case below.
        if (stickyRefreshGate.succeeded(ticket, read)) publishSticky(read);
        return;
      } catch (e) {
        // A newer refresh (or a sign-out) owns the outcome now; retrying this one
        // would only add load.
        if (!stickyRefreshGate.isCurrent(ticket)) return;
        const delay = STICKY_REFRESH_RETRY_DELAYS_MS[attempt];
        if (delay === undefined) {
          // Genuinely offline, or the server is down — keep the last known list
          // rather than wiping pinned notes off a transient failure. The next
          // task.* event (or app launch) tries again.
          console.error("[sticky] refresh failed after retries:", e instanceof Error ? e.message : e);
          // The newest refresh has nothing to publish, but an older one that did
          // succeed may: better than leaving the notes stale until that next event.
          const spare = stickyRefreshGate.gaveUp(ticket);
          if (spare) publishSticky(spare);
          return;
        }
        await new Promise((resolve) => setTimeout(resolve, delay));
      }
    }
  }

  /**
   * Send the user's explicit pin/unpin to sticky-svc — what makes it durable and
   * shared — then re-read.
   *
   * If every attempt fails (offline, service down) nothing is queued: the next
   * read is server truth and puts the note back. That is the honest outcome, since
   * the other devices never heard about the Unpin, and the alternative — a
   * device-local choice nothing else knows about — is the bug this replaces.
   */
  async function writePin(taskId: string, pinned: boolean): Promise<void> {
    const api = deps.getApi();
    if (!api) return;
    pendingPinWrites.set(taskId, pinned ? "PINNED" : "UNPINNED");
    try {
      for (let attempt = 0; ; attempt++) {
        try {
          await (pinned ? api.stickyPin(taskId) : api.stickyUnpin(taskId));
          return;
        } catch (e) {
          // A 4xx is an answer (not assigned to me / already finished), not a
          // blip: retrying cannot change it.
          const definitive = e instanceof ApiError && e.status >= 400 && e.status < 500;
          const delay = definitive ? undefined : PIN_WRITE_RETRY_DELAYS_MS[attempt];
          if (delay === undefined) {
            console.error("[sticky] pin write failed after retries:", e instanceof Error ? e.message : e);
            return;
          }
          await new Promise((resolve) => setTimeout(resolve, delay));
        }
      }
    } finally {
      pendingPinWrites.delete(taskId);
      await refreshSticky();
    }
  }

  function cancelSignedOut(): void {
    stickyRefreshGate.cancel();
    pendingPinWrites.clear();
  }

  return { refreshSticky, writePin, cancelSignedOut };
}
