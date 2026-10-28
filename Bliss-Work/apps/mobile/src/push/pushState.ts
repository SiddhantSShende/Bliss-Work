/**
 * Whether server push is currently delivering to THIS install — true only after this process
 * registered a valid FCM token with the backend and notification permission is granted.
 *
 * It exists to stop one message being announced twice. While the app is backgrounded but its
 * websocket is still alive, the app used to draw its own local notification from the socket
 * event; with push working, the system tray already shows the server's push for the same
 * message. The local path therefore stands down in the background once this is true (it stays
 * the only path when push is unavailable: no permission, no Firebase file, offline at launch).
 */
let delivering = false;

export function setPushDelivering(value: boolean): void {
  delivering = value;
}

export function isPushDelivering(): boolean {
  return delivering;
}
