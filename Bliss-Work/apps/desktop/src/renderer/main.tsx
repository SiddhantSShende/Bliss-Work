import React from "react";
import { createRoot } from "react-dom/client";
import { App, useSession, refreshSession, installChunkReloadRecovery } from "@taskboard/app";
import { resolveEndpointsFromEnv } from "../shared/endpoints";
import { createClickQueue } from "../shared/notification-click-queue";
import "@taskboard/ui/styles.css";
import "./index.css";
import "./taskboard-window";
import { buildPlatformConfig } from "./platform-config";

// Recover from a stale lazy chunk (Export Tasks pulls exceljs dynamically).
// Shared with the web entry so both platforms behave the same.
installChunkReloadRecovery();

const bridge = window.taskboard;

// The main window has no OS title bar (the app's own top bar replaces it); the
// meeting window keeps its frame. Lets the shared stylesheet inset full-height
// overlays below the bar — see --titlebar-inset in @taskboard/ui/styles.css.
if (!bridge.isMeetingWindow) {
  document.documentElement.dataset.titlebar = "";
  // Page zoom (View > Zoom) scales the bar but not the native window controls
  // drawn over it, so tell main whenever it changes — and once at start, since
  // the last session's zoom is restored before this runs. devicePixelRatio is
  // what zoom moves; plain window resizes leave it alone and are not forwarded.
  let lastDpr = 0;
  const syncZoom = () => {
    if (window.devicePixelRatio === lastDpr) return;
    lastDpr = window.devicePixelRatio;
    bridge.syncTitleBarZoom();
  };
  window.addEventListener("resize", syncZoom);
  syncZoom();
}

// The meeting window is loaded with ?w=meeting&callId=… (a real query string,
// not a hash) rather than a pre-built hash: composing loadFile's `search` and
// `hash` options together is unproven in this codebase (every existing window
// uses one or the other, never both — see main/meeting-window-manager.ts), so
// the route is seeded here instead, imperatively, before the app ever
// renders — the same technique bridge.onMeetingDeepLink already uses below
// for an inbound deep link, just run synchronously up front instead of on an
// event.
if (bridge.isMeetingWindow) {
  const search = new URLSearchParams(location.search);
  const callId = search.get("callId");
  // The explicit Voice/Video choice, if the opener made one — CallWindow reads
  // it back off the route. Absent, the call row's own media type decides.
  const media = search.get("media");
  const mediaParam = media === "voice" || media === "video" ? `&media=${media}` : "";
  if (callId) location.hash = `#/call/${encodeURIComponent(callId)}?opened=1${mediaParam}`;
}

// Service endpoints come from src/shared/endpoints.ts, which the MAIN process
// imports too — so the renderer and the ws-process socket can never disagree
// about which backend this build talks to. Any VITE_* override wins, so a
// custom deployment needs no code edit.
const env = import.meta.env;
const ENDPOINTS = resolveEndpointsFromEnv(!env.DEV, {
  authBase: env.VITE_AUTH_BASE,
  taskBase: env.VITE_TASK_BASE,
  notificationBase: env.VITE_NOTIFICATION_BASE,
  messagingBase: env.VITE_MESSAGING_BASE,
  // Was MISSING here and in the main process, which made VITE_TELEMETRY_BASE a
  // web-only override: the desktop silently used the baked default, so a
  // deployment that moved telemetry broke member activity on desktop alone.
  telemetryBase: env.VITE_TELEMETRY_BASE,
  stickyBase: env.VITE_STICKY_BASE,
  integrationsBase: env.VITE_INTEGRATIONS_BASE,
  wsUrl: env.VITE_WS_URL,
});

// OS-notification click → handed to the signed-in shell (config.onNotificationClick
// below), which runs the same mark-read-and-open code as the bell and the in-app
// toast. The listener is registered here, at load, because main sends the click as
// the page finishes loading — before the shell has mounted — so it waits in the queue.
const notificationClicks = createClickQueue<{ notificationId: string; path: string | null }>();
bridge.onNotificationClick((click) => notificationClicks.push(click));

// Sticky overlay's Chat button → handed to the signed-in shell
// (config.onTaskChatOpen below, consumed by TaskChatOpenBridge), same
// early-click queueing as the notification click above.
const taskChatOpens = createClickQueue<{ taskId: string }>();
bridge.onTaskChatOpen((open) => taskChatOpens.push(open));

const config = buildPlatformConfig(bridge, ENDPOINTS, { notificationClicks, taskChatOpens });

// Keep the utilityProcess token in sync with every REAL token change — a
// session-store write that leaves accessToken unchanged (e.g. setUser after a
// profile refresh) must not re-send the same token and re-trigger
// ws-process's connect + sticky refresh for nothing.
let lastToken = useSession.getState().accessToken;
useSession.subscribe((s) => {
  if (s.accessToken === lastToken) return;
  lastToken = s.accessToken;
  bridge.setToken(lastToken);
});

// Host (ws-process) requests a fresh token → refresh + forward. Route through
// the SHARED single-flight refreshSession (not a raw fetch) so this can't race
// the renderer's own ApiClient/WS refresh and double-spend the rotating refresh
// token (which would revoke the session). refreshSession updates the session
// store + forwards via config.persistToken on success; on failure we forward
// null so ws-process's pending token request unblocks instead of hanging.
bridge.onTokenRequest(async () => {
  const s = await refreshSession(config.authBase, config.persistToken, config.getRefreshToken);
  if (!s) bridge.setToken(null);
});

// Invite deep-link → route into the hash router.
bridge.onInviteDeepLink((token) => {
  location.hash = `#/invite?token=${encodeURIComponent(token)}`;
});

// Meeting deep-link → the same /join route the web app's own links use.
bridge.onMeetingDeepLink((token) => {
  location.hash = `#/join?t=${encodeURIComponent(token)}`;
});

// macOS "Preferences…" (Cmd+,) → the same in-app settings route the sidebar uses.
bridge.onOpenSettings(() => {
  location.hash = "#/app/settings";
});

createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <App config={config} />
  </React.StrictMode>,
);
