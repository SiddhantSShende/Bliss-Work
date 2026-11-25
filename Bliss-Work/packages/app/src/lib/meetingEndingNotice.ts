/**
 * The "your meeting ends in 10 minutes" notice.
 *
 * The SERVER decides when it is due (messaging-svc's call sweeper, measured from
 * the call's scheduled end) and tells everyone in the call with `call.ending_soon`.
 * This module only shows it, and makes sure it is shown ONCE per meeting end time:
 *
 *  - the dedupe key is `callId:endsAt`, so a repeat delivery, a React re-render, a
 *    reconnect replay or the joiner reconcile (useMeetingEndingNotice) can all call
 *    `showMeetingEndingNotice` freely, and a meeting whose end time MOVES warns
 *    again for the new end, never the old one;
 *  - the key is also written to localStorage, so a second tab or window of the same
 *    browser profile stays quiet (sonner's own id only dedupes within one page).
 *    Storage can be blocked or throw; then only the per-page dedupe applies.
 *
 * The toast itself is the app's ordinary sonner toast: top-right, gone after 5s at
 * most, no close button to press, never modal, so it cannot cover the call controls
 * (bottom bar) or touch the media.
 */
import { toast } from "sonner";
import i18n from "../i18n";

/** Warn when this much is left; mirrors messaging-svc's store.EndingWarnWindow. */
export const ENDING_WARN_MS = 10 * 60_000;
/** On screen for at most this long (the requirement is "5 seconds or less"). */
export const ENDING_TOAST_MS = 4_500;

const STORAGE_PREFIX = "bw:ending-notice:";
/** Old keys are worthless once the meeting is over; this bounds the storage. */
const STORAGE_TTL_MS = 6 * 60 * 60_000;

const shownHere = new Set<string>();

export const endingNoticeKey = (callId: string, endsAt: string) => `${callId}:${endsAt}`;

/** Claim the right to show `key`. True exactly once per key per browser profile. */
function claim(key: string): boolean {
  if (shownHere.has(key)) return false;
  shownHere.add(key);
  try {
    const now = Date.now();
    const slot = STORAGE_PREFIX + key;
    const prior = Number(window.localStorage.getItem(slot));
    if (prior && now - prior < STORAGE_TTL_MS) return false;
    window.localStorage.setItem(slot, String(now));
    // Opportunistic cleanup of stale keys from earlier meetings.
    for (let i = window.localStorage.length - 1; i >= 0; i--) {
      const k = window.localStorage.key(i);
      if (k?.startsWith(STORAGE_PREFIX) && now - Number(window.localStorage.getItem(k)) > STORAGE_TTL_MS) {
        window.localStorage.removeItem(k);
      }
    }
  } catch {
    /* storage unavailable: the per-page dedupe above still holds */
  }
  return true;
}

/** Show the notice for this call's end time unless it has already been shown.
 *  Returns whether a toast was raised. A call that is already over (or has no
 *  end) never raises one. */
export function showMeetingEndingNotice(opts: {
  callId: string;
  endsAt: string;
  title?: string;
  now?: number;
}): boolean {
  const end = Date.parse(opts.endsAt);
  const now = opts.now ?? Date.now();
  if (!Number.isFinite(end) || end <= now) return false;
  const key = endingNoticeKey(opts.callId, opts.endsAt);
  if (!claim(key)) return false;
  toast(i18n.t("meetings:endingSoon.message"), {
    id: key,
    position: "top-right",
    duration: ENDING_TOAST_MS,
    closeButton: false,
    description: opts.title?.trim() || undefined,
  });
  return true;
}

/** Test seam: forget what has been shown. */
export function resetMeetingEndingNoticesForTests() {
  shownHere.clear();
  try {
    for (let i = window.localStorage.length - 1; i >= 0; i--) {
      const k = window.localStorage.key(i);
      if (k?.startsWith(STORAGE_PREFIX)) window.localStorage.removeItem(k);
    }
  } catch {
    /* ignore */
  }
}
