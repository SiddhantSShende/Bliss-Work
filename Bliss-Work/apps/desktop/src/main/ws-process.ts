/**
 * utilityProcess: the SINGLE WebSocket + task REST client. Runs independently of
 * any window so realtime task updates keep flowing (and sticky widgets stay
 * live) even when the main window is closed or minimized.
 *
 * Protocol with the main process (via parentPort):
 *   in : {type:'config', ...baseUrls}, {type:'token', token}, {type:'intent', taskId, action}
 *   out: {type:'event', event}, {type:'sticky', tasks}, {type:'need-token'}
 */
import { DesktopWebSocket } from "./ws-origin";
import { ApiClient, type ServerEvent, type ClientFrame, type WsEventMeta, type WsStatus, WsClient } from "@taskboard/shared";
import type { Endpoints } from "../shared/endpoints";
import { buildApiConfig } from "./ws-api-config";
import { shouldRefreshSticky } from "./sticky-refresh";
import { createTokenBridge } from "./token-bridge";
import { createStickySync } from "./sticky-sync";
import { createStickyChatRelay } from "./sticky-chat-relay";
import { handleCommentsRequest } from "./comments-proxy";

const parent = (process as unknown as { parentPort: NodeJS.EventEmitter & { postMessage: (m: unknown) => void } }).parentPort;

const ENDPOINTS_FIELDS = [
  "authBase",
  "taskBase",
  "notificationBase",
  "messagingBase",
  "telemetryBase",
  "stickyBase",
  "integrationsBase",
  "wsUrl",
] as const;

/** Runtime guard for the "config" message — main always sends a fully-formed
 *  Endpoints object, but this is a process boundary, so shape is checked
 *  rather than trusted. */
function isEndpointsPayload(v: Record<string, unknown>): boolean {
  return ENDPOINTS_FIELDS.every((k) => typeof v[k] === "string" && v[k]);
}

function isTaskAction(v: unknown): v is "acknowledge" | "complete" | "ignore" | "leave" {
  return v === "acknowledge" || v === "complete" || v === "ignore" || v === "leave";
}

let token: string | null = null;
let api: ApiClient | null = null;
let ws: WsClient | null = null;
let wsStatus: WsStatus = "closed";

function send(msg: unknown) {
  parent.postMessage(msg);
}

const tokenBridge = createTokenBridge(send);
const stickySync = createStickySync({ send, getApi: () => api, getToken: () => token });
const stickyChatRelay = createStickyChatRelay(send);

function build(cfg: Endpoints) {
  api = new ApiClient(
    buildApiConfig(cfg, {
      getToken: () => token,
      // On a 401 (expired token), ask main for a fresh one — same path the WS uses
      // (need-token → renderer refreshes via single-flight refreshSession → forwards
      // the new token back here). Lets sticky-button actions self-heal instead of
      // silently failing once the token ages out.
      refreshToken: async () => (await tokenBridge.request()) || null,
    }),
  );
  ws = new WsClient({
    url: cfg.wsUrl,
    getToken: () => token ?? "",
    refreshToken: tokenBridge.request,
    // Node's ws sends no Origin and the gateway rejects that — see ws-origin.ts.
    WebSocketImpl: DesktopWebSocket as unknown as typeof WebSocket,
  });
  ws.on(onEvent);
  // Sole observability into this process's independent WS connection — without
  // it, a connection stuck in "connecting" (see WsClient's CONNECT_TIMEOUT_MS)
  // or repeatedly bouncing looks identical to "nothing has happened yet," both
  // on screen and in this log. No payload/token here — status only.
  ws.onStatus((s) => {
    wsStatus = s;
    console.log("[ws] status:", s);
    send({ type: "status", status: s });
  });
  // Phase 10: relay inbound rtc.* signaling to main → renderer's WebRTC layer.
  ws.onControl((f) => send({ type: "rtc-frame", frame: f }));
}

function onEvent(e: ServerEvent, meta: WsEventMeta) {
  // `replayed` rides along to the renderer, which is where the toasts and the
  // sticky auto-pin live. Without it every launch re-announces the connect-time
  // catch-up burst — up to 200 events — as if it had all just happened.
  send({ type: "event", event: e, replayed: meta.replayed });
  if (shouldRefreshSticky(e.type)) void stickySync.refreshSticky();
  stickyChatRelay.forwardIfSubscribed(e);
}

parent.on("message", async (raw: unknown) => {
  const m = ((raw as { data?: Record<string, unknown> }).data ?? raw) as Record<string, unknown>;
  switch (m.type) {
    case "config": {
      if (!isEndpointsPayload(m)) {
        console.error("[ws] config ignored — invalid payload");
        break;
      }
      build(m as unknown as Endpoints);
      break;
    }
    case "rtc-send": {
      // Phase 10: outbound WebRTC signaling frame from the renderer. Only
      // forward a well-formed frame ({ type: string, ... }) — mirrors the
      // same check index.ts's "rtc:send" IPC handler already does before
      // posting here; kept here too since this is a process boundary.
      const frame = m.frame;
      if (!frame || typeof frame !== "object" || typeof (frame as { type?: unknown }).type !== "string") break;
      ws?.sendFrame(frame as ClientFrame);
      break;
    }
    case "token": {
      token = typeof m.token === "string" ? m.token : null;
      tokenBridge.resolveAll(token ?? "");
      if (token) {
        await ws?.connect();
        // The renderer may have subscribed after the socket was already open
        // (for example, after the main window was recreated). Send a snapshot
        // so subsequent close/open transitions are recognized as reconnects.
        send({ type: "status", status: wsStatus });
        await stickySync.refreshSticky();
        break;
      }
      // No token means SIGNED OUT, and this socket is what the gateway counts
      // as presence. Leaving it open — which is what happened before, because
      // this process is deliberately independent of the window — kept the
      // person online to their whole organisation with the app signed out in
      // front of them. close() also parks the reconnect loop, so nothing
      // re-dials with an empty token; the next `token` message reopens it.
      ws?.close();
      stickySync.cancelSignedOut();
      break;
    }
    case "intent": {
      if (api && typeof m.taskId === "string" && m.taskId && isTaskAction(m.action)) {
        try {
          await api.taskAction(m.taskId, m.action);
        } catch {
          /* surfaced via event refetch */
        }
        await stickySync.refreshSticky();
      }
      break;
    }
    case "pin-write": {
      if (typeof m.taskId === "string" && m.taskId && typeof m.pinned === "boolean") {
        await stickySync.writePin(m.taskId, m.pinned);
      }
      break;
    }
    case "sticky-chat-subscribe": {
      if (typeof m.threadId === "string") stickyChatRelay.subscribe(m.threadId);
      break;
    }
    case "sticky-chat-unsubscribe": {
      if (typeof m.threadId === "string") stickyChatRelay.unsubscribe(m.threadId);
      break;
    }
    case "send-dm": {
      if (
        typeof m.threadId === "string" &&
        m.threadId &&
        typeof m.body === "string" &&
        typeof m.clientMsgId === "string" &&
        m.clientMsgId
      ) {
        await stickyChatRelay.sendDm(api, m.threadId, m.body, m.clientMsgId);
      }
      break;
    }
    case "comments": {
      await handleCommentsRequest(api, m, send);
      break;
    }
  }
});
