import { ipcMain } from "electron";
import * as notificationPrefs from "./notification-prefs";
import * as screenshotProtectionPrefs from "./screenshot-protection-prefs";
import * as localePref from "./locale-pref";
import { setMainLocale } from "./i18n";
import { refreshContentProtectionForAllWindows } from "./screenshot-guard";

export interface PrefsIpcDeps {
  fromMainWindow(e: { sender: Electron.WebContents }): boolean;
}

/** Renderer-mirrored preferences: desktop notifications, screenshot/screen-share
 *  content protection, and the UI language. */
export function registerPrefsIpc(deps: PrefsIpcDeps): void {
  // ── Desktop notification preference ──────────────────────────────────────
  // The renderer's own copy lives in localStorage (see
  // packages/app/src/lib/notificationPrefs.ts); this mirror is what
  // maybeNotify() reads before raising an OS popup for a message/task/call
  // while the window is minimised or in the tray, since main has no access to
  // the renderer's localStorage. Guarded by fromMainWindow for the same reason
  // every other renderer-facing preference here is.
  ipcMain.handle("notifications:get-desktop-enabled", (e) => {
    if (!deps.fromMainWindow(e)) return true;
    return notificationPrefs.getDesktopEnabled();
  });

  ipcMain.handle("notifications:set-desktop-enabled", (e, enabled: unknown) => {
    if (!deps.fromMainWindow(e)) return;
    notificationPrefs.setDesktopEnabled(enabled === true);
  });

  // ── Screenshot/screen-sharing protection preference ──────────────────────
  // Default-on content-protection (screenshot-guard.ts's setContentProtection
  // call) can be turned off by the user when they intentionally want BlissWork
  // visible during a screen share. The screenshot-ATTEMPT notification is a
  // separate, always-on mechanism (watchCaptureKeys) and is never touched here.
  ipcMain.handle("screenshot-protection:get-enabled", (e) => {
    if (!deps.fromMainWindow(e)) return true;
    return screenshotProtectionPrefs.getProtectionEnabled();
  });

  ipcMain.handle("screenshot-protection:set-enabled", (e, enabled: unknown) => {
    if (!deps.fromMainWindow(e)) return;
    screenshotProtectionPrefs.setProtectionEnabled(enabled === true);
    refreshContentProtectionForAllWindows();
  });

  // ── UI language ───────────────────────────────────────────────────────────
  // The renderer owns the choice and mirrors the effective language here, so the
  // menu, tray and OS popups (all built in this process) follow it. An unknown
  // code is ignored rather than trusted.
  ipcMain.handle("locale:set", (e, locale: unknown) => {
    if (!deps.fromMainWindow(e)) return;
    if (typeof locale !== "string" || !setMainLocale(locale)) return;
    localePref.writeStoredLocale(locale);
  });
}
