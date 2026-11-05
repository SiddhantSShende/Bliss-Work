import type { QueryClient } from "@tanstack/react-query";
import type { WsStatus } from "@taskboard/shared";

/**
 * Cache resync after the WebSocket comes back.
 *
 * The gateway replays at most the last 100 events on reconnect (maxReplayHard
 * and maxReplayDefault in ws-gateway's store/outbox.go; the per-user outbox is
 * also trimmed to 100 entries and expires after 24 h). A laptop that slept
 * overnight, a long network loss or a gateway deploy can miss more than that
 * (or events older than the outbox), and `refetchOnWindowFocus` is off, so
 * without this the open screens would keep showing stale messages, inbox and
 * tasks until something else happened to refetch them.
 *
 * Only roots whose contents are PUSHED over the socket are listed. Everything
 * else is left alone on purpose — e.g. `["mail", id]` is a composer's resumed
 * draft (staleTime Infinity precisely so a refetch cannot land mid-sentence) and
 * `["staticMap", …]` is an immutable image.
 */
const RESYNC_ROOTS: ReadonlySet<string> = new Set([
  "conversations",
  "messages",
  "reactions",
  "tasks",
  "calls",
  "callHistory",
  "channelCalls",
  "onCall",
  "notifications",
  "unreadCounts",
  "channels",
  "channelMessages",
  "channelReadReceipts",
  "channelReactions",
  "channelRoster",
  "unifiedInbox",
  "inboxPeers",
  "inboxPeerFeed",
  "thread",
  "threadMessages",
  "stickyPinStates",
]);

/** Wait for the gateway's replay burst to land (and for a flapping connection
 *  to settle) before refetching, so a flaky link costs one resync, not many. */
export const RESYNC_DELAY_MS = 1_000;
/** Extra random wait added to the above, so clients that reconnected together
 *  (a gateway restart drops everyone at once) do not all refetch every pushed
 *  root in the same instant. */
export const RESYNC_JITTER_MS = 4_000;
/** The longest a resync can be deferred by the delay and jitter alone. */
export const RESYNC_MAX_DELAY_MS = RESYNC_DELAY_MS + RESYNC_JITTER_MS;
/** A resync never starts sooner than this after the previous one finished
 *  starting. A link that keeps dropping is still resynced after every gap — the
 *  gaps are what lose events — but at most this often. */
export const RESYNC_MIN_INTERVAL_MS = 10_000;

export interface StatusSource {
  onStatus(handler: (s: WsStatus) => void): () => void;
}

/**
 * Invalidates the pushed-data queries when `ws` reaches "open" after having
 * been down — NOT on the first connect, where nothing has been loaded yet that
 * the socket could have missed. `invalidateQueries` refetches only the ACTIVE
 * matches; inactive ones are marked stale and refetch when next mounted.
 *
 * Coordination: one resync is pending at a time (each reconnect restarts its
 * wait); a connection that drops again before it runs cancels it, since a
 * refetch against a dead link only fails and the next open re-arms it; and
 * consecutive resyncs are at least RESYNC_MIN_INTERVAL_MS apart.
 *
 * Returns the unsubscribe/cancel function.
 */
export function watchReconnectResync(
  ws: StatusSource,
  qc: Pick<QueryClient, "invalidateQueries">,
  delayMs: number = RESYNC_DELAY_MS,
  onReconnected?: () => void,
  random: () => number = Math.random,
): () => void {
  let everOpen = false;
  let wasDown = false;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let lastRunAt = Number.NEGATIVE_INFINITY;

  const cancel = () => {
    if (timer !== null) clearTimeout(timer);
    timer = null;
  };

  const run = () => {
    timer = null;
    lastRunAt = Date.now();
    void qc.invalidateQueries({
      predicate: (q) => RESYNC_ROOTS.has(String(q.queryKey[0])),
    });
  };

  const off = ws.onStatus((s) => {
    if (s === "closed") {
      wasDown = true;
      cancel();
      return;
    }
    if (s !== "open") return;
    // A connect that only succeeded after earlier failed attempts is still the
    // first connect: nothing was loaded through an earlier open socket.
    const reconnected = everOpen && wasDown;
    everOpen = true;
    wasDown = false;
    if (!reconnected) return;
    onReconnected?.();
    cancel();
    const spread = delayMs + random() * RESYNC_JITTER_MS;
    const spacing = lastRunAt + RESYNC_MIN_INTERVAL_MS - Date.now();
    timer = setTimeout(run, Math.max(spread, spacing));
  });

  return () => {
    off();
    cancel();
  };
}
