import { ipcRenderer } from "electron";

/** Which build am I running?
 *
 *  Surfaced in Settings → About. This matters more than it looks: a desktop
 *  app can sit months behind the web app with nothing on screen to say so —
 *  which is exactly how "the desktop app is missing features" happens — and
 *  a support conversation has no way to establish which build a user is on. */
export const appVersion = (): Promise<string> => ipcRenderer.invoke("app:version");

/** Ask the updater to check now, rather than waiting for the next launch.
 *  Resolves with what happened so the UI can say something specific. */
export const checkForUpdates = (): Promise<{
  status: "checking" | "available" | "up-to-date" | "downloading" | "unsupported" | "error";
  version?: string;
  message?: string;
}> => ipcRenderer.invoke("app:check-updates");

/** Fires if a download an on-demand check kicked off later fails —
 *  checkForUpdates() already resolved "downloading" by then, so this is the
 *  only way that failure can still reach the UI. */
export const onUpdateCheckFailed = (cb: (message: string) => void) => {
  const handler = (_: unknown, message: string) => cb(message);
  ipcRenderer.on("update:check-failed", handler);
  return () => ipcRenderer.removeListener("update:check-failed", handler);
};

/** The effective UI language, mirrored to main so the application menu, tray
 *  and OS notifications follow it (main/locale-pref.ts, main/i18n.ts). */
export const locale = {
  setLocale: (locale: string): Promise<void> => ipcRenderer.invoke("locale:set", locale),
};
