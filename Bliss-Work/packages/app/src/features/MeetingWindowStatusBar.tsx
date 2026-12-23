import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Mic, MicOff, PhoneOff } from "lucide-react";
import { useRuntime } from "../lib/runtime";
import { useCallDuration } from "../lib/callTimer";
import type { MeetingWindowStatus } from "../platform";

/**
 * The main window's own view of a meeting running in its separate window
 * (see main/meeting-window-manager.ts) — title, elapsed time, mic state, and
 * a hang-up button. No video: LiveKit `Track` objects live in the OTHER
 * window's renderer process and cannot cross the boundary — see
 * useMeetingPiP's own note on why Picture-in-Picture needs no such bridge
 * (it stays inside the SAME renderer that owns the track; this bar is a
 * different problem entirely). Renders nothing unless Electron has actually
 * told us a meeting is running elsewhere.
 */
export function MeetingWindowStatusBar() {
  const { t } = useTranslation("meetings");
  const { config } = useRuntime();
  const [status, setStatus] = useState<MeetingWindowStatus | null>(null);

  useEffect(() => {
    if (!config.onMeetingWindowStatus) return;
    return config.onMeetingWindowStatus(setStatus);
  }, [config]);

  useEffect(() => {
    if (!config.onMeetingWindowClosed) return;
    return config.onMeetingWindowClosed((callId) => {
      setStatus((s) => (s?.callId === callId ? null : s));
    });
  }, [config]);

  const duration = useCallDuration(status?.startedAt);

  if (!status) return null;

  return (
    <div className="fixed bottom-4 left-1/2 z-[90] flex -translate-x-1/2 items-center gap-3 rounded-pill border border-border bg-surface/95 px-4 py-2 shadow-card backdrop-blur">
      {/* The title and timer are the way back INTO the meeting. The id is the
          one this pill was built from (status.callId, pushed by that meeting's own
          window), never anything looked up by title or "latest": the window
          manager focuses the window already open for exactly this call, so it
          cannot land on a different or earlier meeting. The pill exists only while
          that window is live, so there is no scheduled/ended state to handle here
          — a window that closes clears the pill (onMeetingWindowClosed above). */}
      <button
        type="button"
        onClick={() => config.openMeetingWindow?.(status.callId)}
        title={t("statusBar.openMeeting")}
        aria-label={`${t("statusBar.openMeeting")}: ${status.title}`}
        className="-ml-2 flex cursor-pointer items-center gap-3 rounded-pill px-2 py-1 transition-colors hover:bg-surface-2 focus-visible:bg-surface-2"
      >
        <span className="max-w-[12rem] truncate text-sm font-medium text-fg">{status.title}</span>
        {duration && <span className="text-xs text-muted">{duration}</span>}
      </button>
      {status.micOn ? (
        <Mic size={14} className="text-fg" aria-label={t("statusBar.micOn")} />
      ) : (
        <MicOff size={14} className="text-muted" aria-label={t("statusBar.micOff")} />
      )}
      <button
        type="button"
        onClick={() => config.hangUpMeetingWindow?.(status.callId)}
        title={t("statusBar.leaveMeeting")}
        aria-label={t("statusBar.leaveMeeting")}
        className="flex h-7 w-7 items-center justify-center rounded-full bg-danger text-danger-fg transition-colors hover:brightness-110"
      >
        <PhoneOff size={13} />
      </button>
    </div>
  );
}
