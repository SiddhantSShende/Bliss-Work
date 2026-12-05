import { app, ipcMain, powerMonitor, session } from "electron";
import { isPermissionGranted, requesterUrl } from "./permissions";
import { findDeepLink, parseDeepLink } from "../shared/deeplink";
import { resolveEndpointsFromEnv } from "../shared/endpoints";
import { hasOsActivityTracking, hasOsInputCounter } from "../shared/os-activity";
import { createOsInputSampler } from "./os-input";
import { createActivityOutbox } from "./activity-outbox";
import { DEFAULT_MAX_APP_SPAN_MS } from "./activity-spans";
import { createActivityTracker } from "./activity-tracker";
import { setTasks as setCachedTasks } from "./cache";
import { ChatStickyManager } from "./chat-sticky-manager";
import { createCommentsBridge } from "./comments-bridge";
import { createOpenUrlHandler } from "./deep-link-cold-start";
import { forwardDeepLinkWhenReady } from "./deep-link-forwarder";
import { getForegroundApp } from "./foreground-win32";
import { installLocationProviderKey } from "./geo-key";
import { registerAuthIpc } from "./ipc-auth";
import { registerIncomingCallIpc } from "./ipc-incoming-call";
import { registerMeetingIpc } from "./ipc-meeting";
import { registerPrefsIpc } from "./ipc-prefs";
import { registerStickyChatIpc } from "./ipc-sticky-chat";
import { registerStickyTaskIpc } from "./ipc-sticky-tasks";
import { registerSystemIpc } from "./ipc-system";
import { registerWindowThemeIpc } from "./ipc-window-theme";
import { focusMain, getMainWindow, initMainWindowLifecycle } from "./main-window-lifecycle";
import { MeetingInviteManager } from "./meeting-invite-manager";
import { MeetingWindowManager } from "./meeting-window-manager";
import { notificationPathFor, popupFor, raise, shouldNotify, windowStateOf } from "./notifier";
import { openNotificationTarget } from "./notification-open";
import { StickyManager } from "./sticky-manager";
import { flushSync as flushStickyState } from "./sticky-state";
import { installDisplayMediaHandler, installGpuSafeModeGuard } from "./startup";
import { createTrayController } from "./tray-controller";
import { clearWsRestartTimer, postToWsProcess, startWsProcess, type WsSupervisorDeps } from "./ws-supervisor";
import { bootstrapApp } from "./bootstrap";
import { isMainSender, isTrustedSender, trustedOn } from "./ipc-sender";

// Service endpoints for the ws-process (single WS + task REST client). A
// PACKAGED build (app.isPackaged) targets the hosted BlissWork backend on
// app.blissworknetwork.com so a downloaded installer works with no config;
// dev (running from node_modules/electron) targets the local compose stack.
// TB_* env overrides win for custom deployments. Defaults live in
// src/shared/endpoints.ts — shared verbatim with the renderer (src/renderer/
// main.tsx) so the two processes can never disagree about which backend
// this build talks to.
const ENDPOINTS = resolveEndpointsFromEnv(app.isPackaged, {
  authBase: process.env.TB_AUTH_BASE,
  taskBase: process.env.TB_TASK_BASE,
  notificationBase: process.env.TB_NOTIFICATION_BASE,
  messagingBase: process.env.TB_MESSAGING_BASE,
  // See the note in src/renderer/main.tsx: this key was missing from both
  // override maps, making TB_TELEMETRY_BASE silently inert on desktop.
  telemetryBase: process.env.TB_TELEMETRY_BASE,
  stickyBase: process.env.TB_STICKY_BASE,
  integrationsBase: process.env.TB_INTEGRATIONS_BASE,
  wsUrl: process.env.TB_WS_URL,
});

let quitting = false;
// Separate from `quitting`: quitApp() (tray/menu Quit) already sets
// `quitting = true` BEFORE calling app.quit() — the very call that fires
// `before-quit` — so reusing that flag as this section's re-entry guard
// would make the most common quit path skip the notify-and-wait sequence
// below entirely. This one only guards against starting that sequence twice
// (e.g. a second Cmd+Q while the first quit is still waiting on its timeout).
let quitTeardownStarted = false;
// The signed-in user id, kept in step with the renderer's access token. Read
// ONLY to decide whether an incoming event is the user's own doing — see
// notifier.userIdFromToken, which is explicit that this is not authentication.
let sessionUserId: string | null = null;
// Foreground-app and OS-idle tracking (see shared/os-activity.ts). Runs while someone is signed
// in (see "auth:token") and flushes on every quit path. Completed spans wait in
// the outbox until the renderer collects them ("activity:drain") and feeds its
// TelemetryQueue; main itself never sends them anywhere.
const activityOutbox = createActivityOutbox();
// Whom the tracker's spans belong to. Set when tracking starts and read when a
// span closes — which on sign-out is AFTER the user has changed, so it cannot
// be read from sessionUserId at that point.
let activityOwner: string | null = null;
const activityTracker =
  hasOsActivityTracking()
    ? createActivityTracker({
        now: Date.now,
        readForeground: (at) => getForegroundApp(at),
        readIdleSeconds: () => powerMonitor.getSystemIdleTime(),
        power: powerMonitor,
        onEvents: (spans) => activityOutbox.push(activityOwner, spans),
        maxAppSpanMs: DEFAULT_MAX_APP_SPAN_MS,
      })
    : null;
// The OS idle counter + lock/suspend signals the renderer's cursor-activity engine
// reads ("activity:os-input"). Windows and macOS only: see hasOsInputCounter.
const osInput = hasOsInputCounter()
  ? createOsInputSampler({ power: powerMonitor, readIdleSeconds: () => powerMonitor.getSystemIdleTime(), now: Date.now })
  : null;
const sticky = new StickyManager();
const chatSticky = new ChatStickyManager((threadId) => {
  postToWsProcess({ type: "sticky-chat-unsubscribe", threadId });
});
const meetingInvite = new MeetingInviteManager();
const meetingWindows = new MeetingWindowManager();
// So the main window's status pill (see the meeting-window:status/closed
// channels below) clears itself even on a non-graceful close — a crash, or
// destroyAll() at quit, both of which skip the window's own close handshake.
meetingWindows.onClosed = (callId) => sendToMain("meeting-window:closed", callId);

initMainWindowLifecycle({ isQuitting: () => quitting, onSessionEnd: onSystemShutdown, chatSticky });
const commentsBridge = createCommentsBridge(postToWsProcess);
const trayController = createTrayController({ sticky, focusMain, quitApp });
const wsDeps: WsSupervisorDeps = {
  endpoints: ENDPOINTS,
  isQuitting: () => quitting,
  sendToMain,
  maybeNotify,
  setCachedTasks,
  sticky,
  chatSticky,
  updateTray: () => trayController.update(),
  commentsBridge,
};

// Last-resort guards: the app runs in the tray with always-on-top notes that
// must outlive a stray error in an IPC handler or async callback. Log and keep
// running rather than letting an unhandled error tear the process down.
process.on("uncaughtException", (err) => console.error("[main] uncaughtException", err));
process.on("unhandledRejection", (reason) => console.error("[main] unhandledRejection", reason));

// Chromium refuses to play audio in a document that has never been clicked, so
// an incoming-call ringtone can be silent in a window the user has not touched
// since launch. That policy exists to stop hostile PAGES autoplaying at you; in
// a desktop app that only ever loads our own origin there is nothing to defend
// against, and a call that rings silently is a real bug. Must be set before
// `ready` — Chromium reads its command line during startup.
app.commandLine.appendSwitch("autoplay-policy", "no-user-gesture-required");

// See startup.ts's own doc comment for why this must run before `ready` and
// only within STARTUP_GPU_GUARD_MS of launch.
installGpuSafeModeGuard();

// Same timing rule as the guard above, for the same reason: Chromium reads the
// geolocation API key while it builds its network context during startup, so
// installing it inside `whenReady` is a silent no-op. Without a key the network
// locator is dead and `getCurrentPosition` can only fall back to an OS locator —
// which Linux does not have. See geo-key.ts.
installLocationProviderKey();

// Single-instance: focus existing + forward deep-link.
if (!app.requestSingleInstanceLock()) {
  app.quit();
} else {
  app.on("second-instance", (_e, argv) => {
    focusMain();
    // focusMain() only constructs/shows/focuses the window — it does not
    // wait for the renderer to be ready the way the argv cold-start path
    // below does — so forwarding cannot just call forwardDeepLink directly
    // here. See deep-link-forwarder.ts.
    const win = getMainWindow();
    if (win) forwardDeepLinkWhenReady(win, findDeepLink(argv), forwardDeepLink);
  });
  app.whenReady().then(() => {
    // Electron DENIES every permission by default; this app only ever loads
    // its own origin, so granting exactly these five (and nothing else) is
    // safe — MIDI, USB, clipboard-read and the rest stay denied.
    //   media                    — WebRTC calls (camera/mic). macOS also
    //                              needs the Info.plist usage descriptions.
    //   geolocation              — navigator.geolocation in chat; the
    //                              NETWORK locator still needs a Google API
    //                              key Electron doesn't ship (see geo-key.ts),
    //                              so useChatMedia falls back to
    //                              /maps/whereami without an OS provider.
    //   picture-in-picture       — the meeting's floating window
    //                              (requestPictureInPicture on the stage's
    //                              <video>, see lib/useMeetingPiP).
    //   notifications            — window.Notification, the ONLY caller of
    //                              which is lib/callNotify.ts's
    //                              notifyIncomingCall (NOT notifier.ts, which
    //                              is main-process/native) — without this an
    //                              incoming 1:1 call rings with nothing shown
    //                              while the window is hidden in the tray.
    //   clipboard-sanitized-write — navigator.clipboard.writeText(), used by
    //                              every explicit Copy button (2FA codes,
    //                              invite links). Independent of screenshot
    //                              content-protection (screenshot-guard.ts),
    //                              which gates capture, not clipboard writes.
    //                              clipboard-read stays OUT: nothing here
    //                              calls read()/readText().
    const allowed = new Set([
      "media",
      "geolocation",
      "picture-in-picture",
      "notifications",
      "clipboard-sanitized-write",
    ]);
    // The allowlist applies to our own pages only (see permissions.ts): a frame
    // inside one of them — a blob: or srcdoc preview — is not "this app".
    session.defaultSession.setPermissionRequestHandler((wc, permission, cb, details) =>
      cb(isPermissionGranted(allowed, permission, requesterUrl(details, wc.getURL()))),
    );
    session.defaultSession.setPermissionCheckHandler((wc, permission, _origin, details) =>
      isPermissionGranted(allowed, permission, requesterUrl(details, wc?.getURL())),
    );
    installDisplayMediaHandler();
    bootstrapApp({
      startWsProcess: () => startWsProcess(wsDeps),
      quitApp,
      trayController,
      openUrl,
      forwardDeepLink,
      sticky,
      chatSticky,
      sendToMain,
    });
  });
}

// Windows: bind this process to the installed app's identity. Without it the
// shell treats us as a generic Electron host — the taskbar button shows the
// stock Electron icon instead of ours, taskbar pinning targets the wrong thing,
// and toast notifications are attributed to "Electron". Must match the
// `appId` in package.json's electron-builder config, because that is what the
// NSIS/AppX installer stamps on the Start-menu shortcut. No-op off Windows.
app.setAppUserModelId("com.blisswork.desktop");

// Custom protocol for emailed invite + meeting-join deep-links.
if (process.defaultApp) app.setAsDefaultProtocolClient("taskboard", process.execPath, [process.argv[1] ?? ""]);
else app.setAsDefaultProtocolClient("taskboard");

// A link that LAUNCHES the app arrives here before app.whenReady() on macOS, when
// there is no window to focus or forward to yet: it is held and bootstrapApp()
// collects it — see deep-link-cold-start.ts.
const openUrl = createOpenUrlHandler({
  isReady: () => app.isReady(),
  deliver: (url) => {
    focusMain();
    // Same race as second-instance above (this is macOS's own entry point for
    // the identical cold-start problem) — see deep-link-forwarder.ts.
    const win = getMainWindow();
    if (win) forwardDeepLinkWhenReady(win, url, forwardDeepLink);
  },
});
app.on("open-url", (_e, url) => openUrl.handle(url));

/**
 * Send to the main window's renderer, if one is still alive. The window can be
 * hidden in the tray with a crashed or mid-recovery renderer, and
 * `webContents.send` on a destroyed one throws.
 */
function sendToMain(channel: string, ...args: unknown[]): void {
  const contents = getMainWindow()?.webContents;
  if (contents && !contents.isDestroyed()) contents.send(channel, ...args);
}

/**
 * Route one taskboard:// deep link to the renderer.
 *
 *   taskboard://invite?token=…          → an emailed invite
 *   taskboard://join?t=…                → a meeting link, handed off from
 *                                         the browser landing page at /join
 *
 * Parsing lives in shared/deeplink.ts so it can be unit-tested; this function
 * only maps the result onto an IPC channel.
 */
function forwardDeepLink(url?: string): void {
  const link = parseDeepLink(url);
  if (!link) return;
  if (link.kind === "meeting") {
    sendToMain("deeplink:meeting", link.token);
  } else {
    sendToMain("deeplink:invite", link.token);
  }
}

/**
 * Raise an OS notification for one live event, if it deserves one and the app
 * is not already in front of the user.
 *
 * This is the whole of "notify me when the window is closed": the ws-process
 * keeps running in the tray, so the events were always arriving — they just had
 * nowhere visible to go. Clicking the popup brings the window back.
 */
function maybeNotify(event: unknown): void {
  if (!shouldNotify(windowStateOf(getMainWindow()))) return;
  const popup = popupFor(event, sessionUserId);
  // Clicking brings the app forward AND shows this notification's own target —
  // computed now, from this event, so a later click on an older popup cannot
  // reuse a newer one's destination.
  const path = notificationPathFor(event, sessionUserId);
  if (popup) raise(popup, () => openNotificationTarget({ notificationId: popup.notificationId, path }, focusMain, getMainWindow));
}

function quitApp() {
  quitting = true;
  clearWsRestartTimer();
  sticky.destroyAll();
  chatSticky.destroyAll();
  meetingInvite.destroy();
  // NOT meetingWindows.destroyAll(): destroy() skips the window's close
  // handshake, so leaveCall() would never be posted and the resume-meeting
  // marker never cleared. app.quit() emits `before-quit` (below) while those
  // windows are still alive, and that handler waits for each to leave before
  // finishQuit() destroys them.
  app.quit();
}

// The auth channels carry credentials, so they are the one IPC group that must
// not accept traffic from any window that happens to have a preload. Only the
// main window ever holds a session; the sticky windows load different preloads
// and have no business touching tokens.
function fromMainWindow(e: { sender: Electron.WebContents }): boolean {
  // Same webContents as before, AND now also: registered as role "main", alive,
  // the top-level frame, and loaded from our own renderer content
  // (ipc-sender-core.ts). Callers pass the real IpcMain event, which carries
  // `senderFrame`; the narrow parameter type is only what they declare.
  return e.sender === getMainWindow()?.webContents && isMainSender("main-window-only", e);
}

registerSystemIpc();
registerIncomingCallIpc({ fromMainWindow, sendToMain });
registerAuthIpc({
  fromMainWindow,
  activityOutbox,
  activityTracker,
  osInput,
  getSessionUserId: () => sessionUserId,
  setSessionUserId: (id) => {
    sessionUserId = id;
  },
  setActivityOwner: (id) => {
    activityOwner = id;
  },
  sticky,
  chatSticky,
  updateTray: () => trayController.update(),
});
registerPrefsIpc({ fromMainWindow });
registerStickyTaskIpc({ sticky, updateTray: () => trayController.update(), commentsBridge });
registerStickyChatIpc({ chatSticky });
registerWindowThemeIpc();
// Phase 10: renderer → ws-process WebRTC signaling (rtc.offer/answer/ice/cancel).
trustedOn("rtc:send", (_e, frame: unknown) => {
  // Only forward a well-formed frame ({ type: string, ... }); never relay an
  // arbitrary object into the ws-process / out over the socket.
  if (!frame || typeof frame !== "object" || typeof (frame as { type?: unknown }).type !== "string") {
    return;
  }
  postToWsProcess({ type: "rtc-send", frame });
});
registerMeetingIpc({ meetingInvite, meetingWindows, fromMainWindow, sendToMain });

app.on("window-all-closed", () => {
  // Keep running in tray (widgets + WS alive) except on explicit quit.
  if (process.platform !== "darwin" && quitting) app.quit();
});

/**
 * The OS is shutting down, logging out, or restarting.
 *
 * Without this the shutdown reads as an ordinary window close, so the handler
 * in main-window-lifecycle.ts's wireMainWindow preventDefaults it and calls
 * `win.hide()` — the window disappears (users read that as "it minimised
 * itself"), the app is killed a moment later, and nothing has flushed.
 * Setting `quitting` lets the close fall through to a real quit, and flushing
 * here means the window's geometry is on disk even if the kill arrives before
 * `before-quit` does.
 *
 * Both signals are wired because neither is universal. `session-end` is a
 * BrowserWindow event and Windows-only (WM_ENDSESSION); powerMonitor's
 * `shutdown` is what Linux and macOS emit. The handler is idempotent, so a
 * platform that delivers both is harmless.
 */
function onSystemShutdown(): void {
  quitting = true;
  flushStickyState();
  activityTracker?.stop();
  // Best-effort only — see before-quit below for the real notify-and-wait
  // sequence. OS shutdown runs on a budget this app does not control (Windows
  // can force-terminate a slow WM_ENDSESSION responder), so this never
  // preventDefaults the close or waits on a reply; it just gives an active
  // meeting a CHANCE to hear about it if the renderer is still around to.
  // Targets meeting windows, not mainWindow — see the before-quit handler's
  // own comment on why nothing in mainWindow's renderer answers this anymore.
  for (const w of meetingWindows.all()) w.webContents.send("app:before-quit");
}

powerMonitor.on("shutdown", onSystemShutdown);

/**
 * Give every active meeting a chance to leave cleanly before the process dies.
 *
 * Neither a hang-up click nor a React unmount is coming on a real quit — the
 * renderer can be torn down before either runs — so without this, the server
 * is never told the user left and the "resume this meeting" marker never
 * clears (see MeetingSession.tsx). This pauses the quit just long enough for
 * every open meeting window's renderer to disconnect its room and call
 * leaveCall(), then lets the quit proceed either way.
 *
 * Targets meeting windows, NOT mainWindow: `enter()` (MeetingSession.tsx)
 * opens a meeting in its own window instead of rendering CallRoom as an
 * overlay in this one now, so nothing in mainWindow's renderer subscribes to
 * app:before-quit any more — waiting on it here would either hang out the
 * full safety timeout on every ordinary quit or (with no listener ever
 * answering) do so unconditionally. The common case — no meeting open — must
 * stay exactly as fast as it always was, which is why this skips the wait
 * entirely when meetingWindows.all() is empty.
 */
app.on("before-quit", (e) => {
  quitting = true;
  // Flush any pending sticky-state writes so the user's geometry survives a
  // tray-quit. The atomic temp-then-rename means a SIGKILL during this call
  // still leaves a valid prior file in place.
  flushStickyState();
  // Closes the open foreground span; idempotent, so a quit that already went
  // through onSystemShutdown does not report it twice.
  activityTracker?.stop();

  if (quitTeardownStarted) return;
  quitTeardownStarted = true;

  const targets = meetingWindows
    .all()
    .map((w) => w.webContents)
    .filter((wc) => !wc.isDestroyed());
  if (targets.length === 0) {
    finishQuit();
    return;
  }

  e.preventDefault();
  let remaining = targets.length;
  let done = false;
  const finish = () => {
    if (done) return;
    done = true;
    clearTimeout(safety);
    ipcMain.removeListener("app:quit-ready", onReady);
    finishQuit();
  };
  const onReady = (ev: Electron.IpcMainEvent) => {
    if (!targets.includes(ev.sender)) return;
    // Kept as a removable ipcMain.on listener (one per quit attempt), so the
    // shared trustedOn wrapper does not fit; same validation, called directly.
    if (!isTrustedSender("app:quit-ready", ev)) return;
    remaining--;
    if (remaining <= 0) finish();
  };
  ipcMain.on("app:quit-ready", onReady);
  for (const wc of targets) wc.send("app:before-quit");
  // Bounds the WORST case (every meeting window hangs) to the same 1200ms a
  // single one always waited — acks arrive independently, so this is not
  // "1200ms per window".
  const safety = setTimeout(finish, 1200);
});

function finishQuit(): void {
  // Reuses the same graceful-close path explicit sign-out already sends (see
  // ws-process.ts's `case "token"`), rather than abandoning the socket.
  postToWsProcess({ type: "token", token: null });
  sticky.destroyAll();
  chatSticky.destroyAll();
  meetingInvite.destroy();
  meetingWindows.destroyAll();
  // app.exit(), not app.quit() — Electron does not re-emit before-quit/
  // will-quit for app.exit(), so this cannot loop back into the handler above.
  app.exit(0);
}
