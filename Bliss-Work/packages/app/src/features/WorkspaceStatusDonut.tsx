import { useTranslation } from "react-i18next";
import type { StatusBreakdownDTO } from "@taskboard/shared";
import { OVERVIEW_STATUS_COLORS, STATUS_ORDER, pct } from "./WorkspaceOverviewShared";

const DONUT_R = 40;
const DONUT_STROKE = 16;

/** The six-category status breakdown as a donut (same categories, colors and
 *  data as StatusBreakdownBar — just a different shape for the same facts). */
export function StatusDonut({ breakdown }: { breakdown: StatusBreakdownDTO }) {
  const { t } = useTranslation("tasks");
  const total = STATUS_ORDER.reduce((sum, k) => sum + breakdown[k], 0);
  const c = 2 * Math.PI * DONUT_R;
  let offset = 0;
  return (
    <div className="flex min-w-0 items-center justify-center gap-3 sm:gap-4">
      <svg
        viewBox="0 0 100 100"
        className="aspect-square w-[38%] min-w-24 max-w-48 shrink-0"
        role="img"
        aria-label={t("tasks:analyticsHub.overview.sections.statusDistribution")}
      >
        <circle cx={50} cy={50} r={DONUT_R} fill="none" stroke="var(--color-chart-grid)" strokeWidth={DONUT_STROKE} />
        {total > 0 &&
          STATUS_ORDER.filter((k) => breakdown[k] > 0).map((k) => {
            const frac = breakdown[k] / total;
            const dash = frac * c;
            const dashOffset = -offset;
            offset += dash;
            return (
              <circle
                key={k}
                cx={50}
                cy={50}
                r={DONUT_R}
                fill="none"
                stroke={OVERVIEW_STATUS_COLORS[k]}
                strokeWidth={DONUT_STROKE}
                strokeDasharray={`${dash} ${c - dash}`}
                strokeDashoffset={dashOffset}
                transform="rotate(-90 50 50)"
              >
                <title>{`${t(`tasks:analytics.statuses.${k}`)}: ${breakdown[k]}`}</title>
              </circle>
            );
          })}
        <text x={50} y={47} textAnchor="middle" fontSize={20} fontWeight={700} fill="currentColor" className="text-fg">
          {total}
        </text>
        <text x={50} y={59} textAnchor="middle" fontSize={8} fill="currentColor" className="text-muted">
          {t("tasks:analyticsHub.overview.donutTotalLabel")}
        </text>
      </svg>
      <dl className="flex min-w-0 flex-1 flex-col gap-1.5 text-xs">
        {STATUS_ORDER.map((k) => (
          <div key={k} className="grid min-w-0 grid-cols-[minmax(0,1fr)_auto] items-center gap-x-2">
            <dt className="flex min-w-0 items-center gap-1.5">
              <span className="h-2 w-2 shrink-0 rounded-full" style={{ background: OVERVIEW_STATUS_COLORS[k] }} />
              <span className="truncate text-muted">{t(`tasks:analytics.statuses.${k}`)}</span>
            </dt>
            <dd className="whitespace-nowrap text-right font-medium tabular-nums text-fg">
              {breakdown[k]} ({Math.round(pct(breakdown[k], total))}%)
            </dd>
          </div>
        ))}
      </dl>
    </div>
  );
}
