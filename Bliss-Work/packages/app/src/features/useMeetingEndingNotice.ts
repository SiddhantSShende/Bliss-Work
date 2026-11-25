import { useEffect } from "react";
import { ENDING_WARN_MS, showMeetingEndingNotice } from "../lib/meetingEndingNotice";

/**
 * Reconciles the "10 minutes left" notice for someone who is IN the call room.
 *
 * The server pushes `call.ending_soon` when the end comes within ten minutes, but
 * a push cannot reach a person who joins afterwards, or whose socket was down at
 * that moment. This runs off the call row the room already keeps fresh (it is
 * refetched on reconnect and on every call event), whose `endsAt` is the server's
 * scheduled end — the source of truth, not a timer started when the page loaded.
 * It is idempotent with the pushed event (same `callId:endsAt` key), so the two
 * can never show it twice, and a moved end time simply has a new key.
 *
 * Policy for joining late: someone who joins with less than ten minutes left
 * gets the notice once, on joining. Nothing for a call with no end, a call that
 * is not LIVE (cancelled / ended), or one already past its end.
 */
export function useMeetingEndingNotice(
  call: { id: string; title?: string | null; status: string; endsAt?: string | null },
  inRoom: boolean,
) {
  const { id, title, status, endsAt } = call;
  useEffect(() => {
    if (!inRoom || status !== "LIVE" || !endsAt) return;
    const end = Date.parse(endsAt);
    if (!Number.isFinite(end)) return;
    const remaining = end - Date.now();
    if (remaining > 0 && remaining <= ENDING_WARN_MS) {
      showMeetingEndingNotice({ callId: id, endsAt, title: title ?? undefined });
    }
  }, [id, title, status, endsAt, inRoom]);
}
