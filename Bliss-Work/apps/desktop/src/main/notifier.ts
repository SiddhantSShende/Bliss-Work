/**
 * OS notification popups for realtime events.
 *
 * ── The gap this closes ──────────────────────────────────────────────────────
 * The ws-process holds the WebSocket independently of any window, so events keep
 * arriving while the main window is hidden in the tray or minimised. Until now
 * every one of them was forwarded to the renderer and nowhere else — and a
 * hidden renderer's `sonner` toast is drawn inside a window nobody can see. A
 * user who closed the window was, in practice, unreachable: they found out
 * about a message the next time they opened the app.
 *
 * ── Why this must NOT fire when the app is in front of you ───────────────────
 * The in-app toast and the bell already cover that case, and an OS popup on top
 * of them is the same information twice — once in a panel that steals focus.
 * `shouldNotify` (./notification-window-state.ts) is the whole rule and it is
 * deliberately one expression: if the window exists, is visible, is not
 * minimised and has focus, the user is already looking at the app and gets
 * nothing here.
 *
 * ── Split by responsibility ──────────────────────────────────────────────────
 * ./notification-window-state.ts — is the app already in front of the user?
 * ./notification-popup.ts        — turn a wire event into popup title/body text.
 * ./notification-route.ts        — resolve a notification's in-app click target.
 * ./jwt-claims.ts                — best-effort decode of a JWT's `sub` claim.
 * ./notification-raise.ts        — the Electron `Notification` lifecycle.
 * ./incoming-call-popup.ts       — content for the ringing-call native toast.
 */
export { shouldNotify, windowStateOf, type WindowState } from "./notification-window-state";
export { popupFor, type Popup } from "./notification-popup";
export { notificationPathFor } from "./notification-route";
export { userIdFromToken } from "./jwt-claims";
export { raise, livePopupCount } from "./notification-raise";
export { incomingCallPopup, type IncomingCallPopup } from "./incoming-call-popup";
