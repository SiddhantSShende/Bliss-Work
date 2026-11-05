import { app, BrowserWindow, Menu, screen } from "electron";
import { initCache, getTasks } from "./cache";
import { initSessionToken } from "./session-token";
import { initStickyState } from "./sticky-state";
import * as localePref from "./locale-pref";
import { initMainLocale, onMainLocaleChange } from "./i18n";
import { buildAppMenu } from "./menu";
import { registerFileSink } from "./file-sink";
import { registerAttachmentOpen } from "./attachment-open";
import { findDeepLink } from "../shared/deeplink";
import { createAndWireMainWindow, focusMain, getMainWindow } from "./main-window-lifecycle";
import { initAutoUpdate } from "./updater";
import { initWindowStateGuard } from "./window-state-guard";
import { hasRegisteredLoginItem, rememberLoginItemRegistered, shouldRegisterLoginItem, wasStartedAtLogin } from "./login-item";
import { initScreenshotGuard } from "./screenshot-guard";
import type { StickyManager } from "./sticky-manager";
import type { ChatStickyManager } from "./chat-sticky-manager";
import type { TrayController } from "./tray-controller";

export interface BootstrapDeps {
  startWsProcess(): void;
  quitApp(): void;
  trayController: TrayController;
  openUrl: { takeHeld(): string | undefined };
  forwardDeepLink(url?: string): void;
  sticky: StickyManager;
  chatSticky: ChatStickyManager;
  sendToMain(channel: string, ...args: unknown[]): void;
}

export function bootstrapApp(deps: BootstrapDeps): void {
  initCache();
  initSessionToken();
  initStickyState();
  deps.sticky.setTasks(getTasks());

  // Auto-start at login (Windows + macOS). Without this, a reboot would lose
  // every pinned sticky until the user manually relaunched — defeating the
  // "still there after I close the app" promise. The user can disable this
  // from the OS settings. We launch hidden ("openAsHidden" on macOS;
  // Windows always starts the app then we keep the main window hidden via
  // the tray) so logging in doesn't dump a window in the user's face.
  if (!process.defaultApp) {
    // Only configure in packaged builds — in dev (`npm run desktop`), Electron
    // is launched from node_modules and registering its path as a login item
    // would be wrong.
    // macOS registers once and then respects the user removing the item in
    // System Settings (login-item.ts); Windows still registers on every launch.
    if (shouldRegisterLoginItem(process.platform, hasRegisteredLoginItem())) {
      app.setLoginItemSettings({
        openAtLogin: true,
        openAsHidden: true,
        args: ["--auto-start"],
      });
      if (process.platform === "darwin") rememberLoginItemRegistered();
    }
  }
  // macOS 13+ cannot pass `--auto-start`; it reports the login-item launch itself.
  const startedAtLogin = wasStartedAtLogin(
    process.argv,
    process.platform,
    process.platform === "darwin" && app.getLoginItemSettings().wasOpenedAtLogin,
  );

  // Language first: the menu and tray below are built from it. The renderer
  // re-asserts the real choice over IPC once it has run (see "locale:set").
  initMainLocale(localePref.readStoredLocale(), app.getLocale());
  const installMenu = () =>
    Menu.setApplicationMenu(
      buildAppMenu({
        onShow: focusMain,
        onQuit: deps.quitApp,
        onPreferences: () => {
          focusMain();
          deps.sendToMain("menu:open-settings");
        },
      }),
    );
  installMenu();
  onMainLocaleChange(() => {
    installMenu();
    deps.trayController.update();
  });
  const win = createAndWireMainWindow(startedAtLogin);

  // COLD START: on Windows/Linux a deep link that LAUNCHES the app arrives in
  // argv, not through `second-instance` (which only fires when an instance is
  // already running). On macOS it arrives through `open-url` before ready, held
  // by `openUrl` above. Without this, clicking an invite or a meeting-join link
  // while the app is closed opens a blank app and silently drops the token. Wait
  // for the renderer to be ready, or the IPC lands before anything is listening.
  const launchLink = findDeepLink(process.argv) ?? deps.openUrl.takeHeld();
  if (launchLink) {
    win.webContents.once("did-finish-load", () => deps.forwardDeepLink(launchLink));
  }

  deps.startWsProcess();
  deps.trayController.create();
  registerFileSink(getMainWindow);
  registerAttachmentOpen(getMainWindow);

  // Keep sticky notes on the main desktop screen when the display layout
  // changes (monitor plugged/unplugged/resolution change) — re-confine any note
  // that ended up off the primary display back onto it.
  const reclampStickies = () => {
    deps.sticky.reclampAll();
    deps.chatSticky.reclampAll();
  };
  screen.on("display-added", reclampStickies);
  screen.on("display-removed", reclampStickies);
  screen.on("display-metrics-changed", reclampStickies);

  app.on("activate", () => {
    if (BrowserWindow.getAllWindows().length === 0) createAndWireMainWindow();
  });

  // Check for a newer release + auto-update (packaged non-Store builds only).
  initAutoUpdate(getMainWindow);
  // Put the window back if the platform minimised or restored it down while
  // the machine was locked or asleep — see window-state-guard.ts for why
  // this is a restoration rather than a prevention.
  initWindowStateGuard(getMainWindow);
  // Screenshot deterrence. Content protection itself is applied per-window by
  // hardenWindow; this wires the focus-scoped capture-key registration and
  // routes a detected attempt to the renderer's toast — read screenshot-guard.ts's
  // own header before treating this as a guarantee (it is not one on Linux,
  // and not one against a phone camera anywhere).
  initScreenshotGuard((chord, recorded, route) => {
    // `recorded` travels with the notice so the renderer reports the attempt
    // to the server only when main could not.
    deps.sendToMain("security:screenshot-blocked", { chord, recorded, route });
  });
}
