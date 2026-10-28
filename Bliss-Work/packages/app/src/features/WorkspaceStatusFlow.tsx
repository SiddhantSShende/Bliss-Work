import { useTranslation } from "react-i18next";
import type { StatusDayPointDTO } from "@taskboard/shared";
import { OVERVIEW_STATUS_COLORS, STATUS_ORDER } from "./WorkspaceOverviewShared";

const FLOW_W = 560;
const FLOW_H = 190;
const FLOW_PAD = { left: 30, right: 10, top: 10, bottom: 24 };

/** A stacked timeline of the six status categories, one bar per day — the
 *  over-time counterpart to StatusDonut's single-snapshot totals. Each bar
 *  segment is a count of assignee rows that ENTERED that status that day
 *  (see StatusDayPointDTO), reusing the exact OVERVIEW_STATUS_COLORS
 *  StatusDonut keys off, so the two charts read as one palette. */
export function StatusFlowChart({ points }: { points: StatusDayPointDTO[] }) {
  const { t, i18n } = useTranslation("tasks");
  if (points.length === 0) return null;
  const totals = points.map((p) => STATUS_ORDER.reduce((sum, k) => sum + p[k], 0));
  const max = Math.max(1, ...totals);
  const innerW = FLOW_W - FLOW_PAD.left - FLOW_PAD.right;
  const innerH = FLOW_H - FLOW_PAD.top - FLOW_PAD.bottom;
  const slot = innerW / points.length;
  const barW = Math.max(1, slot - 2);
  const x = (i: number) => FLOW_PAD.left + i * slot;
  const y = (v: number) => FLOW_PAD.top + (1 - v / max) * innerH;
  const yTicks = [0, 0.5, 1];
  const peakIdx = totals.reduce((best, v, i) => (v > (totals[best] ?? 0) ? i : best), 0);
  const labelDay = (day: string) => {
    const [y_, m, d] = day.split("-").map(Number);
    return new Date(y_ ?? 1970, (m ?? 1) - 1, d ?? 1).toLocaleDateString(i18n.language, {
      day: "numeric",
      month: "short",
    });
  };

  return (
    <figure className="m-0">
      <figcaption className="mb-2 flex flex-wrap items-center justify-end gap-3 text-[11px] text-muted">
        {STATUS_ORDER.map((k) => (
          <span key={k} className="inline-flex items-center gap-1.5">
            <span className="h-2 w-2 rounded-full" style={{ background: OVERVIEW_STATUS_COLORS[k] }} />
            {t(`tasks:analytics.statuses.${k}`)}
          </span>
        ))}
      </figcaption>
      <svg
        viewBox={`0 0 ${FLOW_W} ${FLOW_H}`}
        className="block h-auto w-full"
        role="img"
        aria-label={t("tasks:analyticsHub.overview.sections.statusFlow")}
      >
        {yTicks.map((f) => (
          <g key={f}>
            <line
              x1={FLOW_PAD.left}
              x2={FLOW_W - FLOW_PAD.right}
              y1={y(max * f)}
              y2={y(max * f)}
              stroke="var(--color-chart-grid)"
              strokeWidth={1}
            />
            <text
              x={FLOW_PAD.left - 6}
              y={y(max * f) + 3}
              textAnchor="end"
              fontSize={10}
              fill="currentColor"
              className="text-muted"
            >
              {Math.round(max * f)}
            </text>
          </g>
        ))}
        {points.map((p, i) => {
          let cursor = FLOW_PAD.top + innerH;
          return (
            <g key={p.day}>
              {STATUS_ORDER.filter((k) => p[k] > 0).map((k) => {
                // A 1.5px floor keeps a real-but-tiny count visible instead of
                // vanishing to a sub-pixel sliver; the 1px drawn gap (height
                // trimmed, not the stacking math) separates adjacent segments
                // without changing their relative order or proportions.
                const h = Math.max((p[k] / max) * innerH, 1.5);
                cursor -= h;
                return (
                  <rect key={k} x={x(i)} y={cursor + 0.5} width={barW} height={Math.max(h - 1, 0.5)} fill={OVERVIEW_STATUS_COLORS[k]}>
                    <title>{`${labelDay(p.day)} — ${t(`tasks:analytics.statuses.${k}`)}: ${p[k]}`}</title>
                  </rect>
                );
              })}
            </g>
          );
        })}
        {points.map((p, i) =>
          i === 0 || i === points.length - 1 || i === peakIdx ? (
            <text
              key={p.day}
              x={x(i) + barW / 2}
              y={FLOW_H - 6}
              textAnchor="middle"
              fontSize={10}
              fill="currentColor"
              className="text-muted"
            >
              {labelDay(p.day)}
            </text>
          ) : null,
        )}
      </svg>
    </figure>
  );
}
