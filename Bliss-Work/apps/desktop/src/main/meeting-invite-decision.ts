export interface MeetingInvite {
  callId: string;
  title: string;
  organizer: string;
  /** An ad-hoc call (a 1:1 growing into, or already, a conference) — not a
   *  Meeting. Lets the popup's OS-level window title say "call" rather than
   *  "meeting", a separate string from the body text `title` already covers. */
  adhoc?: boolean;
  /** The call's own actual media type, present only when `adhoc` is true —
   *  the popup's single Accept action joins with this, never a device
   *  choice re-offered to the recipient. */
  media?: "video" | "voice";
  /** True once a real call.ring has fired for this invite — see
   *  PlatformConfig.showMeetingInvitePopup's own doc comment. Lets the popup
   *  offer a real Decline for a MEETING/CHANNEL invite too, not just ad-hoc,
   *  and use the longer ring backstop instead of the short FYI timeout. */
  ringing?: boolean;
}

/** What the manager's own bookkeeping looks like as plain data — the same
 *  "convert Electron state to plain data first" split notifier.ts uses
 *  between windowStateOf() and the pure shouldNotify(). `current` is null
 *  both when nothing is showing AND when the window that was showing it has
 *  since crashed/closed, so callers derive it from a live isDestroyed()
 *  check rather than from bookkeeping alone. */
export interface InviteBookkeeping {
  current: string | null;
  announced: ReadonlySet<string>;
}

export type InviteAction = "open" | "update" | "ignore";

/**
 * Pure decision for `show()`: given what is already on screen and what has
 * ever been announced, what should a newly-arrived invite for `callId` do?
 * No Electron calls in here — see MeetingInviteManager.show() for the few
 * lines that act on the answer. Split out purely for testability, matching
 * notifier.ts's popupFor/shouldNotify split.
 */
export function decideInviteAction(book: InviteBookkeeping, callId: string): InviteAction {
  if (book.current === callId) return "update";
  if (book.announced.has(callId)) return "ignore";
  return "open";
}
