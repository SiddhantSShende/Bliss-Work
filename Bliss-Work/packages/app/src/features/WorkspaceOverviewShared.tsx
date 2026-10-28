import { useTranslation } from "react-i18next";
import type { KpiTrendDTO, StatusBreakdownDTO } from "@taskboard/shared";

/** StatusDonut/StatusFlowChart's own vibrant, categorical status palette —
 *  deliberately NOT the shared STATUS_COLORS from TaskAnalyticsParts (which
 *  stays on its original muted mapping for every other analytics panel).
 *  completed/missed/ignored reuse the existing semantic --color-success/
 *  -danger/-muted tokens; acknowledged/sent/left get the three fixed
 *  --color-status-* tokens added to theme.css for this purpose (validated
 *  with the dataviz skill's palette validator for CVD separation and
 *  contrast against those three). ignored keeps the muted gray ("no further
 *  action"); left gets its own hue (--color-status-left) so the two are no
 *  longer visually indistinguishable in the donut/flow chart and legends. */
export const OVERVIEW_STATUS_COLORS: Record<keyof StatusBreakdownDTO, string> = {
  completed: "var(--color-success)",
  acknowledged: "var(--color-status-acknowledged)",
  sent: "var(--color-status-sent)",
  missed: "var(--color-danger)",
  ignored: "var(--color-muted)",
  left: "var(--color-status-left)",
};
export const STATUS_ORDER = Object.keys(OVERVIEW_STATUS_COLORS) as (keyof StatusBreakdownDTO)[];

export function pct(n: number, d: number): number {
  return d > 0 ? (n / d) * 100 : 0;
}

/** A rounded percentage-point delta, colored by whether that direction is
 *  good for THIS metric (e.g. a rising "Overdue" is bad, a rising
 *  "Completed" is good) — shared by the KPI cards and the project ranking's
 *  trend indicator so both read the same way. */
export function TrendDelta({
  deltaPct,
  goodDirection,
}: {
  deltaPct: number | null | undefined;
  goodDirection: "up" | "down";
}) {
  if (deltaPct == null) return null;
  const rounded = Math.round(deltaPct);
  const flat = rounded === 0;
  const good = !flat && (rounded > 0) === (goodDirection === "up");
  const color = flat ? "var(--color-muted)" : good ? "var(--color-success)" : "var(--color-danger)";
  const arrow = flat ? "→" : rounded > 0 ? "▲" : "▼";
  return (
    <span className="tabular-nums" style={{ color }}>
      {arrow} {Math.abs(rounded)}%
    </span>
  );
}

/** A KPI card's hint: the delta vs the immediately preceding, equal-length
 *  period, or an explicit "nothing to compare" note — never a fabricated 0%. */
export function KpiTrendHint({ kpi, goodDirection }: { kpi: KpiTrendDTO; goodDirection: "up" | "down" }) {
  const { t } = useTranslation("tasks");
  if (kpi.deltaPct == null) {
    return <span>{t("tasks:analyticsHub.overview.kpis.noPreviousPeriod")}</span>;
  }
  return (
    <span className="inline-flex items-center gap-1">
      <TrendDelta deltaPct={kpi.deltaPct} goodDirection={goodDirection} />
      <span className="text-muted">{t("tasks:analyticsHub.overview.kpis.vsPreviousPeriod")}</span>
    </span>
  );
}
