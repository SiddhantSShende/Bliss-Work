import { app, type BrowserWindow } from "electron";
import { createMainWindow } from "./windows";
import { checkOnWindowFocus } from "./updater";
import { logRendererLoadFailures } from "./renderer-load-log";
import type { ChatStickyManager } from "./chat-sticky-manager";

export interface MainWindowLifecycleDeps {
  isQuitting(): boolean;
  onSessionEnd(): void;
  chatSticky: ChatStickyManager;
}

/** More than this many renderer crashes in the window below means it is failing
 *  on load — stop respawning a hidden window in a loop. */
const MAX_RENDERER_RECOVERIES = 3;
const RENDERER_RECOVERY_WINDOW_MS = 5 * 60_000;
let rendererRecoveries: number[] = [];

let mainWindow: BrowserWindow | null = null;
let deps: MainWindowLifecycleDeps | null = null;

// macOS-only: with no visible window the app is tray-only, and a dock icon
// (plus Cmd+Tab entry) for a window that isn't there is confusing — hide it
// while tray-only, and restore it the moment a window becomes visible again.
// Windows/Linux have no dock, so `app.dock` is undefined there; electron
// types it as optional for that reason.
function hideDockIfDarwin(): void {
  if (process.platform === "darwin") app.dock?.hide();
}
function showDockIfDarwin(): void {
  if (process.platform === "darwin") app.dock?.show();
}

/** Must be called once, before createAndWireMainWindow/focusMain are used. */
export function initMainWindowLifecycle(d: MainWindowLifecycleDeps): void {
  deps = d;
}

export function getMainWindow(): BrowserWindow | null {
  return mainWindow;
}

function wireMainWindow(win: BrowserWindow): void {
  // Intercept close to keep running in the tray, so the widgets + WS survive
  // the window being dismissed. A real quit sets `quitting`.
  // Windows only, and it must be registered BEFORE the close handler below so
  // `quitting` is already set by the time the shutdown's close arrives —
  // otherwise the app hides itself instead of quitting, which is what made the
  // window appear to minimise when the machine was shut down.
  win.on("session-end", () => deps!.onSessionEnd());

  win.on("close", (e) => {
    if (!deps!.isQuitting()) {
      e.preventDefault();
      win.hide();
      hideDockIfDarwin();
    }
  });

  win.on("show", showDockIfDarwin);

  logRendererLoadFailures(win.webContents);

  win.webContents.on("render-process-gone", (_e, details) => {
    if (details.reason !== "clean-exit") recoverMainWindow(win);
  });

  // Task notes are NOT wired here: they never take focus and are not owned by
  // this window (see createStickyWindow), so they outlive it being minimised or
  // closed to the tray. Chat stickies are a separate feature with their own
  // (unchanged) always-behind behaviour.
  win.on("focus", () => {
    deps!.chatSticky.lowerZOrder();
    checkOnWindowFocus();
  });
  win.on("blur", () => {
    deps!.chatSticky.raiseZOrder();
  });
}

/** Create the main window and wire its lifecycle handlers, tracking it as the
 *  current one. Used for the first launch, a tray-icon relaunch (`activate`
 *  with no windows left) and the two recovery paths below. */
export function createAndWireMainWindow(startHidden = false): BrowserWindow {
  mainWindow = createMainWindow(startHidden);
  wireMainWindow(mainWindow);
  if (startHidden) hideDockIfDarwin();
  return mainWindow;
}

/**
 * The hidden main renderer is the session's only token refresher, so pins go
 * stale (never wrong) once it dies. Replace it, keeping the window hidden if the
 * user could not see it; it re-bootstraps the session from the stored refresh
 * token and hands the ws-process a fresh access token.
 */
function recoverMainWindow(dead: BrowserWindow): void {
  if (deps!.isQuitting() || dead !== mainWindow) return;
  const now = Date.now();
  rendererRecoveries = rendererRecoveries.filter((t) => now - t < RENDERER_RECOVERY_WINDOW_MS);
  if (rendererRecoveries.length >= MAX_RENDERER_RECOVERIES) {
    console.error("[main] main renderer keeps crashing — not recreating it again");
    return;
  }
  rendererRecoveries.push(now);
  console.error("[main] main renderer gone — recreating the window");
  const wasVisible = dead.isVisible();
  dead.destroy();
  createAndWireMainWindow(!wasVisible);
}

export function focusMain(): void {
  if (!mainWindow || mainWindow.isDestroyed()) {
    createAndWireMainWindow();
    return;
  }
  if (!mainWindow.isVisible()) mainWindow.show();
  if (mainWindow.isMinimized()) mainWindow.restore();
  mainWindow.focus();
}
