import { ipcRenderer } from "electron";

/**
 * "Desktop notifications" preference, mirrored from the renderer's own
 * localStorage copy (packages/app/src/lib/notificationPrefs.ts). Main reads
 * this before raising an OS popup for a message/task/call — see
 * main/notifier.ts and main/notification-prefs.ts — since a popup can fire
 * while the window is minimised or in the tray, long after any renderer
 * code has run.
 */
export const notifications = {
  getDesktopEnabled: (): Promise<boolean> => ipcRenderer.invoke("notifications:get-desktop-enabled"),
  setDesktopEnabled: (enabled: boolean): Promise<void> =>
    ipcRenderer.invoke("notifications:set-desktop-enabled", enabled),
  showIncomingCall: (caller: string, media: "audio" | "video"): void =>
    ipcRenderer.send("incoming-call:show", { caller, media }),
  closeIncomingCall: (): void => ipcRenderer.send("incoming-call:close"),
  onIncomingCallAction: (cb: (action: "accept" | "reject") => void): (() => void) => {
    const handler = (_event: unknown, action: "accept" | "reject") => cb(action);
    ipcRenderer.on("incoming-call:action", handler);
    return () => ipcRenderer.removeListener("incoming-call:action", handler);
  },
};
