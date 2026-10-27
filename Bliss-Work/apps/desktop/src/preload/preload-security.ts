import { ipcRenderer } from "electron";

/** Emitted when the app detects and refuses a screenshot attempt.
 *
 *  The message is fixed; the payload says WHAT was pressed. `recorded` is
 *  always false — main no longer records anything itself (see
 *  screenshot-guard.ts) — so the renderer reports every attempt itself
 *  through its own session beacon, which is what leaves the server-side
 *  trace of a refused capture. `route`, when present, comes from the window
 *  that actually received the capture attempt. */
export const onScreenshotBlocked = (cb: (info: { chord: string; recorded: boolean; route?: string }) => void) => {
  const handler = (_: unknown, info: { chord: string; recorded: boolean; route?: string }) => cb(info);
  ipcRenderer.on("security:screenshot-blocked", handler);
  return () => ipcRenderer.removeListener("security:screenshot-blocked", handler);
};

/**
 * "Protect BlissWork from screenshots and screen sharing" preference —
 * default on. Mirrors apps/desktop/src/main/screenshot-protection-prefs.ts,
 * the same way `notifications` mirrors notification-prefs.ts. Toggling it
 * never affects the screenshot-ATTEMPT notification (security:screenshot-blocked),
 * which is wired independently above.
 */
export const screenshotProtection = {
  getEnabled: (): Promise<boolean> => ipcRenderer.invoke("screenshot-protection:get-enabled"),
  setEnabled: (enabled: boolean): Promise<void> => ipcRenderer.invoke("screenshot-protection:set-enabled", enabled),
};
