/**
 * When does a channel message count as READ on this phone, and when is that told to the server?
 *
 * The server keeps ONE read cursor per member per channel (messaging-svc `channel_members.last_read_seq`):
 * "everything up to seq N". `POST /channels/{id}/read` moves it forward and never backward, so the receipts
 * the sender sees ("Seen by 3") are exactly as honest as what is sent here. The rules:
 *
 *  - ONLY MESSAGES ACTUALLY ON SCREEN count. The position is the highest message currently visible in the list
 *    (the screen reports it through FlatList's viewability, after a short dwell so scrolling past does not
 *    count). A push notification arriving, a socket event, or the channel merely being loaded reports nothing.
 *    (A cursor is a single position, so a message below an older unseen one carries the older ones with it —
 *    that is the model the web client and the unread badge already use.)
 *  - NOTHING IS REPORTED WHILE THE PERSON IS NOT LOOKING: the app in the background, or the channel screen not
 *    the focused one. Visibility is still tracked meanwhile, so the moment they are back, what is on screen is
 *    what gets reported.
 *  - A POSITION IS SENT ONCE. The cursor only moves forward, so the same or a lower position is never sent
 *    again, one request is in flight at a time, and a burst of scrolling collapses into one request (debounce).
 *  - A FAILED SEND (offline, a server error) loses nothing: it is retried on a timer while the person is still
 *    looking, and again with the next change. Repeats are harmless — the server applies GREATEST, so a retry
 *    after a dropped response cannot create a second receipt or move anyone backward.
 *  - Unsent messages (the optimistic `temp:` rows) are never positions: their seq is a placeholder far larger
 *    than any real one and would mark every future message as read.
 *
 * No React, no timers of its own: the caller injects them, so every rule above is tested deterministically.
 */

export interface ReadTrackerDeps {
  /** Tell the server the person has read up to `seq`. Rejects on any failure. */
  send(seq: number): Promise<unknown>;
  setTimer(fn: () => void, ms: number): unknown;
  clearTimer(handle: unknown): void;
  /** Called after the server accepted a position. */
  onAcked?(seq: number): void;
}

export interface ReadTrackerOptions {
  /** Quiet period after the last change before a position is sent. */
  debounceMs?: number;
  /** How long to wait before retrying a failed send. */
  retryMs?: number;
  /** The longest a pending position waits while the person keeps scrolling (the debounce is otherwise restarted by every move). */
  maxWaitMs?: number;
}

export interface ReadTracker {
  /** The seqs of the messages visible right now (ANY number of them; invalid ones are ignored). */
  visible(seqs: readonly number[]): void;
  /** Whether the person is looking at this channel: the screen is focused AND the app is in the foreground. */
  setActive(active: boolean): void;
  /** Stop everything (screen left). */
  dispose(): void;
  /** Highest position the server has accepted from this tracker. */
  readonly acked: number;
}

/** A real, server-assigned position. */
export const isRealSeq = (n: unknown): n is number => typeof n === 'number' && Number.isSafeInteger(n) && n > 0 && n < Number.MAX_SAFE_INTEGER;

export function createReadTracker(deps: ReadTrackerDeps, opts: ReadTrackerOptions = {}): ReadTracker {
  const debounceMs = opts.debounceMs ?? 600;
  const retryMs = opts.retryMs ?? 15_000;
  const maxWaitMs = opts.maxWaitMs ?? 5_000;
  let active = false;
  let visibleMax = 0;
  let acked = 0;
  let inFlight = false;
  let timer: unknown = null;
  let maxTimer: unknown = null;
  let disposed = false;

  const clear = () => {
    if (timer !== null) deps.clearTimer(timer);
    if (maxTimer !== null) deps.clearTimer(maxTimer);
    timer = null;
    maxTimer = null;
  };
  const fire = () => {
    clear();
    void flush();
  };
  /**
   * A DEBOUNCE: every change restarts the quiet period, so a long scroll is one request when they pause rather
   * than one per tick. The max-wait timer, started with the first change and never restarted, keeps a very long
   * scroll from going unreported for good.
   */
  const schedule = (ms: number, restart = false) => {
    if (disposed || !active || inFlight || visibleMax <= acked) return;
    if (timer !== null) {
      if (!restart) return;
      deps.clearTimer(timer);
    }
    timer = deps.setTimer(fire, ms);
    if (maxTimer === null) maxTimer = deps.setTimer(fire, Math.max(ms, maxWaitMs));
  };

  async function flush() {
    if (disposed || !active || inFlight || visibleMax <= acked) return;
    const seq = visibleMax;
    inFlight = true;
    try {
      await deps.send(seq);
      acked = Math.max(acked, seq);
      deps.onAcked?.(seq);
    } catch {
      // Not acknowledged: leave `acked` alone and try again shortly (still only if they are looking).
      inFlight = false;
      schedule(retryMs);
      return;
    }
    inFlight = false;
    // They may have scrolled on while that was in flight.
    schedule(debounceMs);
  }

  return {
    visible(seqs) {
      let max = 0;
      for (const s of seqs) if (isRealSeq(s) && s > max) max = s;
      const moved = max !== visibleMax;
      visibleMax = max;
      // Re-reporting the same position is not movement: it must not keep postponing the send.
      schedule(debounceMs, moved);
    },
    setActive(next) {
      if (disposed || next === active) return;
      active = next;
      if (!active) clear();
      else schedule(debounceMs);
    },
    dispose() {
      disposed = true;
      active = false;
      clear();
    },
    get acked() {
      return acked;
    },
  };
}
