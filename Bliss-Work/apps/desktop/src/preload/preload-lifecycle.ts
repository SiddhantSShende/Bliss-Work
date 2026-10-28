import { ipcRenderer } from "electron";

/** The app is about to quit. Main is PAUSING the quit briefly to give an
 *  active meeting a chance to leave the room and clear its resumable-
 *  meeting marker first — call notifyQuitReady() once that is done (or
 *  immediately if there is nothing to do), so the quit does not wait out
 *  the full safety timeout for no reason. */
export const onBeforeQuit = (cb: () => void) => {
  const handler = () => cb();
  ipcRenderer.on("app:before-quit", handler);
  return () => ipcRenderer.removeListener("app:before-quit", handler);
};
export const notifyQuitReady = () => ipcRenderer.send("app:quit-ready");

/** THIS window (a meeting window — see main/meeting-window-manager.ts) is
 *  about to close, app still running. Same pause-and-wait shape as
 *  onBeforeQuit/notifyQuitReady above, distinct channels because the two
 *  are genuinely different events even though CallRoom answers both the
 *  same way today. */
export const onBeforeWindowClose = (cb: () => void) => {
  const handler = () => cb();
  ipcRenderer.on("meeting-window:before-close", handler);
  return () => ipcRenderer.removeListener("meeting-window:before-close", handler);
};
export const notifyWindowCloseReady = () => ipcRenderer.send("meeting-window:close-ready");
