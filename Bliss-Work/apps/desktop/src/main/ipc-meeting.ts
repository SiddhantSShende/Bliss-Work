import { ipcMain } from "electron";
import type { MeetingInviteManager } from "./meeting-invite-manager";
import type { MeetingWindowManager } from "./meeting-window-manager";
import { focusMain } from "./main-window-lifecycle";

export interface MeetingIpcDeps {
  meetingInvite: MeetingInviteManager;
  meetingWindows: MeetingWindowManager;
  fromMainWindow(e: { sender: Electron.WebContents }): boolean;
  sendToMain(channel: string, ...args: unknown[]): void;
}

/** IPC for the desktop-level meeting-invite popup and the per-meeting call
 *  windows — see main/meeting-invite-manager.ts and main/meeting-window-manager.ts. */
export function registerMeetingIpc(deps: MeetingIpcDeps): void {
  // ── Meeting-invite popup (desktop-level, always-on-top) ──────────────────
  // The renderer-driven counterpart of features/IncomingMeetingNotice — see
  // main/meeting-invite-manager.ts's own doc comment for the full design. Only
  // the MAIN window ever announces an invite (it is the one running the query
  // bridge that hears call.started/call.waiting/call.ring), so this is guarded
  // by fromMainWindow the same way the auth channels are.
  ipcMain.on("meeting-invite:show", (e, payload: unknown) => {
    if (!deps.fromMainWindow(e)) return;
    if (!payload || typeof payload !== "object") return;
    const { callId, title, organizer, adhoc, media, ringing } = payload as Record<string, unknown>;
    if (typeof callId !== "string" || !callId || typeof title !== "string") return;
    deps.meetingInvite.show({
      callId,
      title,
      organizer: typeof organizer === "string" ? organizer : "",
      adhoc: adhoc === true,
      media: media === "video" || media === "voice" ? media : undefined,
      ringing: ringing === true,
    });
  });

  // The call this popup was announcing ended, or was answered elsewhere, while
  // it was still on screen (see queryBridge's CallEnded/CallParticipantAdded
  // handling and IncomingMeetingNotice's onIncomingMeetingDismissed). Same
  // sender as meeting-invite:show — only the main window's query bridge hears
  // those events.
  ipcMain.on("meeting-invite:dismiss", (e, callId: unknown) => {
    if (!deps.fromMainWindow(e)) return;
    if (typeof callId !== "string" || !callId) return;
    deps.meetingInvite.dismiss(callId);
  });

  // From the invite popup's OWN window/preload, not the main window — same
  // trust level as sticky:unpin (a callId + a choice of three fixed actions,
  // nothing session-bearing). Video/Voice bring the main window forward and
  // hand the join off to it (requestMeetingJoin lives in the shared app code,
  // which only the main window renders); Leave just clears the popup. Sender
  // is verified against the popup MeetingInviteManager actually has open
  // rather than trusted implicitly — same pattern meeting-window:status below
  // uses against MeetingWindowManager.all(). Not exploitable today (only the
  // popup's own hardened preload exposes this channel), but nothing stops a
  // future window/preload from picking up the same channel name by accident.
  ipcMain.on("meeting-invite:act", (e, payload: unknown) => {
    if (!payload || typeof payload !== "object") return;
    const { callId, action } = payload as Record<string, unknown>;
    if (typeof callId !== "string" || !callId) return;
    if (deps.meetingInvite.currentWindow()?.webContents !== e.sender) return;
    if (action === "video" || action === "voice") {
      focusMain();
      deps.sendToMain("meeting-invite:join", { callId, media: action });
    } else if (action === "decline") {
      // No focusMain(): declining is meant to be dismissable without having
      // to look at the app, same as Leave — only the actual POST needs the
      // main window's api/React Query, which has no UI effect of its own.
      deps.sendToMain("meeting-invite:declined", { callId });
    } else if (action !== "leave") {
      return;
    }
    deps.meetingInvite.dismiss(callId);
  });

  // The invite popup's own renderer has registered its "meeting-invite:update"
  // listener and is ready — re-push the latest invite so an update that raced
  // ahead of it (IncomingMeetingNotice's second call, once the organizer
  // resolves) can't be silently lost. Same handshake as sticky:ready, same
  // sender check as meeting-invite:act above.
  ipcMain.on("meeting-invite:ready", (e, callId: unknown) => {
    if (typeof callId !== "string" || !callId) return;
    if (deps.meetingInvite.currentWindow()?.webContents !== e.sender) return;
    try {
      deps.meetingInvite.onRendererReady(callId);
    } catch (err) {
      console.error("[meeting-invite] meeting-invite:ready failed", err);
    }
  });

  // ── Meeting window (desktop-only) ─────────────────────────────────────────
  // Open (or focus) a meeting in its own window — see main/meeting-window-manager.ts
  // and lib/MeetingSession.tsx's `enter()`, which calls this instead of rendering
  // the room as an overlay when the bridge is present. Ungated: no credentials
  // cross this channel, same trust level as sticky:pin-chat/task:pin.
  ipcMain.on("meeting-window:open", (_e, payload: unknown) => {
    if (!payload || typeof payload !== "object") return;
    const { callId, media } = payload as Record<string, unknown>;
    if (typeof callId !== "string" || !callId) return;
    // Anything but the two known values is "no explicit choice", not an error:
    // an older renderer sends only { callId }.
    deps.meetingWindows.open(callId, media === "voice" || media === "video" ? media : undefined);
  });

  // Forward a meeting window's own live status to the main window's status
  // pill (features/MeetingWindowStatusBar.tsx). Sender must be a window this
  // manager actually opened — informational only (no credentials), same light
  // shape-check as rtc:send's frame, but worth confirming the sender is who it
  // claims to be rather than trusting an arbitrary payload's own callId.
  ipcMain.on("meeting-window:status", (e, status: unknown) => {
    if (!status || typeof status !== "object") return;
    if (typeof (status as Record<string, unknown>).callId !== "string") return;
    if (!deps.meetingWindows.all().some((w) => w.webContents === e.sender)) return;
    deps.sendToMain("meeting-window:status", status);
  });

  // The status pill's hang-up button. Round-trips to the window that actually
  // owns the live LiveKit room — see MeetingWindowManager.requestClose, which
  // reaches the exact same graceful-close handshake the OS close button uses.
  ipcMain.on("meeting-window:hangup", (_e, callId: unknown) => {
    if (typeof callId !== "string" || !callId) return;
    deps.meetingWindows.requestClose(callId);
  });
}
