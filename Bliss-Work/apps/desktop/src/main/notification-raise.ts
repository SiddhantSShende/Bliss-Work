import { Notification } from "electron";
import type { Popup } from "./notification-popup";

/**
 * Popups that are on screen (or waiting in the OS notification centre). Electron
 * does not keep a Notification alive once its last reference is dropped, and on
 * Windows/macOS a garbage-collected one never fires `click` — the popup is still
 * visible but clicking it does nothing. So each one is held here until the OS
 * reports it is over.
 */
const livePopups = new Set<Notification>();

/** How many raised popups are still held (for tests). */
export function livePopupCount(): number {
  return livePopups.size;
}

/** Show one popup. `onClick` should bring the app forward. */
export function raise(popup: Popup, onClick: () => void): void {
  if (!Notification.isSupported()) return;
  const n = new Notification({ title: popup.title, body: popup.body });
  livePopups.add(n);
  const release = () => {
    livePopups.delete(n);
  };
  n.on("click", () => {
    release();
    onClick();
  });
  n.on("close", release);
  // On macOS, Electron 42 delivers through UNNotification: an unsigned build, or
  // a user who denied notifications in System Settings, ends up here with the
  // reason. The popup is simply not shown, so the reason is all there is to go on.
  n.on("failed", (_event, error) => {
    console.warn("[notifier] OS notification failed:", error);
    release();
  });
  n.show();
}
