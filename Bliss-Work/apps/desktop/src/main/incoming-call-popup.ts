import { mainT } from "./i18n";

export interface IncomingCallPopup {
  title: string;
  body: string;
  /** Windows only: both must be set together for the OS to draw a header
   *  above the toast (see NotificationConstructorOptions.groupTitle) — the
   *  one piece of native chrome this toast can carry actual BlissWork
   *  branding in, short of a custom toastXml template. */
  groupId: string;
  groupTitle: string;
  actions: { type: "button"; text: string }[];
}

/**
 * The content for a ringing 1:1 call's native toast — everything worth
 * getting right and testing about it, as distinct from the three lines in
 * main/index.ts that actually touch `Notification` (the app icon included:
 * that comes from assets.ts's `appIcon()`, a `NativeImage`, which is a
 * different kind of thing to unit-test than the plain data this returns; see
 * notification-raise.ts's `raise` for the same split on the generic-event popup).
 *
 * The plain, default (non-toastXml) Windows toast has exactly one image slot
 * — already spent here on the BlissWork mark — so a second, per-caller
 * avatar image is a genuine native-notification limitation, not an oversight:
 * showing one would mean either replacing the branding image with it (a
 * worse trade) or hand-building the toast's full XML, which would also have
 * to reimplement the `action` event's index-based accept/reject wiring
 * in main/index.ts that this is deliberately not disturbing. The caller's
 * name carries their identity instead, exactly as it does today.
 *
 * "Decline" (not "Reject") to read the same as the in-app incoming-call
 * button (callRoom.json's callUi.decline) — the two are the same action on
 * two different surfaces, and calling it something else here is the kind of
 * needless inconsistency a viewer should not have to notice.
 */
export function incomingCallPopup(caller: string, media: "audio" | "video"): IncomingCallPopup {
  return {
    title: caller,
    // A leading glyph is the one call/video indicator a plain-text Windows
    // toast body can carry without a custom template — Windows 10/11 render
    // emoji in notification text natively, no image asset required.
    body: media === "video" ? mainT("notifications.incomingVideoCall") : mainT("notifications.incomingVoiceCall"),
    groupId: "blisswork-calls",
    groupTitle: mainT("notifications.brand"),
    actions: [
      { type: "button", text: mainT("notifications.accept") },
      { type: "button", text: mainT("notifications.decline") },
    ],
  };
}
