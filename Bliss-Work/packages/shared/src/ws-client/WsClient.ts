/**
 * Typed multiplexed WebSocket client used by BOTH the web app and the Electron
 * utilityProcess. Single connection; jittered exponential-backoff reconnect;
 * heartbeat ping/pong; per-event-type subscriptions; client-side dedup on
 * eventId; emits raw ServerEvents after zod validation.
 */
import { ServerEvent, ControlFrame, type ClientFrame } from "../types/events";
import { decodeJwtPayload } from "../lib/jwt";
import { logger } from "../logging";

/**
 * What the client knows about an event beyond the event itself.
 *
 * `replayed` is true for anything delivered in the connect-time catch-up burst
 * — i.e. it happened before this socket existed. Caches must still be patched
 * from it; anything that ANNOUNCES (a toast, a re-pinned desktop note, a sound)
 * must not fire, or every launch replays the last 200 events at the user.
 */
export interface WsEventMeta {
  replayed: boolean;
}

type Handler = (e: ServerEvent, meta: WsEventMeta) => void;
type StatusHandler = (s: WsStatus) => void;
type ControlHandler = (f: ControlFrame) => void;
export type WsStatus = "connecting" | "open" | "closed" | "reauth";

export interface WsClientOptions {
  url: string;
  /** Returns a fresh access token (used on connect + on token.refresh.required). */
  getToken: () => string | Promise<string>;
  /** Called when the server asks for a fresh token; should refresh + return it. */
  refreshToken?: () => Promise<string>;
  /** True once the session is over for good (the rotating-refresh family was
   *  revoked, or it expired). Retrying cannot bring it back, so the client parks
   *  instead of reconnecting. Omit where no terminal signal exists. */
  isDead?: () => boolean;
  lastSeenSeq?: () => number | undefined;
  /** Injected for non-browser (Electron utilityProcess) environments. */
  WebSocketImpl?: typeof WebSocket;
}

const PING_INTERVAL_MS = 20_000;
/** How long to wait for a pong after sending a ping before treating the
 *  connection as a zombie. A socket can sit at readyState OPEN with no bytes
 *  actually flowing — a dead NAT/proxy path, a silent network partition — and
 *  without this the heartbeat is send-only: pings go out forever and nothing
 *  ever notices the replies stopped. Mirrors ws-gateway's own pingTimeout
 *  (10s — see services/ws-gateway/internal/server/conn.go) so the client
 *  notices a stall on roughly the same timescale the server would. */
const PONG_TIMEOUT_MS = 10_000;
/** First retry waits between half of this and all of it; each failure doubles
 *  the window up to MAX_BACKOFF_MS. */
const BASE_BACKOFF_MS = 1_000;
const MAX_BACKOFF_MS = 30_000;
/** A socket has to stay up this long before the backoff resets. Resetting on
 *  `onopen` meant a gateway that accepts the upgrade and immediately closes it
 *  (a failing hello, an overloaded node, a replay error) was redialled at the
 *  FIRST step forever — a tight loop that scales with the number of clients. */
const STABLE_AFTER_MS = 30_000;
const DEDUP_LRU = 2048;
/** How long to wait for `onopen` before giving up on this attempt. A refused
 *  connection fires `onerror`/`onclose` promptly on its own; this exists for the
 *  case a handshake just HANGS (a proxy/firewall swallowing the WS upgrade, a
 *  dead-but-not-reset network path) rather than being actively rejected — with
 *  no timeout, the socket sits in CONNECTING forever, `scheduleReconnect()` is
 *  never reached (only `onclose` calls it), and `connect()`'s own idempotency
 *  guard (readyState 0 or 1 → no-op, see below) then makes every later
 *  token-forward a silent no-op too. Generous by design — bound the failure,
 *  don't time the happy path — same reasoning as REPLAY_GRACE_MS. */
const CONNECT_TIMEOUT_MS = 10_000;
/** How long to wait for `replay.done` before assuming it isn't coming. On a
 *  healthy gateway the catch-up burst follows `hello` within milliseconds, but the
 *  gateway lets a hello run up to 30 s when a dependency is slow (and then says so
 *  with `replay.failed`); a shorter grace would announce up to 100 replayed events
 *  as live ones — a toast storm — whenever that happens. It exists to bound the
 *  failure of an older gateway that never sends the marker, not to time the happy
 *  path. */
const REPLAY_GRACE_MS = 35_000;
// Phase 5: per-thread (or per-conversation when no thread is set) ack batching
// window. 500 ms keeps "Delivered" feeling instant to the sender while
// preventing a 1-msg-per-second-per-recipient HTTP storm to messaging-svc
// when a recipient catches up on a busy thread.
const ACK_FLUSH_MS = 500;
/** How long to wait for the gateway's `auth.renewed` / `auth.renew_failed` after
 *  sending `auth.renew`. A gateway that predates those frames never answers, so
 *  this only releases the in-flight guard — it never closes the socket. */
const RENEW_ACK_TIMEOUT_MS = 10_000;
/** A token already in hand (e.g. refreshed by the app's own proactive timer) is
 *  only worth sending if it outlives this margin. */
const RENEW_MIN_VALIDITY_SEC = 30;
/** After a refused renewal the client retries once with a freshly refreshed
 *  token, then gives up and reconnects. */
const RENEW_MAX_ATTEMPTS = 2;
const ACK_MAX_BATCH = 32;
/** How many times a failed catch-up is retried on the same socket before the
 *  socket is closed and the ordinary reconnect (backoff + REST resync) takes
 *  over. Two retries at the gateway's ≥10 s hello spacing still end well inside
 *  STABLE_AFTER_MS, so the reconnect backoff keeps growing through a long outage. */
const REPLAY_MAX_RETRIES = 2;
/** Bounds on the wait the gateway suggests (`retryAfterMs`), whatever it says. */
const REPLAY_RETRY_MIN_MS = 1_000;
const REPLAY_RETRY_MAX_MS = 60_000;
/** Used when a retryable failure carries no hint, and for the one retry after the
 *  gateway rejected our cursor: it must clear the gateway's minimum hello spacing. */
const REPLAY_RETRY_DEFAULT_MS = 11_000;
/** The close reason the gateway gives a socket whose holder's role, standing or
 *  ownership changed after the token was minted (hub.CloseUserBelow, and the
 *  ping-tick backstop in writeloop.go), always with code 1008. The token in
 *  hand is still inside its `exp`, but the gateway will refuse it at the next
 *  handshake — only a refresh produces one it will accept. */
const CLOSE_REASON_AUTHZ_CHANGED = "authorization changed";

export class WsClient {
  private ws?: WebSocket;
  private readonly handlers = new Set<Handler>();
  private readonly statusHandlers = new Set<StatusHandler>();
  private readonly controlHandlers = new Set<ControlHandler>();
  private readonly seen = new Set<string>();
  private seenOrder: string[] = [];
  private attempt = 0;
  /** Resets `attempt` once the current socket has proven stable (STABLE_AFTER_MS). */
  private stableTimer?: ReturnType<typeof setTimeout>;
  private pingTimer?: ReturnType<typeof setInterval>;
  /** Dead-man's switch armed on every ping, cleared on the matching pong — see
   *  PONG_TIMEOUT_MS. */
  private pongTimer?: ReturnType<typeof setTimeout>;
  /** Handle for the pending backoff timer armed by scheduleReconnect(), so
   *  close() can cancel it — see hasLiveSocket()'s comment for why a lost
   *  handle is dangerous even with that cancellation in place. */
  private reconnectTimer?: ReturnType<typeof setTimeout>;
  private stopped = false;
  private generation = 0;
  private openingGeneration?: number;
  /** ackBuf: bucketed by (threadId ?? conversationId) so a single composer
   *  catching up on a backlog flushes one frame per bucket per ACK_FLUSH_MS. */
  private readonly ackBuf = new Map<string, Set<string>>();
  private ackFlushTimer?: ReturnType<typeof setTimeout>;
  /**
   * True from the moment `hello` is sent until the gateway's `replay.done`.
   * Everything delivered in that window is catch-up, not news.
   */
  private replaying = false;
  /**
   * Dead-man's switch on the above. `replay.done` is a newer frame than some
   * gateways send, and a lost marker would otherwise leave this client silently
   * suppressing every toast for the life of the connection — a far worse
   * failure than the storm it was added to prevent. The burst arrives inside
   * one connect round-trip, so anything still waiting after this is not coming.
   */
  private replayTimer?: ReturnType<typeof setTimeout>;
  /** Failed catch-ups retried on the current socket, and the pending retry. */
  private replayRetries = 0;
  private replayRetryTimer?: ReturnType<typeof setTimeout>;
  /** The gateway refused our cursor, so neither it nor the host's hint is sent again. */
  private cursorRejected = false;
  /** The cursor the current catch-up was first requested with. A retry reuses it:
   *  live events keep arriving (and raising `highWaterMs`) while a replay is
   *  failing, and a retry that asked "since the newest thing I have" would skip
   *  everything the failed replay should have delivered. */
  private replayCursor?: number;
  private replayCursorSet = false;
  /** A catch-up failed on the current socket. Such a socket is not "stable", however
   *  long it stays up, or a slow outage would reset the backoff every cycle. */
  private replayFailedOnSocket = false;
  /** A catch-up has failed and has not yet succeeded on ANY socket. Holds the cursor
   *  it was first requested with, so a reconnect (the give-up path) asks for the same
   *  range instead of "since the newest live event", which would skip it. */
  private owedCatchup?: { cursor: number | undefined };
  /**
   * Highest `occurredAt` (epoch ms) seen on this client, which is the score the
   * gateway's replay ZSET is keyed by. Sent as the next `hello`'s cursor so a
   * reconnect within a session asks only for what it missed instead of pulling
   * the same 200 events again. Deliberately in memory: it is an optimisation,
   * and a fresh process legitimately wants the full catch-up.
   */
  private highWaterMs = 0;
  /** The access token that authenticated the current socket (handshake, or the
   *  last accepted `auth.renew`). Used to tell a genuinely newer token from the
   *  one the gateway already holds. */
  private authToken = "";
  /** The next dial must use a freshly refreshed token even though the one in hand
   *  is inside its `exp` — see CLOSE_REASON_AUTHZ_CHANGED and noteClose(). */
  private refreshBeforeDial = false;
  /** The one refresh a run of failed handshakes is allowed has been spent. Cleared
   *  when a socket opens, so a gateway that is simply down costs one refresh per
   *  outage, not one per backoff step. */
  private handshakeRefreshSpent = false;
  /** The renewal in flight, if any. One per socket: nudges that arrive while it
   *  is pending are ignored, so a repeated request or a racing timer can never
   *  start a second refresh. */
  private renewal?: { ws: WebSocket; attempt: number; sentToken?: string; ackTimer?: ReturnType<typeof setTimeout> };

  constructor(private readonly opts: WsClientOptions) {}

  on(handler: Handler): () => void {
    this.handlers.add(handler);
    return () => this.handlers.delete(handler);
  }

  onStatus(handler: StatusHandler): () => void {
    this.statusHandlers.add(handler);
    return () => this.statusHandlers.delete(handler);
  }

  /** Subscribe to inbound CONTROL frames — the rtc.* WebRTC signaling channel
   *  (rtc.offer/answer/ice/cancel + peer.unreachable/rate_limited). These never
   *  pass through the ServerEvent dedup/outbox path. Returns an unsubscribe fn. */
  onControl(handler: ControlHandler): () => void {
    this.controlHandlers.add(handler);
    return () => this.controlHandlers.delete(handler);
  }

  /** Send a client frame (rtc.* signaling). Best-effort: dropped if not open. */
  sendFrame(frame: ClientFrame): void {
    this.sendIfOpen(this.ws, JSON.stringify(frame));
  }

  /** Subscribe to a single event type; returns an unsubscribe fn. */
  subscribe(
    type: ServerEvent["type"],
    handler: (e: ServerEvent, meta: WsEventMeta) => void,
  ): () => void {
    const wrapped: Handler = (e, meta) => {
      if (e.type === type) handler(e, meta);
    };
    return this.on(wrapped);
  }

  async connect(): Promise<void> {
    this.stopped = false;
    // Idempotent: if a socket is already OPEN or CONNECTING, don't spin up a
    // second one. The Electron ws-process forwards the access token on EVERY
    // session change (login, silent refresh, focus) and each forward calls
    // connect() — without this guard that orphans the live socket and creates a
    // new one each time, churning the connection until event delivery stalls
    // (the "messages stop arriving live until I restart" bug). A genuine
    // reconnect still runs via onclose → scheduleReconnect → open(), which picks
    // up the freshest token. readyState: 0=CONNECTING, 1=OPEN.
    const generation = this.generation;
    if (this.hasLiveSocket() || this.openingGeneration === generation) return;
    // This dial supersedes any reconnect wait already armed (a host forwarding a
    // fresh token after a drop is how a client recovers promptly). Cancelling it
    // keeps exactly one chain alive: if this attempt fails, its own onclose arms
    // the next wait; if it succeeds, nothing is left pending to fire later.
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = undefined;
    }
    await this.open(generation);
  }

  close(): void {
    this.stopped = true;
    this.generation += 1;
    if (this.pingTimer) clearInterval(this.pingTimer);
    if (this.pongTimer) clearTimeout(this.pongTimer);
    if (this.replayTimer) clearTimeout(this.replayTimer);
    this.clearReplayRetry();
    if (this.reconnectTimer) clearTimeout(this.reconnectTimer);
    this.reconnectTimer = undefined;
    if (this.stableTimer) clearTimeout(this.stableTimer);
    this.stableTimer = undefined;
    if (this.ackFlushTimer) clearTimeout(this.ackFlushTimer);
    this.clearRenewal();
    // Best-effort drain: ack any buffered messageIds before the socket goes.
    this.flushAcks();
    const socket = this.ws;
    this.ws = undefined;
    this.setStatus("closed");
    if (socket && socket.readyState < 2) socket.close();
  }

  /** readyState: 0=CONNECTING, 1=OPEN — see connect()'s comment for why a
   *  second socket in either state must never be dialed on top of it. Shared
   *  by connect() and the reconnect timer (scheduleReconnect) so both paths
   *  that can call open() agree on the same idempotency check. */
  private hasLiveSocket(): boolean {
    const rs = this.ws?.readyState;
    return rs === 0 || rs === 1;
  }

  private setStatus(s: WsStatus) {
    for (const h of this.statusHandlers) {
      try {
        h(s);
      } catch (err) {
        logger.error("[ws] status handler threw", s, err);
      }
    }
  }

  private async open(generation = this.generation): Promise<void> {
    if (this.stopped || generation !== this.generation || this.openingGeneration === generation) return;
    this.openingGeneration = generation;
    try {
      await this.openSocket(generation);
    } finally {
      if (this.openingGeneration === generation) this.openingGeneration = undefined;
    }
  }

  private async openSocket(generation: number): Promise<void> {
    if (this.stopped || generation !== this.generation) return;
    // A terminal session cannot be revived by dialing again: the gateway will
    // reject every handshake, so park rather than reconnect. Without this the
    // onclose → scheduleReconnect → open() cycle re-dials at the capped backoff
    // FOREVER with an empty token — 91 `?token=` rejections in 15 minutes on
    // prod, all logged by ws-gateway as "empty token". Both hosts re-enter
    // through connect() once a session exists again (web: the orgId-keyed effect
    // in queryBridge; Electron: the ws-process "token" message), and a fresh
    // login clears the flag, so parking here is not a dead end.
    if (this.opts.isDead?.()) {
      this.setStatus("closed");
      return;
    }
    this.setStatus("connecting");
    let token = await this.opts.getToken();
    // A close() can land while the getToken() await above was in flight (e.g.
    // queryBridge's orgId-keyed effect calling close() then connect() again on
    // an orgId change — see packages/app/src/lib/queryBridge.tsx). Without this
    // check, this now-orphaned open() call would fall straight through to
    // constructing and assigning a socket that close() already told to stop —
    // nothing could ever close it again. No WebSocket has been constructed yet
    // at this point, so returning here is enough; no teardown needed.
    if (this.stopped || generation !== this.generation) return;
    // The gateway authenticates the token at the WS HANDSHAKE and rejects an
    // expired one (401). The access token lives ~15 min; an already-open socket
    // survives expiry, but a RECONNECT after expiry (sleep/network blip/app
    // restart) would reuse the stale token and loop the handshake forever —
    // realtime messaging silently dies. So refresh up-front whenever the token
    // is missing or (near-)expired. refreshToken is single-flight in the caller,
    // so this can't double-spend the rotating refresh token.
    //
    // `exp` is not the only way a token goes bad: a revoked session or a role /
    // standing change makes the gateway refuse a token that is still inside its
    // lifetime (`stale_authorization`). noteClose() flags those, and `forced`
    // refreshes once for them instead of redialling the same refused token at
    // every backoff step until some unrelated REST 401 happens to refresh it.
    const forced = this.refreshBeforeDial;
    this.refreshBeforeDial = false;
    if (this.opts.refreshToken && (forced || isExpiredJwt(token))) {
      this.setStatus("reauth");
      try {
        const fresh = await this.opts.refreshToken();
        if (fresh) token = fresh;
      } catch {
        // Refresh failed (e.g. dead refresh cookie) — attempt with what we have;
        // the rejected handshake reschedules a reconnect.
      }
      if (this.stopped || generation !== this.generation) return;
    }
    // The refresh above is what LEARNS the session is terminal (it reads the
    // 'reused'/'expired'/'deactivated' code off the 401), so re-check after it
    // rather than only on entry.
    if (this.opts.isDead?.()) {
      this.setStatus("closed");
      return;
    }
    // An empty token can never pass the handshake, so don't spend one on it.
    // This is the non-terminal case — the session just isn't loaded yet — so a
    // reconnect is still scheduled, but it costs a timer instead of a rejected
    // connection to the gateway.
    if (!token) {
      this.setStatus("closed");
      this.scheduleReconnect();
      return;
    }
    const Impl = this.opts.WebSocketImpl ?? (globalThis as any).WebSocket;
    this.authToken = token;
    const url = `${this.opts.url}?token=${encodeURIComponent(token)}`;
    const ws = new Impl(url);
    this.ws = ws;

    // See CONNECT_TIMEOUT_MS: force a still-CONNECTING socket closed so the
    // ordinary onclose -> scheduleReconnect() path takes over, exactly as it
    // already does for an actively-refused connection.
    const connectTimer = setTimeout(() => {
      if (ws.readyState === 0) ws.close();
    }, CONNECT_TIMEOUT_MS);

    let opened = false;
    ws.onopen = () => {
      clearTimeout(connectTimer);
      if (this.ws !== ws || this.stopped || generation !== this.generation) {
        if (ws.readyState < 2) ws.close();
        return;
      }
      opened = true;
      this.handshakeRefreshSpent = false;
      // Not `attempt = 0` yet: the backoff only resets once this socket has
      // survived STABLE_AFTER_MS (see there).
      if (this.stableTimer) clearTimeout(this.stableTimer);
      this.stableTimer = setTimeout(() => {
        this.stableTimer = undefined;
        if (this.ws === ws && !this.stopped && !this.replayFailedOnSocket) this.attempt = 0;
      }, STABLE_AFTER_MS);
      this.setStatus("open");
      this.replayRetries = 0;
      this.replayFailedOnSocket = false;
      this.replayCursorSet = false;
      this.sendHello(ws);
      this.flushAcks();
      this.startPing(ws);
    };

    ws.onmessage = (ev: MessageEvent) => {
      if (this.ws === ws && generation === this.generation) void this.handleMessage(ev.data, ws);
    };

    ws.onclose = (ev?: { reason?: string }) => {
      clearTimeout(connectTimer);
      // A socket close()/connect() already replaced (an org switch) finishes
      // closing LATER. Acting on it would report "closed" while the new socket is
      // up, stop that socket's heartbeat, and queue a reconnect.
      if (this.ws !== ws) return;
      this.noteClose(opened, ev?.reason);
      this.ws = undefined;
      this.clearRenewal();
      if (this.stableTimer) clearTimeout(this.stableTimer);
      this.stableTimer = undefined;
      this.endReplay();
      this.clearReplayRetry();
      this.setStatus("closed");
      if (this.pingTimer) clearInterval(this.pingTimer);
      if (this.pongTimer) clearTimeout(this.pongTimer);
      this.scheduleReconnect();
    };

    ws.onerror = () => {
      // onclose follows; reconnect handled there.
    };
  }

  /**
   * Decide, from how a socket ended, whether the next dial needs a fresh token.
   *
   *  - The gateway closed an OPEN socket as "authorization changed": certain, so
   *    refresh before redialling (the old token would be refused at the handshake).
   *  - A socket that never opened: the browser hides the handshake's HTTP status,
   *    so a 401 for a stale token is indistinguishable from an outage. Spend ONE
   *    refresh per run of failed handshakes on the chance that it is the former;
   *    the allowance returns when a socket opens.
   *
   * Never refreshes in a loop: refreshToken is single-flight and circuit-broken by
   * the host, and a refresh that cannot help falls back to the existing token.
   */
  private noteClose(opened: boolean, reason: string | undefined) {
    if (opened && reason === CLOSE_REASON_AUTHZ_CHANGED) {
      this.refreshBeforeDial = true;
    } else if (!opened && !this.handshakeRefreshSpent) {
      this.refreshBeforeDial = true;
      this.handshakeRefreshSpent = true;
    }
  }

  /** Ask for the catch-up burst. Prefer our own high-water mark over the host's
   *  initial hint: within a session it is always the more advanced of the two. */
  private sendHello(ws: WebSocket) {
    if (!this.replayCursorSet) {
      this.replayCursor = this.owedCatchup
        ? this.owedCatchup.cursor
        : this.highWaterMs || (this.cursorRejected ? undefined : this.opts.lastSeenSeq?.());
      this.replayCursorSet = true;
    }
    const lastSeenSeq = this.replayCursor;
    this.startReplay();
    this.sendIfOpen(ws, JSON.stringify({ type: "hello", lastSeenSeq, caps: ["replay.failed"] }));
  }

  private clearReplayRetry() {
    if (this.replayRetryTimer) clearTimeout(this.replayRetryTimer);
    this.replayRetryTimer = undefined;
  }

  /**
   * The gateway said the catch-up did not complete. Nothing from that attempt
   * was delivered, so the cursor is where it was and asking again cannot skip or
   * (past the eventId dedup) duplicate anything.
   *
   * Bounded on purpose: a transient failure is retried on this socket after the
   * gateway's suggested wait, at most REPLAY_MAX_RETRIES times; after that — or
   * for a failure a retry cannot fix — the socket is closed, which hands the
   * problem to the reconnect path that already exists: backoff, a fresh hello from
   * the same cursor, and the REST resync of every pushed query on reopen. That
   * resync is what covers anything the outbox could not give us.
   */
  private onReplayFailed(ws: WebSocket, f: { reason: string; retryable?: boolean; retryAfterMs?: number }) {
    this.endReplay();
    this.replayFailedOnSocket = true;
    if (!this.owedCatchup) this.owedCatchup = { cursor: this.replayCursor };
    logger.warn("[ws] replay failed", { reason: f.reason, attempt: this.replayRetries });
    // The credentials had lapsed when the hello ran. The gateway will close the
    // socket on its next tick unless a renewal lands first — and a renewed socket
    // would then live on with no catch-up at all. Reconnect with a fresh token
    // instead; the new hello replays from the same cursor.
    if (f.reason === "auth") {
      this.giveUpReplay(ws);
      return;
    }

    let waitMs = f.retryAfterMs ?? REPLAY_RETRY_DEFAULT_MS;
    if (f.reason === "bad_request") {
      // The cursor is the problem. Drop it (and the host's hint) and ask once for a
      // fresh catch-up; if that fails too the retry budget below closes the socket.
      this.highWaterMs = 0;
      this.cursorRejected = true;
      this.replayCursor = undefined;
      this.owedCatchup = { cursor: undefined };
      waitMs = REPLAY_RETRY_DEFAULT_MS;
    } else if (f.retryable === false) {
      this.giveUpReplay(ws);
      return;
    }
    if (this.replayRetries >= REPLAY_MAX_RETRIES) {
      this.giveUpReplay(ws);
      return;
    }
    this.replayRetries += 1;
    const delay = Math.min(REPLAY_RETRY_MAX_MS, Math.max(REPLAY_RETRY_MIN_MS, waitMs)) + Math.random() * 500;
    this.clearReplayRetry();
    this.replayRetryTimer = setTimeout(() => {
      this.replayRetryTimer = undefined;
      if (this.ws !== ws || this.stopped) return;
      this.sendHello(ws);
    }, delay);
  }

  private giveUpReplay(ws: WebSocket) {
    this.clearReplayRetry();
    logger.warn("[ws] replay could not be completed; reconnecting so the REST resync covers the gap");
    if (this.ws === ws && ws.readyState === 1) ws.close();
  }

  /** Enter catch-up mode, armed with the dead-man's switch. */
  private startReplay() {
    this.replaying = true;
    if (this.replayTimer) clearTimeout(this.replayTimer);
    this.replayTimer = setTimeout(() => this.endReplay(), REPLAY_GRACE_MS);
  }

  private endReplay() {
    this.replaying = false;
    if (this.replayTimer) {
      clearTimeout(this.replayTimer);
      this.replayTimer = undefined;
    }
  }

  private startPing(ws: WebSocket) {
    if (this.pingTimer) clearInterval(this.pingTimer);
    this.pingTimer = setInterval(() => {
      if (this.ws !== ws || !this.sendIfOpen(ws, JSON.stringify({ type: "ping" }))) return;
      this.armPongTimeout(ws);
    }, PING_INTERVAL_MS);
  }

  /** Arms the zombie-connection dead-man's switch for one ping. If no pong
   *  clears it within PONG_TIMEOUT_MS, the socket is forced closed — the
   *  ordinary onclose -> scheduleReconnect() path then recovers it exactly as
   *  it would for any other disconnect. */
  private armPongTimeout(ws: WebSocket) {
    if (this.pongTimer) clearTimeout(this.pongTimer);
    this.pongTimer = setTimeout(() => {
      if (this.ws === ws && ws.readyState === 1) ws.close();
    }, PONG_TIMEOUT_MS);
  }

  private async handleMessage(raw: unknown, ws: WebSocket) {
    let parsed: unknown;
    try {
      parsed = JSON.parse(typeof raw === "string" ? raw : String(raw));
    } catch {
      return;
    }

    // The heartbeat reply. Handled ahead of the typed unions below because
    // "pong" — like the "ping" this answers — is a raw wire-level frame, not
    // part of the ClientFrame/ControlFrame/ServerEvent contract.
    if ((parsed as { type?: unknown } | null)?.type === "pong") {
      if (this.pongTimer) {
        clearTimeout(this.pongTimer);
        this.pongTimer = undefined;
      }
      return;
    }

    // Control frames first.
    const control = ControlFrame.safeParse(parsed);
    if (control.success) {
      // Token lifecycle frames belong to this client alone: nothing else listens
      // for them, so they are handled here and not fanned out.
      if (control.data.type === "token.refresh.required") {
        void this.onRenewalRequested(ws);
        return;
      }
      if (control.data.type === "auth.renewed") {
        this.onRenewalAccepted(ws);
        return;
      }
      if (control.data.type === "auth.renew_failed") {
        void this.onRenewalRefused(ws, control.data.reason);
        return;
      }
      // Catch-up is over; everything from here is genuinely new.
      if (control.data.type === "replay.failed") {
        this.onReplayFailed(ws, control.data);
        for (const h of this.controlHandlers) {
          try {
            h(control.data);
          } catch (err) {
            logger.error("[ws] control handler threw", control.data.type, err);
          }
        }
        return;
      }
      if (control.data.type === "replay.done") {
        this.endReplay();
        this.replayRetries = 0;
        this.replayCursorSet = false;
        this.owedCatchup = undefined;
        this.clearReplayRetry();
        if (this.replayFailedOnSocket) {
          // The catch-up recovered. If the socket has already outlived the stability
          // window it is stable now; otherwise the pending stability timer will say so.
          this.replayFailedOnSocket = false;
          if (!this.stableTimer) this.attempt = 0;
        }
        // The gateway capped the backlog since our cursor (see
        // store.Replay/onHello server-side) — this burst was not the full
        // set of what we missed. Logged here unconditionally so the gap is
        // never silent even if nothing downstream happens to be subscribed
        // via onControl; subscribers also receive `truncated` on the frame
        // itself and may choose to trigger a REST catch-up.
        if (control.data.truncated) {
          logger.warn("[ws] replay truncated: reconnect backlog exceeded the replay cap; some events may only be recoverable via REST catch-up");
        }
      }
      // Fan out rtc.* signaling (and other control frames) to the WebRTC layer.
      for (const h of this.controlHandlers) {
        try {
          h(control.data);
        } catch (err) {
          logger.error("[ws] control handler threw", control.data.type, err);
        }
      }
      return;
    }

    const result = ServerEvent.safeParse(parsed);
    if (!result.success) {
      // Neither a control frame nor a valid ServerEvent. This should not happen
      // in production — if it does, a producer/contract drift is silently eating
      // a live update, so surface it loudly instead of dropping in silence.
      logger.warn("[ws] dropped unrecognized frame", {
        type: (parsed as { type?: unknown })?.type,
        issueCount: result.error.issues.length,
        firstIssue: result.error.issues[0]
          ? { path: result.error.issues[0].path, code: result.error.issues[0].code }
          : undefined,
      });
      return;
    }
    const e = result.data;

    // Dedup on eventId.
    if (this.seen.has(e.eventId)) return;
    this.seen.add(e.eventId);
    this.seenOrder.push(e.eventId);
    if (this.seenOrder.length > DEDUP_LRU) {
      const evicted = this.seenOrder.shift();
      if (evicted) this.seen.delete(evicted);
    }

    // Phase 5: queue a delivery ack for MessageCreated events not authored by
    // me. Only message.created ever reaches this branch, so delivered/read/
    // dismissed events can never echo back through this path.
    if (e.type === "message.created") {
      this.queueAck(e.threadId ?? e.conversationId, e.messageId);
    }

    // Advance the replay cursor. The gateway scores its outbox by occurredAt in
    // epoch-ms, so this is exactly the value its `lastSeenSeq` compares against.
    const at = Date.parse(e.occurredAt);
    if (Number.isFinite(at) && at > this.highWaterMs) this.highWaterMs = at;

    const meta: WsEventMeta = { replayed: this.replaying };
    // The eventId is already recorded as seen, so a handler that throws must
    // not stop delivery to the remaining subscribers (nothing would retry it).
    for (const h of this.handlers) {
      try {
        h(e, meta);
      } catch (err) {
        logger.error("[ws] event handler threw", e.type, err);
      }
    }
  }

  // ── Token renewal ──────────────────────────────────────────────────────────
  //
  // The gateway closes a socket the moment its access token expires. It asks for
  // a replacement shortly before (`token.refresh.required`); we answer with
  // `auth.renew` on the SAME socket, so a renewal costs no reconnect, no presence
  // flap, no replay and no REST resync. This is the only renewal path — there is
  // deliberately no client-side timer competing with it.

  private clearRenewal() {
    if (this.renewal?.ackTimer) clearTimeout(this.renewal.ackTimer);
    this.renewal = undefined;
  }

  /** True while `ws` is still the live socket this renewal was started for. */
  private isCurrent(ws: WebSocket): boolean {
    return !this.stopped && this.ws === ws && ws.readyState === 1;
  }

  private async onRenewalRequested(ws: WebSocket) {
    if (!this.opts.refreshToken) return;
    // Single flight per socket: a repeated request while one is pending (the
    // gateway reminds a bounded number of times) must not start another refresh.
    if (this.renewal?.ws === ws) return;
    this.renewal = { ws, attempt: 0 };
    await this.sendRenewal(ws, false);
  }

  /** Obtains a token and sends it. `forceRefresh` skips the token already in hand
   *  — used for the retry after the gateway refused the first one. */
  private async sendRenewal(ws: WebSocket, forceRefresh: boolean) {
    const state = this.renewal;
    if (!state || state.ws !== ws) return;
    let token: string | undefined;
    try {
      token = forceRefresh ? undefined : await this.newerTokenInHand();
      if (!token) token = (await this.opts.refreshToken!()) || undefined;
    } catch {
      token = undefined;
    }
    // The socket may have closed, been replaced, or been superseded while the
    // refresh was in flight.
    if (this.renewal !== state || !this.isCurrent(ws)) return;
    if (!token) {
      // Could not get credentials. A terminal session cannot be revived, so park
      // exactly as a handshake would; otherwise leave the socket be — the gateway
      // repeats the request a few times and then closes at expiry, which lands in
      // the ordinary reconnect path.
      this.clearRenewal();
      if (this.opts.isDead?.() && ws.readyState < 2) ws.close();
      return;
    }
    state.sentToken = token;
    if (!this.sendIfOpen(ws, JSON.stringify({ type: "auth.renew", token }))) {
      this.clearRenewal();
      return;
    }
    if (state.ackTimer) clearTimeout(state.ackTimer);
    state.ackTimer = setTimeout(() => {
      // No answer: an older gateway that never confirms. Release the guard so a
      // later request can try again; the socket is untouched either way.
      if (this.renewal === state) this.clearRenewal();
    }, RENEW_ACK_TIMEOUT_MS);
  }

  /** A token other than the one the gateway holds, with real life left in it —
   *  typically one the app's own proactive refresh already obtained. Reusing it
   *  avoids rotating the refresh token a second time for the same expiry. */
  private async newerTokenInHand(): Promise<string | undefined> {
    const t = await this.opts.getToken();
    if (!t || t === this.authToken) return undefined;
    if (isExpiredJwt(t, RENEW_MIN_VALIDITY_SEC)) return undefined;
    const have = decodeJwtPayload<{ exp?: number }>(t)?.exp;
    const held = decodeJwtPayload<{ exp?: number }>(this.authToken)?.exp;
    if (typeof have === "number" && typeof held === "number" && have <= held) return undefined;
    return t;
  }

  private onRenewalAccepted(ws: WebSocket) {
    const state = this.renewal;
    if (!state || state.ws !== ws) return;
    if (state.sentToken) this.authToken = state.sentToken;
    this.clearRenewal();
  }

  private async onRenewalRefused(ws: WebSocket, reason: string) {
    const state = this.renewal;
    if (!state || state.ws !== ws) return;
    if (state.ackTimer) clearTimeout(state.ackTimer);
    state.ackTimer = undefined;
    state.attempt += 1;
    // Identity/session mismatches are final (the gateway is closing the socket
    // anyway), and a second refusal means the credentials we can obtain are not
    // acceptable. Either way: stop, and let the ordinary reconnect authenticate
    // from scratch — which also learns of a dead session. Bounded: no loop.
    const terminal = reason === "identity_mismatch" || reason === "session_mismatch";
    if (terminal || state.attempt >= RENEW_MAX_ATTEMPTS) {
      this.clearRenewal();
      if (ws.readyState < 2) ws.close();
      return;
    }
    await this.sendRenewal(ws, true);
  }

  /** Bucket a messageId for a 500ms-deferred batched ack frame. */
  private queueAck(bucket: string, messageId: string) {
    let s = this.ackBuf.get(bucket);
    if (!s) {
      s = new Set();
      this.ackBuf.set(bucket, s);
    }
    s.add(messageId);
    // Drain proactively if a single bucket grows past the gateway cap.
    if (s.size >= ACK_MAX_BATCH) {
      this.flushAcks();
      return;
    }
    if (!this.ackFlushTimer) {
      this.ackFlushTimer = setTimeout(() => this.flushAcks(), ACK_FLUSH_MS);
    }
  }

  private flushAcks() {
    if (this.ackFlushTimer) {
      clearTimeout(this.ackFlushTimer);
      this.ackFlushTimer = undefined;
    }
    const ws = this.ws;
    if (!ws || ws.readyState !== 1 || this.ackBuf.size === 0) return;
    for (const [bucket, ids] of this.ackBuf) {
      if (ids.size === 0) continue;
      if (this.sendIfOpen(ws, JSON.stringify({ type: "message.ack", messageIds: [...ids] }))) {
        this.ackBuf.delete(bucket);
      }
    }
  }

  private sendIfOpen(ws: WebSocket | undefined, data: string): boolean {
    if (!ws || ws !== this.ws || ws.readyState !== 1) return false;
    try {
      ws.send(data);
      return true;
    } catch {
      return false;
    }
  }

  private scheduleReconnect() {
    // `stopped` covers a deliberate close(); isDead covers a session the server
    // has terminated. Both mean "do not re-arm the timer" — open() also checks,
    // but stopping here keeps a dead client from holding a pending timeout.
    if (this.stopped || this.opts.isDead?.()) return;
    this.attempt += 1;
    // Clear rather than leak: a timer already pending here (shouldn't happen
    // in practice — see class field comment) would otherwise dodge close()'s
    // cancellation entirely.
    if (this.reconnectTimer) clearTimeout(this.reconnectTimer);
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = undefined;
      // A close()/connect() cycle (sign-out/sign-in on the same long-lived
      // client, or any other direct connect() call) may already have dialed a
      // fresh socket while this timer sat waiting — close() cancels a timer it
      // knows about, but calling open() unconditionally here would still race
      // a connect() that ran without going through close() first. Guard the
      // same way connect() does so a stale timer can never orphan a live
      // socket with a second one.
      if (this.hasLiveSocket()) return;
      void this.open();
    }, reconnectDelayMs(this.attempt));
  }
}

/**
 * How long to wait before reconnect attempt number `attempt` (1 = first retry).
 *
 * "Equal jitter": half the exponential step is fixed and half is random, so the
 * wait is always at least half the step (a failing gateway is never hit sooner
 * than that) yet clients that dropped together spread across the other half
 * instead of arriving in a 30% band after the same instant. The step doubles
 * from BASE_BACKOFF_MS and is capped at MAX_BACKOFF_MS, so the wait never
 * exceeds MAX_BACKOFF_MS.
 */
export function reconnectDelayMs(attempt: number, random: () => number = Math.random): number {
  const step = Math.min(MAX_BACKOFF_MS, BASE_BACKOFF_MS * 2 ** Math.max(0, attempt - 1));
  return step / 2 + random() * (step / 2);
}

/**
 * Best-effort check that a JWT is missing or within `skewSec` of expiry, so the
 * WS can refresh BEFORE the gateway rejects it at the handshake. A token we
 * can't parse (not a JWT / no exp) is treated as NOT-expired — let the server be
 * the authority — but an absent token forces a refresh.
 */
function isExpiredJwt(token: string | undefined, skewSec = 15): boolean {
  if (!token) return true;
  const claims = decodeJwtPayload<{ exp?: number }>(token);
  if (!claims || typeof claims.exp !== "number") return false;
  return claims.exp * 1000 <= Date.now() + skewSec * 1000;
}
