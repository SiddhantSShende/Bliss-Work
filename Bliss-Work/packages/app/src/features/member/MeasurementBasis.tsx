import { useTranslation } from "react-i18next";
import { Gauge } from "lucide-react";
import type { ActivitySummaryDTO } from "@taskboard/shared";
import { formatMs } from "../../i18n/format";
import { SectionCard } from "./MemberAnalyticsParts";

/** The sources in the order a reader should meet them: the primary one first. */
const SOURCE_ORDER = ["cursor_primary", "server_meeting", "legacy_os", "legacy_renderer", "server_derived", "legacy_unreconciled"];

/**
 * How the numbers on this page were measured, and how much each source
 * contributed. Additive: a server that does not send the cursor-primary fields
 * gives `measurement: "legacy"` and this shows only the one-line explanation.
 *
 * It states what the measurement is and is not. Input activity says when
 * someone was at a keyboard or mouse; it is not a productivity score, and
 * "active, not tied to a task" is never presented as a shortfall.
 */
export function MeasurementBasisCard({ data }: { data: ActivitySummaryDTO }) {
  const { t, i18n } = useTranslation("activityMeasurement");
  const measurement = data.measurement ?? "legacy";
  const reconciled = measurement !== "legacy";
  const rows: { key: string; label: string; ms: number; hint?: string }[] = [
    { key: "active", label: t("states.active"), ms: data.totalActiveMs },
    { key: "idle", label: t("states.idle"), ms: data.totalIdleMs },
    { key: "away", label: t("states.away"), ms: data.totalAwayMs ?? 0, hint: t("hints.away") },
    { key: "meeting", label: t("states.meeting"), ms: data.totalMeetingMs ?? 0, hint: t("hints.meeting") },
    { key: "unknown", label: t("states.unknown"), ms: data.totalUnknownMs ?? 0, hint: t("hints.unknown") },
  ];
  const indicators = data.anomalies ?? [];
  const sources = [...(data.sourceBreakdown ?? [])].sort(
    (a, b) => SOURCE_ORDER.indexOf(a.source) - SOURCE_ORDER.indexOf(b.source),
  );

  return (
    <SectionCard icon={<Gauge size={17} />} title={t("basis.title")} hint={t(`basis.${measurement}`)}>
      {reconciled && (
        <div className="grid grid-cols-1 gap-x-8 gap-y-5 lg:grid-cols-2">
          <dl className="space-y-2.5">
            {rows.map((r) => (
              <div key={r.key} title={r.hint}>
                <div className="flex items-baseline justify-between gap-3 text-sm">
                  <dt className="text-fg">{r.label}</dt>
                  <dd className="tabular-nums text-muted">{formatMs(r.ms)}</dd>
                </div>
                {r.hint && r.ms > 0 && <p className="text-xs text-muted">{r.hint}</p>}
              </div>
            ))}
            {(data.totalTaskActiveMs ?? 0) > 0 && (
              <div className="mt-3 border-t border-border/60 pt-3 text-xs text-muted">
                <div className="flex justify-between gap-3">
                  <span>{t("task.onTask")}</span>
                  <span className="tabular-nums">{formatMs(data.totalTaskActiveMs ?? 0)}</span>
                </div>
                <div className="flex justify-between gap-3">
                  <span>{t("task.unattributed")}</span>
                  <span className="tabular-nums">{formatMs(data.totalUnattributedActiveMs ?? 0)}</span>
                </div>
              </div>
            )}
          </dl>

          {sources.length > 0 && (
            <div>
              <h5 className="mb-2.5 text-xs font-semibold uppercase tracking-wide text-muted">{t("sources.title")}</h5>
              <ul className="space-y-2">
                {sources.map((s) => (
                  <li key={s.source} className="flex items-baseline justify-between gap-3 text-sm">
                    <span className="min-w-0 text-fg">{sourceLabel(t, s.source)}</span>
                    <span className="shrink-0 tabular-nums text-muted">{formatMs(s.activeMs)}</span>
                  </li>
                ))}
              </ul>
            </div>
          )}
        </div>
      )}
      {indicators.length > 0 && (
        <div className="mt-5 rounded-lg border border-border/60 p-3" data-testid="activity-indicators">
          <h5 className="text-xs font-semibold text-fg">{t("indicators.title")}</h5>
          <p className="mb-2 mt-1 text-xs text-muted">{t("indicators.note")}</p>
          <ul className="space-y-1.5">
            {indicators.map((a) => (
              <li key={a.code} className="flex items-baseline justify-between gap-3 text-xs">
                <span className="min-w-0 text-fg">
                  {i18n.exists(`activityMeasurement:indicators.codes.${a.code}`) ? t(`indicators.codes.${a.code}`) : t("indicators.unknown")}
                  {valueText(a) && <span className="text-muted"> · {valueText(a)}</span>}
                </span>
                <span className="shrink-0 text-muted">
                  {t(`indicators.${a.level}`)} · {t("indicators.days", { days: a.days })}
                </span>
              </li>
            ))}
          </ul>
        </div>
      )}
      <p className={`text-xs text-muted ${reconciled || indicators.length > 0 ? "mt-5" : ""}`}>{t("basis.disclaimer")}</p>
    </SectionCard>
  );
}

/** Codes whose `value` is a duration; the rest are counts. */
const TIME_CODES = new Set(["continuous_active", "very_long_active_day", "active_without_connection", "late_bulk_delivery"]);

function valueText(a: { code: string; value: number }): string {
  return TIME_CODES.has(a.code) ? formatMs(a.value) : a.value > 1 ? String(a.value) : "";
}

function sourceLabel(t: (k: string) => string, source: string): string {
  return SOURCE_ORDER.includes(source) ? t(`sources.${source}`) : source;
}
