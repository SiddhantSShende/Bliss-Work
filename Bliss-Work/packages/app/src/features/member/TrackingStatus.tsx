import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Eye, EyeOff } from "lucide-react";
import { useRuntime } from "../../lib/runtime";
import { TRACKING_SETTINGS_KEY } from "../TrackingSettingsCard";

/**
 * Whether activity measurement is on for you, what it can see on THIS device,
 * and what it never records. The transparency half of the cursor-activity
 * feature: the same facts the engine acts on (the org's switch, and whether this
 * host reads the OS counter or only its own window), stated where people look
 * to see what is recorded about them.
 */
export function TrackingStatus() {
  const { t } = useTranslation("activityMeasurement");
  const { api, config } = useRuntime();
  const { data, isLoading } = useQuery({
    queryKey: TRACKING_SETTINGS_KEY,
    queryFn: () => api.trackingSettings(),
    staleTime: 60_000,
  });

  const on = data?.enabled ?? true;
  const text = isLoading
    ? t("status.loading")
    : !on
      ? t("status.off")
      : config.readOsInput
        ? t("status.onComputer")
        : t("status.onWindow");

  return (
    <section className="space-y-1.5 rounded-xl border border-border/60 p-4 text-sm" aria-live="polite">
      <h3 className="flex items-center gap-2 font-semibold text-fg">
        {on ? <Eye size={15} /> : <EyeOff size={15} />} {t("status.title")}
        {!isLoading && (
          <span
            aria-hidden
            className={`ml-1 inline-block h-2 w-2 rounded-full ${on ? "bg-success" : "bg-muted"}`}
          />
        )}
      </h3>
      <p className="leading-relaxed text-muted">{text}</p>
      <p className="text-xs leading-relaxed text-muted">{t("status.neverRecorded")}</p>
    </section>
  );
}
