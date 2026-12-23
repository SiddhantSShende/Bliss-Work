import { useSession, type PlatformConfig } from "@taskboard/app";
import type { Endpoints } from "../shared/endpoints";
import "./taskboard-window";

type Bridge = Window["taskboard"];

interface ClickQueues {
  notificationClicks: {
    subscribe: (cb: (click: { notificationId: string; path: string | null }) => void) => () => void;
  };
  taskChatOpens: { subscribe: (cb: (open: { taskId: string }) => void) => () => void };
}

/** Builds the shared app's PlatformConfig from the preload bridge and the
 *  resolved service endpoints. Split out of main.tsx, which only wires this
 *  up and bootstraps the app; every comment below is unchanged from there. */
export function buildPlatformConfig(bridge: Bridge, endpoints: Endpoints, queues: ClickQueues): PlatformConfig {
  const { notificationClicks, taskChatOpens } = queues;
  return {
    kind: "electron",
    // NOT window.location.origin — the packaged renderer loads from file://,
    // which would make every meeting-join link unopenable (see PlatformConfig's
    // own doc comment on webBaseUrl). authBase always shares an origin with the
    // public web app (see apps/desktop/src/shared/endpoints.ts's PROD_ORIGIN),
    // the same derivation apps/desktop/src/main/index.ts and session-token.ts
    // already use for the identical problem.
    webBaseUrl: new URL(endpoints.authBase).origin,
    ...endpoints,
    router: "hash",
    // Absent (not merely false) on the meeting window's OWN config would be
    // pointless caution — nothing in that window's UI can call enter() a
    // second time (CallWindow.tsx shadows MeetingSessionContext with null) —
    // so this is wired the same way for both windows.
    openMeetingWindow: (callId, media) => bridge.openMeetingWindow(callId, media),
    // Only true for the meeting window itself — see PlatformConfig's own doc
    // comment on why its SessionBootstrap needs this.
    bootstrapFromPeerSession: bridge.isMeetingWindow,
    // Wired identically on both windows, same reasoning as openMeetingWindow
    // above: the meeting window is the only one that ever calls push, the
    // main window is the only one that ever calls hangUp/subscribes to
    // status/closed, and each side's own unused half is simply never invoked.
    pushMeetingWindowStatus: (status) => bridge.pushMeetingWindowStatus(status),
    onMeetingWindowStatus: (cb) => bridge.onMeetingWindowStatus(cb),
    onMeetingWindowClosed: (cb) => bridge.onMeetingWindowClosed(cb),
    hangUpMeetingWindow: (callId) => bridge.hangUpMeetingWindow(callId),
    pinTask: (taskId) => bridge.pinTask(taskId),
    listPinned: () => bridge.listPinned(),
    persistToken: (t) => bridge.setToken(t),
    // file:// makes every API request cross-site, so the SameSite=lax refresh
    // cookie never travels — the token comes from the host and goes in the body.
    // See apps/desktop/src/main/session-token.ts.
    getRefreshToken: () => bridge.getRefreshToken(),
    persistRefreshToken: (t) => bridge.setRefreshToken(t),
    chatSticky: window.chatSticky,
    // Handoffs like the WhatsApp forward link have no business opening inside
    // the app's own renderer, so they go to the system browser instead.
    // The meeting window keeps its OS frame (no overlay), so it gets neither.
    windowControls: bridge.isMeetingWindow
      ? undefined
      : { side: bridge.windowControlsSide, setTheme: (theme) => bridge.setTitleBarTheme(theme) },
    openExternal: (url) => bridge.openExternal(url),
    // Billing hand-over to AEIV: system browser, AEIV origin only (checked again in main).
    openBillingHandover: (url) => bridge.openBillingHandover(url),
    // Non-previewable mail attachment: fetch it in main and hand the FILE to
    // the OS's native default app, instead of routing a target="_blank" click
    // through the system browser. See main/attachment-open.ts.
    openAttachment: (url, fileName) => bridge.openAttachment(url, fileName),
    hasPreciseLocation: () => bridge.hasPreciseLocation(),
    osActivityTracking: bridge.osActivityTracking,
    drainActivitySpans: bridge.osActivityTracking ? (final) => bridge.drainActivitySpans(final) : undefined,
    setActivityCapture: bridge.osActivityTracking ? (enabled) => bridge.setActivityCapture(enabled) : undefined,
    readOsInput: bridge.readOsInput ? () => bridge.readOsInput!() : undefined,
    activityPlatform: bridge.activityPlatform,
    // Forwarded only when the host actually has one, so `config.openLocationSettings`
    // stays a truthful capability check in the shared app code.
    openLocationSettings: bridge.openLocationSettings
      ? () => bridge.openLocationSettings!()
      : undefined,
    openCameraSettings: bridge.openCameraSettings ? () => bridge.openCameraSettings!() : undefined,
    openMicrophoneSettings: bridge.openMicrophoneSettings
      ? () => bridge.openMicrophoneSettings!()
      : undefined,
    showMeetingInvitePopup: (callId, title, organizer, adhoc, media, ringing) =>
      bridge.showMeetingInvitePopup(callId, title, organizer, adhoc, media, ringing),
    dismissMeetingInvitePopup: (callId) => bridge.dismissMeetingInvitePopup(callId),
    onMeetingInviteAction: (cb) => bridge.onMeetingInviteAction(cb),
    onNotificationClick: (cb) => notificationClicks.subscribe(cb),
    onTaskChatOpen: (cb) => taskChatOpens.subscribe(cb),
    onBeforeQuit: (cb) => bridge.onBeforeQuit(cb),
    notifyQuitReady: () => bridge.notifyQuitReady(),
    onBeforeWindowClose: (cb) => bridge.onBeforeWindowClose(cb),
    notifyWindowCloseReady: () => bridge.notifyWindowCloseReady(),
    onScreenshotBlocked: (cb) => bridge.onScreenshotBlocked(cb),
    appVersion: () => bridge.appVersion(),
    checkForUpdates: () => bridge.checkForUpdates(),
    onUpdateCheckFailed: (cb) => bridge.onUpdateCheckFailed(cb),
    notificationPrefs: bridge.notifications,
    screenshotProtection: bridge.screenshotProtection,
    localePrefs: bridge.locale,
    // Omitted entirely for the meeting window: its events do not need to ride
    // the shared utilityProcess socket (there is nothing there for it — no
    // sticky notes, no tray) and useCallRoom's own subscribeToEvents already
    // falls back to opening a direct WsClient socket whenever eventSource is
    // absent, exactly like web. Present only on the main window, unchanged.
    ...(bridge.isMeetingWindow
      ? {}
      : {
          eventSource: {
            connect: () => bridge.setToken(useSession.getState().accessToken),
            // Sign-out. Clearing the token in the ws-process is what closes its
            // socket, and the socket is what the gateway counts as presence —
            // the renderer unmounting does not reach it, because that process
            // outlives the window on purpose.
            disconnect: () => bridge.setToken(null),
            subscribe: (cb) => bridge.onWsEvent(cb),
            onStatus: (cb) => bridge.onWsStatus(cb),
          },
        }),
    rtc: bridge.rtc,
    fileSink: bridge.fileSink,
    // Stream the file to main in 8 MB slices (constant renderer memory) and hash
    // it there incrementally, so the sender never loads a multi-GB file at once.
    hashFile: async (file) => {
      const id = crypto.randomUUID();
      const SLICE = 8 * 1024 * 1024;
      for (let off = 0; off < file.size; off += SLICE) {
        await bridge.hash.update(id, await file.slice(off, off + SLICE).arrayBuffer());
      }
      return bridge.hash.digest(id);
    },
  };
}
