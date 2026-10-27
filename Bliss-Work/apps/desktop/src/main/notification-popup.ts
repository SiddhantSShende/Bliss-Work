import { readablePrefix } from "@taskboard/app/chatEnvelope";
import { mainT } from "./i18n";

/** A realtime event as it comes off the wire — untrusted, loosely shaped. */
type WireEvent = Record<string, unknown>;

export interface Popup {
  notificationId: string;
  title: string;
  body: string;
}

/** Longest body we put in a popup. Every OS truncates; this makes it ours. */
const MAX_BODY = 180;

/**
 * The readable half of a message body.
 *
 * Message bodies can carry a structured attachment envelope after a sentinel
 * byte. Printing one verbatim puts raw JSON in a desktop notification, so this
 * goes through the same `readablePrefix` the app and the pinned-chat window
 * use — one definition of "what this message says", not three.
 */
function preview(body: string): string {
  const text = readablePrefix(body);
  if (!text) return mainT("notifications.attachment");
  return text.length > MAX_BODY ? `${text.slice(0, MAX_BODY - 1).trimEnd()}…` : text;
}

/** Split a "<attribution>: <rest>" notification text at its first ": ", or
 *  null when the text carries no attribution prefix. */
function splitAttribution(text: string): { attribution: string; rest: string } | null {
  const i = text.indexOf(": ");
  return i > 0 ? { attribution: text.slice(0, i), rest: text.slice(i + 2) } : null;
}

/**
 * The popup for one realtime event, or null when it does not deserve one.
 *
 * `meId` is the signed-in user id. It is load-bearing rather than defensive:
 * the gateway routes a DM to BOTH parties so the sender's other devices stay in
 * sync, so without it the app would pop a notification for every message the
 * user themselves sent.
 *
 * Only persisted notification.created records are eligible. The bell and the
 * native popup therefore name the same server-owned row instead of each
 * independently turning the underlying message event into an alert.
 */
export function popupFor(event: unknown, meId: string | null): Popup | null {
  if (!event || typeof event !== "object") return null;
  const e = event as WireEvent;
  const str = (k: string): string => (typeof e[k] === "string" ? (e[k] as string) : "");

  switch (e.type) {
    case "notification.created": {
      if (!meId || str("recipientId") !== meId) return null;
      const notificationId = str("notificationId");
      const kind = str("kind");
      const text = str("text");
      if (!notificationId || !text) return null;

      if (kind === "DM_MESSAGE") {
        const split = splitAttribution(text);
        return split
          ? { notificationId, title: split.attribution, body: preview(split.rest) }
          : { notificationId, title: mainT("notifications.newMessage"), body: preview(text) };
      }
      if (kind === "CHANNEL_MESSAGE") {
        const split = splitAttribution(text);
        if (split) {
          const channelMarker = split.attribution.indexOf(" in #");
          return {
            notificationId,
            title: channelMarker > 0 ? split.attribution.slice(0, channelMarker) : split.attribution,
            body: `${channelMarker > 0 ? `#${split.attribution.slice(channelMarker + 5)}: ` : ""}${preview(split.rest)}`,
          };
        }
      }
      const title = kind.startsWith("TASK_")
        ? mainT("notifications.taskUpdate")
        : kind.startsWith("MEETING_")
          ? mainT("notifications.meeting")
        : kind.startsWith("CHANNEL_")
          ? mainT("notifications.channelUpdate")
          : mainT("notifications.brand");
      return { notificationId, title, body: preview(text) };
    }
    // call.started / call.waiting / call.ring deliberately have NO case here.
    // They already get their own dedicated, always-on-top popup window (see
    // main/meeting-invite-manager.ts, driven by IncomingMeetingNotice on the
    // renderer side) regardless of whether this window is focused — routing
    // them through this generic OS-Notification path too was the exact
    // duplicate-popup bug: both would fire for the same event whenever the
    // main window was visible-but-unfocused.
    default:
      return null;
  }
}
