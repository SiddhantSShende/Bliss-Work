import { ipcMain } from "electron";
import type { ActivityOutbox } from "./activity-outbox";
import type { ActivityTracker } from "./activity-tracker";
import type { OsInputSampler } from "./os-input";
import type { StickyManager } from "./sticky-manager";
import type { ChatStickyManager } from "./chat-sticky-manager";
import { userIdFromToken } from "./notifier";
import { getRefreshToken, setRefreshToken, clearRefreshToken } from "./session-token";
import { setTasks as setCachedTasks } from "./cache";
import { postToWsProcess } from "./ws-supervisor";

export interface AuthIpcDeps {
  fromMainWindow(e: { sender: Electron.WebContents }): boolean;
  activityOutbox: ActivityOutbox;
  activityTracker: ActivityTracker | null;
  osInput: OsInputSampler | null;
  getSessionUserId(): string | null;
  setSessionUserId(id: string | null): void;
  setActivityOwner(id: string | null): void;
  sticky: StickyManager;
  chatSticky: ChatStickyManager;
  updateTray(): void;
}

/** Session token mirroring, activity-span collection, and the sign-out
 *  teardown of everything that belongs to the user who just left. */
export function registerAuthIpc(deps: AuthIpcDeps): void {
  // The workspace's tracking switch, pushed by the renderer ("activity:capture"). Defaults to ON, like the
  // server's setting; the renderer turns it off as soon as it learns the workspace has tracking disabled.
  let captureAllowed = true;
  ipcMain.on("auth:token", (e, token: unknown) => {
    if (!deps.fromMainWindow(e)) return;
    if (typeof token !== "string" && token !== null) return;
    // Every token change comes through here (login, refresh, sign-out), which
    // makes it the one place that always knows who is signed in.
    const previousUserId = deps.getSessionUserId();
    const sessionUserId = userIdFromToken(token);
    deps.setSessionUserId(sessionUserId);
    // Spans belong to whoever was signed in when they happened: close them on
    // sign-out and on a switch of account, then (re)start only for a signed-in
    // user. A refresh of the same user's token leaves a running tracker alone.
    if (!sessionUserId || sessionUserId !== previousUserId) deps.activityTracker?.stop(); // closes the old user's span, tagged with them
    if (sessionUserId) {
      deps.setActivityOwner(sessionUserId);
      if (captureAllowed) deps.activityTracker?.start();
    }
    postToWsProcess({ type: "token", token });
  });

  // The renderer collects finished activity spans from here, from its own
  // telemetry timer. Only the signed-in user's are returned; anyone else's are
  // dropped (see activity-outbox.ts). Always an array, and empty where there is no
  // tracker, so the renderer needs no platform check of its own.
  ipcMain.handle("activity:drain", (e, final: unknown) => {
    if (!deps.fromMainWindow(e)) return [];
    // Only the FINAL drain (sign-out) stops the foreground tracker, so the open span is closed and
    // included — preventing the last span from being lost to the memory-only outbox (see signOut.ts
    // ordering). The periodic drain must NOT stop it: stopping on every drain left the tracker off from
    // the first 30 s tick until the next token refresh restarted it.
    if (final === true) deps.activityTracker?.stop();
    return deps.activityOutbox.drain(deps.getSessionUserId());
  });

  // The workspace's tracking switch. Off: stop sampling now (the open span is closed into the outbox, which
  // the renderer then discards) and do not restart on token refreshes. On: resume for a signed-in user.
  ipcMain.handle("activity:capture", (e, enabled: unknown) => {
    if (!deps.fromMainWindow(e)) return;
    if (typeof enabled !== "boolean") return;
    captureAllowed = enabled;
    if (!enabled) deps.activityTracker?.stop();
    else if (deps.getSessionUserId()) deps.activityTracker?.start();
  });

  // The cursor-activity engine's OS source: seconds since the last input, whether
  // the screen is locked, and lock/suspend transitions since the last read. Null
  // sampler (Linux) answers null, which the renderer reads as "measure from window
  // events instead" — the preload does not even expose the channel there.
  ipcMain.handle("activity:os-input", (e) => {
    if (!deps.fromMainWindow(e)) return null;
    return deps.osInput?.sample() ?? null;
  });

  // See src/main/session-token.ts: the packaged renderer is on file://, so it
  // cannot send the SameSite=lax refresh cookie itself and reads the token here
  // to put in the /auth/refresh body instead.
  ipcMain.handle("auth:refresh-token", (e) => {
    if (!deps.fromMainWindow(e)) return null;
    return getRefreshToken();
  });

  ipcMain.on("auth:set-refresh-token", (e, token: unknown) => {
    if (!deps.fromMainWindow(e)) return;
    if (token === null) {
      void clearRefreshToken();
      // Sign-out (the only caller that clears it): the pins, the unpin vetoes and
      // the cached tasks belong to the user who just left — the next person to
      // sign in on this profile must not inherit them.
      deps.sticky.prunePinned([]);
      deps.sticky.setTasks([]);
      setCachedTasks([]);
      deps.updateTray();
      // Chat stickies too: they carry a thread's messages and the pinner's id, and
      // ws-process would keep forwarding that thread into a window the next user
      // sees. Through the ordinary unpin path, so the geometry is forgotten and
      // ws-process is told to stop.
      for (const threadId of deps.chatSticky.pinnedIds()) {
        deps.chatSticky.unpin(threadId);
        postToWsProcess({ type: "sticky-chat-unsubscribe", threadId });
      }
      return;
    }
    if (typeof token !== "string" || !token) return;
    setRefreshToken(token);
  });
}
