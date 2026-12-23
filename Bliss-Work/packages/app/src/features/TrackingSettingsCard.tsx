import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Gauge } from "lucide-react";
import { Card } from "@taskboard/ui";
import { useRuntime } from "../lib/runtime";

/** Idle thresholds an admin may pick, in minutes. The server accepts 1–60 min; these are the useful steps. */
const MINUTES = [1, 2, 5, 10, 15, 30, 60] as const;
export const TRACKING_SETTINGS_KEY = ["telemetry", "tracking-settings"] as const;

/**
 * The workspace-wide switch and idle threshold for cursor-based activity
 * measurement (telemetry-svc PUT /telemetry/settings, org admins only — the
 * server enforces that; this card is only shown to them). Turning it off stops
 * new measurement for everyone; nothing already recorded is touched.
 */
export function TrackingSettingsCard() {
  const { t } = useTranslation("activityMeasurement");
  const { api } = useRuntime();
  const qc = useQueryClient();
  const { data } = useQuery({ queryKey: TRACKING_SETTINGS_KEY, queryFn: () => api.trackingSettings() });
  const save = useMutation({
    mutationFn: (next: { enabled: boolean; idleThresholdSeconds: number }) => api.updateTrackingSettings(next),
    onSuccess: (saved) => qc.setQueryData(TRACKING_SETTINGS_KEY, saved),
  });
  if (!data) return null;

  const minutes = Math.round(data.idleThresholdSeconds / 60);
  const options = MINUTES.includes(minutes as (typeof MINUTES)[number]) ? MINUTES : [...MINUTES, minutes].sort((a, b) => a - b);

  return (
    <Card className="space-y-3 p-5">
      <div className="flex items-start gap-3">
        <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-accent-soft text-accent-ink">
          <Gauge size={17} />
        </span>
        <div className="min-w-0">
          <h4 className="text-sm font-semibold text-fg">{t("admin.title")}</h4>
          <p className="text-xs text-muted">{t("admin.description")}</p>
        </div>
      </div>

      <div className="flex flex-wrap items-center gap-x-6 gap-y-3 text-sm">
        <label className="inline-flex items-center gap-2 text-fg">
          <input
            type="checkbox"
            checked={data.enabled}
            disabled={save.isPending}
            onChange={(e) => save.mutate({ enabled: e.target.checked, idleThresholdSeconds: data.idleThresholdSeconds })}
          />
          {t("admin.enabled")}
        </label>
        <label className="inline-flex items-center gap-2 text-fg">
          {t("admin.threshold")}
          <select
            className="rounded-lg border border-border-strong bg-surface px-2 py-1"
            value={minutes}
            disabled={!data.enabled || save.isPending}
            onChange={(e) => save.mutate({ enabled: data.enabled, idleThresholdSeconds: Number(e.target.value) * 60 })}
          >
            {options.map((m) => (
              <option key={m} value={m}>
                {t("admin.minutesOption", { minutes: m })}
              </option>
            ))}
          </select>
        </label>
      </div>

      {!data.enabled && <p className="text-xs text-muted">{t("admin.offNote")}</p>}
      <p className="text-xs text-muted" role="status">
        {save.isError ? t("admin.saveFailed") : save.isSuccess ? `${t("admin.saved")}. ${t("admin.propagation")}` : t("admin.propagation")}
      </p>
    </Card>
  );
}
