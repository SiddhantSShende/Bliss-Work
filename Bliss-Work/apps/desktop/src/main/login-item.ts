import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { app } from "electron";

/**
 * Start-at-login, per platform.
 *
 * Windows registers a Run-key entry carrying `--auto-start`, and that argument
 * is how the app learns it was started at login. macOS 13+ registers the app
 * with SMAppService instead, which has no per-item arguments and no "open
 * hidden" flag: the app is launched plainly, and only Electron's
 * `wasOpenedAtLogin` says it was the login item that did it. Without that, every
 * login on a modern Mac pops the main window open in the user's face.
 *
 * macOS also lets the user remove the item in System Settings → General → Login
 * Items. Re-registering on every launch (as Windows does) would silently undo
 * that choice the next time they open the app, so a Mac registers once and then
 * leaves the setting to the user.
 */

const MARKER = "login-item-registered";

function markerPath(): string {
  return join(app.getPath("userData"), MARKER);
}

/** Whether to call setLoginItemSettings on this launch. Windows/Linux: always, as before. */
export function shouldRegisterLoginItem(platform: NodeJS.Platform, registeredBefore: boolean): boolean {
  return platform !== "darwin" || !registeredBefore;
}

/** Whether this launch came from the login item. */
export function wasStartedAtLogin(
  argv: readonly string[],
  platform: NodeJS.Platform,
  wasOpenedAtLogin: boolean,
): boolean {
  return argv.includes("--auto-start") || (platform === "darwin" && wasOpenedAtLogin);
}

export function hasRegisteredLoginItem(): boolean {
  return existsSync(markerPath());
}

/** Best effort: failing to write only means one more (idempotent) registration next launch. */
export function rememberLoginItemRegistered(): void {
  try {
    mkdirSync(dirname(markerPath()), { recursive: true });
    writeFileSync(markerPath(), "1", "utf8");
  } catch {
    /* nothing more to do */
  }
}
