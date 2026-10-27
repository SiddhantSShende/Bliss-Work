import { ipcRenderer } from "electron";

/** Mirrors PlatformConfig's MeetingWindowStatus (packages/app/src/platform.ts)
 *  — duplicated rather than imported, same as every other inline shape in
 *  this preload, so it carries no build dependency on @taskboard/app. */
export interface MeetingWindowStatus {
  callId: string;
  title: string;
  micOn: boolean;
  camOn: boolean;
  startedAt?: number;
  participantCount: number;
}

/** Whether THIS window is a meeting window (main/meeting-window-manager.ts),
 *  as opposed to the main window — read from the real (non-hash) query
 *  string the manager loads it with, the same way sticky.ts reads its own
 *  taskId/collapsed. Drives renderer/main.tsx's PlatformConfig branch:
 *  no `eventSource` (opens its own direct socket, like web) and
 *  `bootstrapFromPeerSession` (its credential IPC is gated out below, so it
 *  bootstraps from the main window's session instead — see
 *  lib/authChannel.ts's requestSession). */
export const isMeetingWindow = new URLSearchParams(location.search).get("w") === "meeting";

/** Open (or focus) a meeting in its own window. See
 *  PlatformConfig.openMeetingWindow / lib/MeetingSession.tsx's `enter()`. */
export const openMeetingWindow = (callId: string, media?: "video" | "voice") =>
  ipcRenderer.send("meeting-window:open", { callId, media });

/** Called from the MEETING window: push this call's live status to the
 *  main window's status pill. See PlatformConfig.pushMeetingWindowStatus. */
export const pushMeetingWindowStatus = (status: MeetingWindowStatus) =>
  ipcRenderer.send("meeting-window:status", status);

/** Called from the MAIN window: subscribe to a meeting window's status. */
export const onMeetingWindowStatus = (cb: (status: MeetingWindowStatus) => void) => {
  const handler = (_: unknown, status: MeetingWindowStatus) => cb(status);
  ipcRenderer.on("meeting-window:status", handler);
  return () => ipcRenderer.removeListener("meeting-window:status", handler);
};

/** Called from the MAIN window: a meeting window closed (gracefully or
 *  not) — the status pill's cue to clear itself. */
export const onMeetingWindowClosed = (cb: (callId: string) => void) => {
  const handler = (_: unknown, callId: string) => cb(callId);
  ipcRenderer.on("meeting-window:closed", handler);
  return () => ipcRenderer.removeListener("meeting-window:closed", handler);
};

/** Called from the MAIN window: the status pill's hang-up button. */
export const hangUpMeetingWindow = (callId: string) => ipcRenderer.send("meeting-window:hangup", callId);

/** Hand an incoming meeting invite off to the always-on-top popup window
 *  (main/meeting-invite-manager.ts) instead of an in-page card — see
 *  PlatformConfig.showMeetingInvitePopup and features/IncomingMeetingNotice,
 *  which calls this and renders nothing itself when it is present. */
export const showMeetingInvitePopup = (
  callId: string,
  title: string,
  organizer: string,
  adhoc?: boolean,
  media?: "video" | "voice",
  ringing?: boolean,
) =>
  ipcRenderer.send("meeting-invite:show", {
    callId,
    title,
    organizer,
    adhoc: adhoc === true,
    media,
    ringing: ringing === true,
  });

/** Close the popup window for `callId` with no user action — the call
 *  ended, or was answered elsewhere, while it was still showing. See
 *  PlatformConfig.dismissMeetingInvitePopup and
 *  IncomingMeetingNotice's onIncomingMeetingDismissed. */
export const dismissMeetingInvitePopup = (callId: string) => ipcRenderer.send("meeting-invite:dismiss", callId);

/** The invite popup's Video/Voice button was clicked — main already brought
 *  this window forward before sending this. */
export const onMeetingInviteAction = (cb: (callId: string, media: "video" | "voice") => void) => {
  const handler = (_: unknown, p: { callId: string; media: "video" | "voice" }) => cb(p.callId, p.media);
  ipcRenderer.on("meeting-invite:join", handler);
  return () => ipcRenderer.removeListener("meeting-invite:join", handler);
};

/** The invite popup's Decline button was clicked (ad-hoc rings only). */
export const onMeetingInviteDeclined = (cb: (callId: string) => void) => {
  const handler = (_: unknown, p: { callId: string }) => cb(p.callId);
  ipcRenderer.on("meeting-invite:declined", handler);
  return () => ipcRenderer.removeListener("meeting-invite:declined", handler);
};
