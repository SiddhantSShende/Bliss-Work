import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import type { WorkloadBreakdownDTO } from "@taskboard/shared";

const SCATTER_W = 480;
/** Default / minimum logical height — the plot's natural aspect ratio
 *  (SCATTER_W : SCATTER_H). The card never renders it any flatter than this. */
const SCATTER_H = 230;
/** Tallest the plot is allowed to get (1:1). Only matters when a neighbouring
 *  card (e.g. a very long Person Workload table) stretches the row far past
 *  the chart's natural size; past this the plot stays readable and top-aligned
 *  instead of becoming a tall sliver. */
const SCATTER_MAX_H = SCATTER_W;
const SCATTER_PAD = { left: 34, right: 10, top: 10, bottom: 24 };

/** Logical (viewBox) height that makes the viewBox, whose width is fixed at
 *  SCATTER_W, match the plot box's real aspect ratio — so the SVG fills the
 *  box with a uniform scale (no distortion; text and circles keep their
 *  proportions). Tracks the box via ResizeObserver, so it follows window
 *  resizes and the card growing/shrinking when the project list changes;
 *  state only changes when the rounded value does, so it never re-renders on
 *  sub-pixel noise. Falls back to SCATTER_H where ResizeObserver is missing. */
function useScatterHeight(box: HTMLElement | null): number {
  const [h, setH] = useState(SCATTER_H);
  useEffect(() => {
    if (!box || typeof ResizeObserver === "undefined") return;
    const measure = (w: number, bh: number) => {
      if (w <= 0 || bh <= 0) return;
      const next = Math.round((SCATTER_W * bh) / w);
      setH(Math.min(SCATTER_MAX_H, Math.max(SCATTER_H, next)));
    };
    const ro = new ResizeObserver((entries) => {
      const r = entries[0]?.contentRect;
      if (r) measure(r.width, r.height);
    });
    ro.observe(box);
    return () => ro.disconnect();
  }, [box]);
  return h;
}

/** Assigned workload (x) against completion rate (y, fixed 0..100), one point
 *  per person. The y-axis is PRODUCTIVE completion (completed / assigned): an ignored
 *  task is closed but is not output, so it never lifts a person's point — it only
 *  appears, separately, in the tooltip (and in the table's Ignored column) — the same `workload` array WorkloadMatrixTable renders as a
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
  // Callback ref (state) rather than useRef: the box only exists once there is
  // data, and the observer has to attach when it appears.
  const [plotBox, setPlotBox] = useState<HTMLDivElement | null>(null);
  const plotH = useScatterHeight(plotBox);
  if (workload.length === 0) return <p className="py-3 text-sm text-muted">{emptyHint}</p>;
  const maxAssigned = Math.max(1, ...workload.map((w) => w.assignedCount));
  const innerW = SCATTER_W - SCATTER_PAD.left - SCATTER_PAD.right;
  const innerH = plotH - SCATTER_PAD.top - SCATTER_PAD.bottom;
  const x = (v: number) => SCATTER_PAD.left + (v / maxAssigned) * innerW;
  const y = (v: number) => SCATTER_PAD.top + (1 - v / 100) * innerH;
  const yTicks = [0, 50, 100];
  const xTicks = [...new Set([0, Math.round(maxAssigned / 2), maxAssigned])];
  const midX = x(maxAssigned / 2);
  const assignedLabel = t("tasks:analyticsHub.overview.scatter.xLabel");
  const completionLabel = t("tasks:analyticsHub.overview.scatter.yLabel");
  const completedLabel = t("tasks:analyticsHub.overview.workloadTable.completed");
  const ignoredLabel = t("tasks:analyticsHub.overview.workloadTable.ignored");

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
  const plotBottom = plotH - SCATTER_PAD.bottom;
  const scatterColor = (w: WorkloadBreakdownDTO) => {
    const highLoad = w.assignedCount >= maxAssigned / 2;
    const highCompletion = w.completionRate >= 50;
    if (highLoad && highCompletion) return "var(--color-scatter-high-high)";
    if (highLoad) return "var(--color-scatter-high-low)";
    if (highCompletion) return "var(--color-scatter-low-high)";
    return "var(--color-scatter-low-low)";
  };

  return (
    // The figure fills the (grid-stretched) card; the plot row takes all the
    // height left over after the x-axis caption.
    <figure className="m-0 flex min-h-0 flex-1 flex-col">
      <div className="flex min-h-0 min-w-0 flex-1 gap-1">
        <div className="flex w-3 shrink-0 items-center justify-center">
          <span
            className="origin-center whitespace-nowrap text-[10px] text-muted"
            style={{ transform: "rotate(-90deg)" }}
          >
            {completionLabel}
          </span>
        </div>
        {/* The spacer's percentage padding reserves the natural SCATTER_W:SCATTER_H
            height as a floor (so the chart alone never makes the row taller than
            before); the box then grows past it when the row is taller. The SVG is
            absolutely positioned so it can't feed back into the row height. */}
        <div ref={setPlotBox} className="relative min-w-0 flex-1">
          <div aria-hidden style={{ paddingBottom: `${(SCATTER_H / SCATTER_W) * 100}%` }} />
          <svg
            viewBox={`0 0 ${SCATTER_W} ${plotH}`}
            preserveAspectRatio="xMidYMin meet"
            className="absolute inset-0 block h-full w-full"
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
                y={plotH - SCATTER_PAD.bottom + 16}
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
                <title>{`${nameOf(w.assigneeId)} — ${assignedLabel}: ${w.assignedCount}, ${completedLabel}: ${w.completedCount}, ${ignoredLabel}: ${w.ignoredCount}, ${completionLabel}: ${Math.round(w.completionRate)}%`}</title>
              </circle>
            ))}
          </svg>
        </div>
      </div>
      <div className="mt-1 text-center text-[10px] text-muted">{assignedLabel}</div>
    </figure>
  );
}
