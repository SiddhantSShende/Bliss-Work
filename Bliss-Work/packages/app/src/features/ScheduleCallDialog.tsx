import { useMemo, useState } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Video, Phone, Calendar, Clock } from "lucide-react";
import { toast } from "sonner";
import { useTranslation } from "react-i18next";
import { Button } from "@taskboard/ui";
import type { CallDTO } from "@taskboard/shared";
import { useRuntime } from "../lib/runtime";
import { qk } from "../lib/queryBridge";
import { meetingLimitErrorMessage, meetingLimitMessage } from "../lib/meetingLimits";
import { useMeetingLimits } from "./useMeetingLimits";

/** Where the dialog is being opened from, which decides what it can offer.
 *
 *  A channel call gets no invite-link control at all — not disabled, ABSENT.
 *  The channel is the guest list, so a link would be a second, competing answer
 *  to "who may be here", and the server rejects minting one anyway.
 *
 *  `direct` always needs a time. Ringing a chat right now is the call button
 *  in the header, so the only thing left for this dialog to arrange there is
 *  a later one.
 *
 *  Meetings have their own dedicated popup now — see features/
 *  NewMeetingDialog.tsx and its own doc comment for why that shape (two
 *  independently-labeled date+time fields, a predominantly-white card
 *  matching the product's reference design) no longer fits as a third
 *  branch of this component.
 */
type Scope =
  | { kind: "channel"; channelId: string }
  | { kind: "direct"; peerId: string; peerName: string };

/** How long the call is expected to run.
 *
 *  The server ENDS the call when this elapses, which is the point: a meeting
 *  whose organiser closed their laptop rather than pressing End used to stay
 *  live indefinitely, and everyone still on its roster went on being shown to
 *  their colleagues as "Busy". The organiser picks the length here rather than
 *  the product guessing one.
 *
 *  "No end time" is offered deliberately for the rare call that genuinely runs
 *  until people leave — an all-day room. Those still close when the last
 *  participant disconnects; they simply have no clock on them.
 *
 *  Keys into `schedule.durations.*`, resolved to labels inside the component
 *  (via useMemo below) since the labels themselves are translated. */
const DURATION_KEYS: { key: string; minutes: number }[] = [
  { key: "m15", minutes: 15 },
  { key: "m30", minutes: 30 },
  { key: "h1", minutes: 60 },
  { key: "h2", minutes: 120 },
  { key: "h3", minutes: 180 },
  { key: "noEnd", minutes: 0 },
];

/** Matches the server's own default (defaultCallMinutes in calls.go), so the
 *  form shows what would happen if it sent nothing. */
const DEFAULT_MINUTES = 60;

/** Turns a datetime-local value into the RFC3339 the API wants, or undefined
 *  for "start now". datetime-local has no zone, so it is interpreted in the
 *  viewer's timezone — which is what someone picking a time means. */
function toRFC3339(local: string): string | undefined {
  if (!local) return undefined;
  const d = new Date(local);
  return Number.isNaN(d.getTime()) ? undefined : d.toISOString();
}

export function ScheduleCallDialog({
  scope,
  onClose,
  onStarted,
}: {
  scope: Scope;
  onClose: () => void;
  /** Fired when the call exists and should be opened immediately. */
  onStarted?: (call: CallDTO) => void;
}) {
  const { t, i18n } = useTranslation("meetings");
  const { api } = useRuntime();
  const qc = useQueryClient();
  const [title, setTitle] = useState("");
  const [media, setMedia] = useState<"audio" | "video">("video");
  const [when, setWhen] = useState("");
  const [minutes, setMinutes] = useState(DEFAULT_MINUTES);
  const [created, setCreated] = useState<CallDTO | null>(null);
  // The plan's cap, resolved by the server. Until it is known the picker shows
  // what it always showed (minus 3h) and the server still has the last word.
  const limits = useMeetingLimits();
  const maxMinutes = limits?.maxMinutes;
  const DURATIONS = useMemo(
    () =>
      DURATION_KEYS.filter((d) =>
        // "No end time" is a length like any other now: the server turns it into the plan's
        // maximum, so it is not offered once the maximum is known. 3h only exists on a plan that has it.
        maxMinutes === undefined ? d.minutes !== 180 : d.minutes > 0 && d.minutes <= maxMinutes,
      ).map((d) => ({ label: t(`schedule.durations.${d.key}`), minutes: d.minutes })),
    [t, maxMinutes],
  );

  const create = useMutation({
    mutationFn: async () => {
      const at = toRFC3339(when);
      const body = { title: title.trim(), media, scheduledAt: at, durationMinutes: minutes };
      if (scope.kind === "channel") return api.scheduleChannelCall(scope.channelId, body);
      // The submit control is disabled without a time in this scope, so `at`
      // is present by the time this runs.
      return api.scheduleDirectCall(scope.peerId, { ...body, scheduledAt: at! });
    },
    onSuccess: (call) => {
      void qc.invalidateQueries({ queryKey: qk.calls });
      if (scope.kind === "channel") {
        void qc.invalidateQueries({ queryKey: qk.channelCalls(scope.channelId) });
      }
      setCreated(call);
      // "Meet now" should not make you click twice.
      if (!when && onStarted) onStarted(call);
    },
    onError: (err) => toast.error(meetingLimitErrorMessage(t, err) ?? t("schedule.error")),
  });

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/40 p-4">
      <div className="w-full max-w-md rounded-2xl bg-surface p-5 shadow-card">
        <h2 className="mb-1 text-lg font-semibold text-fg">
          {scope.kind === "channel" ? t("schedule.titleChannel") : t("schedule.titleDirect")}
        </h2>
        <p className="mb-4 text-xs text-muted">
          {scope.kind === "channel"
            ? t("schedule.descriptionChannel")
            : t("schedule.descriptionDirect", { peerName: scope.peerName })}
        </p>

        {!created ? (
          <div className="flex flex-col gap-3">
            <label className="flex flex-col gap-1">
              <span className="text-xs font-medium text-muted">{t("schedule.titleLabel")}</span>
              <input
                value={title}
                onChange={(e) => setTitle(e.target.value)}
                maxLength={200}
                placeholder={scope.kind === "channel" ? t("schedule.placeholderChannel") : t("schedule.placeholderDirect")}
                className="rounded-lg border border-border-strong bg-surface-2 px-3 py-2 text-sm text-fg outline-none focus:border-accent-ink"
              />
            </label>

            <div className="flex flex-col gap-1">
              <span className="text-xs font-medium text-muted">{t("schedule.typeLabel")}</span>
              <div className="flex gap-2">
                <Button
                  variant={media === "video" ? "primary" : "ghost"}
                  size="sm"
                  onClick={() => setMedia("video")}
                >
                  <Video size={14} /> {t("schedule.video")}
                </Button>
                <Button
                  variant={media === "audio" ? "primary" : "ghost"}
                  size="sm"
                  onClick={() => setMedia("audio")}
                >
                  <Phone size={14} /> {t("schedule.audio")}
                </Button>
              </div>
            </div>

            <label className="flex flex-col gap-1">
              <span className="text-xs font-medium text-muted">
                {t("schedule.whenLabel")}{" "}
                <span className="font-normal">
                  {scope.kind === "direct" ? t("schedule.whenRequired") : t("schedule.whenOptional")}
                </span>
              </span>
              <div className="relative">
                <span className="pointer-events-none absolute left-2.5 top-1/2 flex -translate-y-1/2 items-center gap-1 text-fg">
                  <Calendar size={14} />
                  <Clock size={14} />
                </span>
                <input
                  type="datetime-local"
                  value={when}
                  onChange={(e) => setWhen(e.target.value)}
                  className="w-full rounded-lg border border-border-strong bg-surface-2 py-2 pl-12 pr-3 text-sm text-fg outline-none focus:border-accent-ink"
                />
              </div>
            </label>

            <div className="flex flex-col gap-1">
              <span className="text-xs font-medium text-muted">
                {t("schedule.lengthLabel")}{" "}
                <span className="font-normal">{t("schedule.lengthHint")}</span>
              </span>
              {maxMinutes !== undefined && (
                <span className="text-xs text-muted">{meetingLimitMessage(t, maxMinutes)}</span>
              )}
              <div className="flex flex-wrap gap-2">
                {DURATIONS.map((d) => (
                  <Button
                    key={d.minutes}
                    variant={minutes === d.minutes ? "primary" : "ghost"}
                    size="sm"
                    onClick={() => setMinutes(d.minutes)}
                  >
                    {d.label}
                  </Button>
                ))}
              </div>
            </div>

            <div className="mt-2 flex justify-end gap-2">
              <Button variant="ghost" size="sm" onClick={onClose}>
                {t("schedule.cancel")}
              </Button>
              <Button
                size="sm"
                onClick={() => create.mutate()}
                disabled={create.isPending || (scope.kind === "direct" && !when)}
              >
                {when || scope.kind === "direct" ? t("schedule.submitSchedule") : t("schedule.submitStartNow")}
              </Button>
            </div>
          </div>
        ) : (
          <div className="flex flex-col gap-3">
            <div className="rounded-lg bg-surface-2 px-3 py-2 text-sm text-fg">
              {created.title || t("schedule.untitled")}
              <div className="text-xs text-muted">
                {created.scheduledAt
                  ? new Date(created.scheduledAt).toLocaleString(i18n.language)
                  : t("schedule.startedNow")}
                {created.endsAt && t("schedule.endsAt", { time: new Date(created.endsAt).toLocaleTimeString(i18n.language) })}
              </div>
            </div>

            <div className="mt-1 flex justify-end gap-2">
              <Button variant="ghost" size="sm" onClick={onClose}>
                {t("schedule.done")}
              </Button>
              {onStarted && (
                <Button size="sm" onClick={() => onStarted(created)}>
                  {t("schedule.joinNow")}
                </Button>
              )}
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
