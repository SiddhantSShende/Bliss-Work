import { useTranslation } from "react-i18next";
import type { WorkloadBreakdownDTO } from "@taskboard/shared";

const SCATTER_W = 480;
const SCATTER_H = 230;
const SCATTER_PAD = { left: 34, right: 10, top: 10, bottom: 24 };

/** Assigned workload (x) against completion rate (y, fixed 0..100), one point
 *  per person — the same `workload` array WorkloadMatrixTable renders as a
 *  table, read here as a shape instead of a lookup. Quadrant dividers split
 *  at the midpoint of the visible load range (x) and the midpoint of the
 *  completion-rate domain (y = 50%) — there's no server-provided threshold,
 *  so "average load, half complete" is the deterministic, explainable split. */
export function WorkloadScatterChart({
  workload,
  nameOf,
  emptyHint,
}: {
  workload: WorkloadBreakdownDTO[];
  nameOf: (assigneeId: string) => string;
  emptyHint: string;
}) {
  const { t } = useTranslation("tasks");
  if (workload.length === 0) return <p className="py-3 text-sm text-muted">{emptyHint}</p>;
  const maxAssigned = Math.max(1, ...workload.map((w) => w.assignedCount));
  const innerW = SCATTER_W - SCATTER_PAD.left - SCATTER_PAD.right;
  const innerH = SCATTER_H - SCATTER_PAD.top - SCATTER_PAD.bottom;
  const x = (v: number) => SCATTER_PAD.left + (v / maxAssigned) * innerW;
  const y = (v: number) => SCATTER_PAD.top + (1 - v / 100) * innerH;
  const yTicks = [0, 50, 100];
  const xTicks = [...new Set([0, Math.round(maxAssigned / 2), maxAssigned])];
  const midX = x(maxAssigned / 2);
  const assignedLabel = t("tasks:analyticsHub.overview.scatter.xLabel");
  const completionLabel = t("tasks:analyticsHub.overview.scatter.yLabel");
  const completedLabel = t("tasks:analyticsHub.overview.workloadTable.completed");

  const midY = y(50);
  const quadrantLabelStyle = {
    fontSize: 9,
    fill: "var(--color-fg)",
    paintOrder: "stroke",
    stroke: "var(--color-surface)",
    strokeWidth: 4,
    strokeLinejoin: "round",
  } as const;
  const plotLeft = SCATTER_PAD.left;
  const plotRight = SCATTER_W - SCATTER_PAD.right;
  const plotBottom = SCATTER_H - SCATTER_PAD.bottom;
  const scatterColor = (w: WorkloadBreakdownDTO) => {
    const highLoad = w.assignedCount >= maxAssigned / 2;
    const highCompletion = w.completionRate >= 50;
    if (highLoad && highCompletion) return "var(--color-scatter-high-high)";
    if (highLoad) return "var(--color-scatter-high-low)";
    if (highCompletion) return "var(--color-scatter-low-high)";
    return "var(--color-scatter-low-low)";
  };

  return (
    <figure className="m-0">
      <div className="flex min-w-0 gap-1">
        <div className="flex w-3 shrink-0 items-center justify-center">
          <span
            className="origin-center whitespace-nowrap text-[10px] text-muted"
            style={{ transform: "rotate(-90deg)" }}
          >
            {completionLabel}
          </span>
        </div>
        <svg
          viewBox={`0 0 ${SCATTER_W} ${SCATTER_H}`}
          className="block h-auto w-full min-w-0 flex-1"
          role="img"
          aria-label={t("tasks:analyticsHub.overview.scatter.hint")}
        >
          <rect
            x={plotLeft}
            y={SCATTER_PAD.top}
            width={midX - plotLeft}
            height={midY - SCATTER_PAD.top}
            fill="var(--color-scatter-low-high)"
            fillOpacity={0.07}
          />
          <rect
            x={midX}
            y={SCATTER_PAD.top}
            width={plotRight - midX}
            height={midY - SCATTER_PAD.top}
            fill="var(--color-scatter-high-high)"
            fillOpacity={0.07}
          />
          <rect
            x={plotLeft}
            y={midY}
            width={midX - plotLeft}
            height={plotBottom - midY}
            fill="var(--color-scatter-low-low)"
            fillOpacity={0.07}
          />
          <rect
            x={midX}
            y={midY}
            width={plotRight - midX}
            height={plotBottom - midY}
            fill="var(--color-scatter-high-low)"
            fillOpacity={0.07}
          />
          {yTicks.map((tick) => (
            <g key={`y${tick}`}>
              <line
                x1={SCATTER_PAD.left}
                x2={SCATTER_W - SCATTER_PAD.right}
                y1={y(tick)}
                y2={y(tick)}
                stroke="var(--color-chart-grid)"
                strokeWidth={1}
              />
              <text x={SCATTER_PAD.left - 6} y={y(tick) + 3} textAnchor="end" fontSize={10} fill="currentColor" className="text-muted">
                {tick}%
              </text>
            </g>
          ))}
          {xTicks.map((tick) => (
            <text
              key={`x${tick}`}
              x={x(tick)}
              y={SCATTER_H - SCATTER_PAD.bottom + 16}
              textAnchor="middle"
              fontSize={10}
              fill="currentColor"
              className="text-muted"
            >
              {tick}
            </text>
          ))}
          <line
            x1={midX}
            x2={midX}
            y1={SCATTER_PAD.top}
            y2={plotBottom}
            stroke="var(--color-muted)"
            strokeWidth={1.5}
            strokeDasharray="4 3"
          />
          <line
            x1={plotLeft}
            x2={plotRight}
            y1={midY}
            y2={midY}
            stroke="var(--color-muted)"
            strokeWidth={1.5}
            strokeDasharray="4 3"
          />
          <g pointerEvents="none">
            <text x={midX / 2 + plotLeft / 2} y={SCATTER_PAD.top + 14} textAnchor="middle" {...quadrantLabelStyle}>
              {t("tasks:analyticsHub.overview.scatter.quadrants.highEffLowLoad")}
            </text>
            <text x={(midX + plotRight) / 2} y={SCATTER_PAD.top + 14} textAnchor="middle" {...quadrantLabelStyle}>
              {t("tasks:analyticsHub.overview.scatter.quadrants.highEffHighLoad")}
            </text>
            <text x={midX / 2 + plotLeft / 2} y={plotBottom - 7} textAnchor="middle" {...quadrantLabelStyle}>
              {t("tasks:analyticsHub.overview.scatter.quadrants.lowEffLowLoad")}
            </text>
            <text x={(midX + plotRight) / 2} y={plotBottom - 7} textAnchor="middle" {...quadrantLabelStyle}>
              {t("tasks:analyticsHub.overview.scatter.quadrants.lowEffHighLoad")}
            </text>
          </g>
          {workload.map((w) => (
            <circle
              key={w.assigneeId}
              cx={x(w.assignedCount)}
              cy={y(w.completionRate)}
              r={4.5}
              fill={scatterColor(w)}
              fillOpacity={0.85}
              stroke="var(--color-surface)"
              strokeWidth={1.5}
            >
              <title>{`${nameOf(w.assigneeId)} — ${assignedLabel}: ${w.assignedCount}, ${completedLabel}: ${w.completedCount}, ${completionLabel}: ${Math.round(w.completionRate)}%`}</title>
            </circle>
          ))}
        </svg>
      </div>
      <div className="mt-1 text-center text-[10px] text-muted">{assignedLabel}</div>
    </figure>
  );
}
