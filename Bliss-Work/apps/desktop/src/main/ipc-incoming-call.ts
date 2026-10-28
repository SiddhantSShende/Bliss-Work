import { ipcMain, Notification } from "electron";
import { incomingCallPopup } from "./notifier";
import { appIcon } from "./assets";
import * as notificationPrefs from "./notification-prefs";
import { focusMain, getMainWindow } from "./main-window-lifecycle";

export interface IncomingCallIpcDeps {
  fromMainWindow(e: { sender: Electron.WebContents }): boolean;
  sendToMain(channel: string, ...args: unknown[]): void;
}

/** The auth channels carry credentials, so they are the one IPC group that must
 *  not accept traffic from any window that happens to have a preload — same
 *  trust level applies here: only the main window's query bridge announces an
 *  incoming call. */
export function registerIncomingCallIpc(deps: IncomingCallIpcDeps): void {
  let incomingCallNotification: Electron.Notification | null = null;

  function closeIncomingCallNotification(): void {
    incomingCallNotification?.close();
    incomingCallNotification = null;
  }

  function sendIncomingCallAction(action: "accept" | "reject"): void {
    if (action === "accept") focusMain();
    const win = getMainWindow();
    if (!win || win.isDestroyed()) return;
    const send = () => deps.sendToMain("incoming-call:action", action);
    if (win.webContents.isLoading()) win.webContents.once("did-finish-load", send);
    else send();
  }

  ipcMain.on("incoming-call:show", (e, payload: unknown) => {
    if (!deps.fromMainWindow(e)) return;
    if (!payload || typeof payload !== "object") return;
    const { caller, media } = payload as Record<string, unknown>;
    if (typeof caller !== "string" || !caller || (media !== "audio" && media !== "video")) return;
    if (!notificationPrefs.getDesktopEnabled()) return;
    if (!Notification.isSupported()) return;

    closeIncomingCallNotification();
    const popup = incomingCallPopup(caller, media);
    const notification = new Notification({
      title: popup.title,
      body: popup.body,
      // The bundled BlissWork mark (assets.ts, already used for the window/tray
      // icons) rather than leaving Windows' toast image slot blank — see
      // incomingCallPopup's own doc for why this is the one image the plain
      // (non-toastXml) toast template has room for.
      icon: appIcon(),
      groupId: popup.groupId,
      groupTitle: popup.groupTitle,
      actions: popup.actions,
      timeoutType: "never",
      urgency: "critical",
      silent: false,
    });
    incomingCallNotification = notification;
    notification.on("action", (_event, index) => {
      if (incomingCallNotification !== notification) return;
      closeIncomingCallNotification();
      sendIncomingCallAction(index === 0 ? "accept" : "reject");
    });
    notification.on("click", () => focusMain());
    notification.on("close", () => {
      if (incomingCallNotification === notification) incomingCallNotification = null;
    });
    notification.show();
  });

  ipcMain.on("incoming-call:close", (e) => {
    if (!deps.fromMainWindow(e)) return;
    closeIncomingCallNotification();
  });
}
