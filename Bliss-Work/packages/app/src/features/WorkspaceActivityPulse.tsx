import { useTranslation } from "react-i18next";
import type { DailyActivityPointDTO } from "@taskboard/shared";

const PULSE_W = 560;
const PULSE_H = 190;
/** Longest range that still gets a marker on every day. */
const MARKER_MAX_POINTS = 31;
const PULSE_PAD = { left: 30, right: 10, top: 10, bottom: 24 };

/** Three thin lines — created, completed and (dashed) ignored — over every day in the selected
 *  range. Generalized from member/MemberAnalyticsCharts' ActivityTrendChart
 *  (fixed to 7 weekdays) to N days, with first/last/peak-only x labels
 *  (BarChart's selective-labeling rule) since a 90-day range can't label
 *  every point. */
export function ActivityPulseChart({ points }: { points: DailyActivityPointDTO[] }) {
  const { t, i18n } = useTranslation("tasks");
  if (points.length === 0) return null;
  const max = Math.max(1, ...points.flatMap((p) => [p.tasksCreated, p.tasksCompleted, p.tasksIgnored]));
  const x = (i: number) =>
    PULSE_PAD.left + (points.length > 1 ? (i * (PULSE_W - PULSE_PAD.left - PULSE_PAD.right)) / (points.length - 1) : 0);
  const y = (v: number) => PULSE_PAD.top + (1 - v / max) * (PULSE_H - PULSE_PAD.top - PULSE_PAD.bottom);
  const series = [
    { key: "created", label: t("tasks:analyticsHub.overview.activity.created"), color: "var(--color-chart-context)", values: points.map((p) => p.tasksCreated) },
    { key: "completed", label: t("tasks:analyticsHub.overview.activity.completed"), color: "var(--color-chart-ink)", values: points.map((p) => p.tasksCompleted) },
    // Closed, but not "done": its own muted dashed series so it can't be mistaken for completed work.
    { key: "ignored", label: t("tasks:analyticsHub.overview.activity.ignored"), color: "var(--color-muted)", dashed: true, values: points.map((p) => p.tasksIgnored) },
  ];
  const ticks = [0, 0.5, 1];
  const peakIdx = points.reduce(
    (best, p, i) => (p.tasksCreated + p.tasksCompleted + p.tasksIgnored > (points[best]?.tasksCreated ?? 0) + (points[best]?.tasksCompleted ?? 0) + (points[best]?.tasksIgnored ?? 0) ? i : best),
    0,
  );
  const labelDay = (day: string) => {
    const [y_, m, d] = day.split("-").map(Number);
    return new Date(y_ ?? 1970, (m ?? 1) - 1, d ?? 1).toLocaleDateString(i18n.language, { day: "numeric", month: "short" });
  };

  return (
    <figure className="m-0">
      <figcaption className="mb-2 flex items-center justify-end gap-4 text-[11px] text-muted">
        {series.map((s) => (
          <span key={s.key} className="inline-flex items-center gap-1.5">
            <span className="h-1.5 w-1.5 rounded-full" style={{ background: s.color }} />
            {s.label}
          </span>
        ))}
      </figcaption>
      <svg viewBox={`0 0 ${PULSE_W} ${PULSE_H}`} className="block h-auto w-full" role="img" aria-label={t("tasks:analyticsHub.overview.activity.hint")}>
        {ticks.map((f) => (
          <g key={f}>
            <line x1={PULSE_PAD.left} x2={PULSE_W - PULSE_PAD.right} y1={y(max * f)} y2={y(max * f)} stroke="var(--color-chart-grid)" strokeWidth={1} />
            <text x={PULSE_PAD.left - 6} y={y(max * f) + 3} textAnchor="end" fontSize={10} fill="currentColor" className="text-muted">
              {Math.round(max * f)}
            </text>
          </g>
        ))}
        {points.map((p, i) =>
          i === 0 || i === points.length - 1 || i === peakIdx ? (
            <text key={p.day} x={x(i)} y={PULSE_H - 6} textAnchor="middle" fontSize={10} fill="currentColor" className="text-muted">
              {labelDay(p.day)}
            </text>
          ) : null,
        )}
        {series.map((s) => (
          <g key={s.key}>
            <path
              d={s.values.map((v, i) => `${i === 0 ? "M" : "L"}${x(i).toFixed(1)},${y(v).toFixed(1)}`).join(" ")}
              fill="none"
              stroke={s.color}
              strokeWidth={1.5}
              strokeDasharray={"dashed" in s && s.dashed ? "4 3" : undefined}
              strokeLinecap="butt"
              strokeLinejoin="miter"
            />
            {/* Precise data points: a square marker per day, only while the range is short enough that they
             *  stay distinct (a 90-day line would turn into a smear of markers). */}
            {points.length <= MARKER_MAX_POINTS &&
              s.values.map((v, i) => (
                <rect key={points[i]!.day} x={x(i) - 1.5} y={y(v) - 1.5} width={3} height={3} fill={s.color} />
              ))}
          </g>
        ))}
      </svg>
    </figure>
  );
}
