import { ipcRenderer } from "electron";

/** Emitted when the app is opened via a taskboard:// invite deep-link. */
export const onInviteDeepLink = (cb: (token: string) => void) => {
  const handler = (_: unknown, token: string) => cb(token);
  ipcRenderer.on("deeplink:invite", handler);
  return () => ipcRenderer.removeListener("deeplink:invite", handler);
};

/** Emitted when the app is opened via a taskboard:// meeting join deep-link
 *  (the browser landing page at /join hands off to this when it can). */
export const onMeetingDeepLink = (cb: (token: string) => void) => {
  const handler = (_: unknown, token: string) => cb(token);
  ipcRenderer.on("deeplink:meeting", handler);
  return () => ipcRenderer.removeListener("deeplink:meeting", handler);
};

/** Emitted when the user picks "Preferences…" (Cmd+,) from the macOS app menu. */
export const onOpenSettings = (cb: () => void) => {
  const handler = () => cb();
  ipcRenderer.on("menu:open-settings", handler);
  return () => ipcRenderer.removeListener("menu:open-settings", handler);
};

/** Emitted when the user clicks an OS notification: which notification, and the
 *  in-app route it leads to (null when it leads nowhere). Same channel name as
 *  main/notification-open.ts's OPEN_ROUTE_CHANNEL (preload cannot import from
 *  main). The renderer re-validates both before acting. */
export const onNotificationClick = (cb: (click: { notificationId: string; path: string | null }) => void) => {
  const handler = (_: unknown, click: { notificationId: string; path: string | null }) => cb(click);
  ipcRenderer.on("notification:open-route", handler);
  return () => ipcRenderer.removeListener("notification:open-route", handler);
};

/** Emitted when the sticky overlay's Chat button is clicked: the sticky
 *  window has no router of its own, so it asks main to forward this to the
 *  main window instead. Same channel name as main/task-chat-open.ts's
 *  TASK_CHAT_OPEN_CHANNEL (preload cannot import from main). */
export const onTaskChatOpen = (cb: (open: { taskId: string }) => void) => {
  const handler = (_: unknown, open: { taskId: string }) => cb(open);
  ipcRenderer.on("task:open-chat", handler);
  return () => ipcRenderer.removeListener("task:open-chat", handler);
};
