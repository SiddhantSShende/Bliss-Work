import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import type { ActivityDaySlots } from "@taskboard/shared";
import { useTheme } from "@taskboard/ui";
import { formatMs } from "../../i18n/format";
import { parseLocalDay } from "../../lib/dateRange";
import type { ActivityBucket, WeekdayPoint } from "./memberAnalyticsData";
import { DEFAULT_WORKING_WINDOW, slotLabel, toLocalSlotGrid, windowSlotRange, windowSplit, type WorkingWindow } from "./heatmapSlots";

const WEEKDAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
/** Light themes: the theme's own sequential ramp (light → dark = low → high),
 *  the same tokens the shared Heatmap uses. */
const LIGHT_RAMP = [0, 1, 2, 3, 4, 5].map((n) => `var(--color-heat-${n})`);
/** Dark themes: the shared tokens run dark → light there, which would read as
 *  "lighter means more" under this card's "darker means more activity" subtitle.
 *  So the order is flipped here — pale and muted for little activity, deep and
 *  saturated for the most — keeping each theme family's hue by taking it from
 *  its own `--color-heat-4`. Lightness/chroma pairs, step 0 → 5. */
const DARK_RAMP = [
  [0.58, 0.12], [0.52, 0.35], [0.46, 0.6], [0.4, 0.85], [0.34, 1.05], [0.29, 1.2],
].map(([l, c]) => `oklch(from var(--color-heat-4) ${l} calc(c * ${c}) h)`);

/** Zero is always the lightest step; any activity is at least step 1. */
function rampStep(ms: number, max: number): number {
  const top = LIGHT_RAMP.length - 1;
  if (ms <= 0 || max <= 0) return 0;
  return Math.min(top, Math.max(1, Math.ceil((ms / max) * top)));
}

/**
 * Weekday × working-hours grid of active time, in the VIEWER's timezone.
 *
 * Input is the server's real UTC half-hour slots (`dailySlots`), converted here with the zone database
 * (heatmapSlots.ts) — never the server's UTC `hourly` grid, whose hour index is not a local clock hour. One
 * column per half-hour of the working window (20 for 09:00–19:00); whatever fell outside it is summed in the
 * caption from the same converted grid instead of being dropped. Days the server did not measure in half-hours
 * (legacy, or reconciled before slot support) are counted and named, never filled in.
 */
export function WorkHeatmap({
  slots,
  timeZone,
  window = DEFAULT_WORKING_WINDOW,
}: {
  /** `dailySlots` of the member summary. */
  slots: readonly ActivityDaySlots[] | undefined;
  /** The viewer's IANA zone (default: the browser's). */
  timeZone?: string;
  /** The local working window; default 09:00–19:00. */
  window?: WorkingWindow;
}) {
  const { t, i18n } = useTranslation("members");
  const ramp = useTheme().isDark ? DARK_RAMP : LIGHT_RAMP;
  const local = useMemo(() => toLocalSlotGrid(slots, timeZone), [slots, timeZone]);
  const { from, to } = windowSlotRange(window);
  const columns = Array.from({ length: to - from }, (_, i) => from + i);
  const split = useMemo(() => windowSplit(local.grid, window), [local.grid, window]);
  const max = Math.max(0, ...local.grid.flatMap((row) => columns.map((c) => row[c] ?? 0)));
  const label = (slot: number) => slotLabel(slot, i18n.language);
  const hourLabel = (slot: number) =>
    new Date(2000, 0, 1, Math.floor(slot / 2)).toLocaleTimeString(i18n.language, { hour: "numeric" });

  if (local.measuredDays === 0) {
    return (
      <p className="text-sm text-muted" role="status">
        {t("members:analytics.work.noSlots")}
      </p>
    );
  }

  return (
    <figure className="m-0">
      <div className="overflow-x-auto">
        <div
          className="grid min-w-[560px] gap-x-0.5 gap-y-1"
          style={{ gridTemplateColumns: `2.25rem repeat(${columns.length}, minmax(0, 1fr))` }}
          role="table"
          aria-label={t("members:analytics.work.hint")}
        >
          <span />
          {columns.map((slot) =>
            slot % 2 === 0 ? (
              <span
                key={slot}
                role="columnheader"
                aria-label={`${label(slot)}–${label(slot + 2)}`}
                className="text-[10px] text-muted"
                style={{ gridColumn: slot + 1 < to ? "span 2" : "span 1" }}
              >
                {hourLabel(slot)}
              </span>
            ) : slot === from ? (
              <span key={slot} role="columnheader" aria-label={label(slot)} className="text-[10px] text-muted">
                :30
              </span>
            ) : null,
          )}
          {WEEKDAYS.map((day, d) => (
            <div key={day} className="contents" role="row">
              <span role="rowheader" className="self-center text-[11px] text-muted">{day}</span>
              {columns.map((slot) => {
                const ms = local.grid[d]?.[slot] ?? 0;
                const range = `${label(slot)}–${label(slot + 1)}`;
                return (
                  <span
                    key={slot}
                    role="cell"
                    aria-label={`${day} ${range}: ${formatMs(ms)}`}
                    className="h-6 rounded-bar forced-color-adjust-none"
                    style={{ background: ramp[rampStep(ms, max)] }}
                    title={`${day} ${range} — ${formatMs(ms)}`}
                  />
                );
              })}
            </div>
          ))}
        </div>
      </div>
      <figcaption className="mt-3 flex flex-wrap items-center justify-between gap-2 text-[11px] text-muted">
        <span className="flex items-center gap-1.5">
          {t("members:analytics.work.less")}
          {ramp.map((c) => (
            <span key={c} className="h-2.5 w-4 rounded-bar" style={{ background: c }} />
          ))}
          {t("members:analytics.work.more")}
        </span>
        <span>{t("members:analytics.work.timeZone", { zone: local.timeZone })}</span>
        {split.outsideMs > 0 && (
          <span>{t("members:analytics.work.outsideHours", { time: formatMs(split.outsideMs) })}</span>
        )}
        {local.unmeasuredDays > 0 && (
          <span>{t("members:analytics.work.unmeasuredDays", { count: local.unmeasuredDays })}</span>
        )}
      </figcaption>
    </figure>
  );
}

/**
 * Tiny bar sparkline for a KPI summary card: one bar per value, no axes or
 * gridlines, sized to sit beside the card's text rather than compete with it.
 * Renders nothing for fewer than 2 points — a single bar would just be a
 * block of solid color, not a trend — so the card falls back to text alone.
 */
export function MiniSparkline({
  values,
  color,
  title,
}: {
  values: number[];
  color: string;
  title?: string;
}) {
  if (values.length < 2) return null;
  const w = 72;
  const h = 32;
  const max = Math.max(1, ...values);
  const gap = 1.5;
  const barW = Math.max(1.5, (w - gap * (values.length - 1)) / values.length);
  return (
    <svg
      viewBox={`0 0 ${w} ${h}`}
      className="block h-8 w-[4.5rem] shrink-0"
      role={title ? "img" : "presentation"}
      aria-label={title}
    >
      {values.map((v, i) => {
        const barH = Math.max(1, (v / max) * h);
        return (
          <rect
            key={i}
            x={i * (barW + gap)}
            y={h - barH}
            width={barW}
            height={barH}
            rx={0.75}
            fill={color}
            opacity={v > 0 ? 1 : 0.25}
          />
        );
      })}
    </svg>
  );
}

const W = 560;
const H = 190;
const PAD = { left: 34, right: 10, top: 10, bottom: 24 };

/**
 * Active vs idle time per time bucket, stacked — the same chart style as
 * Workspace Analytics' StatusFlowChart (same viewBox, grid, legend-on-top and
 * first/last/peak axis labels), applied to activity instead of task status.
 * Colors reuse --color-chart-ink/-context, the same tokens ActivityOverviewBody's
 * legend dots already use, so the chart and the numbers beside it agree.
 */
export function ActivityStackedChart({ buckets }: { buckets: ActivityBucket[] }) {
  const { t, i18n } = useTranslation("members");
  if (buckets.length === 0) return null;
  const totals = buckets.map((b) => b.active + b.idle);
  const max = Math.max(1, ...totals);
  const innerW = W - PAD.left - PAD.right;
  const innerH = H - PAD.top - PAD.bottom;
  const slot = innerW / buckets.length;
  const barW = Math.max(1, slot - 2);
  const x = (i: number) => PAD.left + i * slot;
  const y = (v: number) => PAD.top + (1 - v / max) * innerH;
  const yTicks = [0, 0.5, 1];
  const peakIdx = totals.reduce((best, v, i) => (v > (totals[best] ?? 0) ? i : best), 0);
  const labelDay = (day: string) => parseLocalDay(day).toLocaleDateString(i18n.language, { day: "numeric", month: "short" });
  const label = (b: ActivityBucket) => (b.key === b.end ? labelDay(b.key) : `${labelDay(b.key)}–${labelDay(b.end)}`);
  const series: { key: "active" | "idle"; color: string }[] = [
    { key: "active", color: "var(--color-chart-ink)" },
    { key: "idle", color: "var(--color-chart-context)" },
  ];

  return (
    <figure className="m-0">
      <figcaption className="mb-2 flex flex-wrap items-center justify-end gap-3 text-[11px] text-muted">
        {series.map((s) => (
          <span key={s.key} className="inline-flex items-center gap-1.5">
            <span className="h-2 w-2 rounded-full" style={{ background: s.color }} />
            {t(`members:analytics.overview.${s.key}`)}
          </span>
        ))}
      </figcaption>
      <svg viewBox={`0 0 ${W} ${H}`} className="block h-auto w-full" role="img" aria-label={t("members:analytics.overview.title")}>
        {yTicks.map((f) => (
          <g key={f}>
            <line x1={PAD.left} x2={W - PAD.right} y1={y(max * f)} y2={y(max * f)} stroke="var(--color-chart-grid)" strokeWidth={1} />
            <text x={PAD.left - 6} y={y(max * f) + 3} textAnchor="end" fontSize={10} fill="currentColor" className="text-muted">
              {formatMs(max * f)}
            </text>
          </g>
        ))}
        {buckets.map((b, i) => {
          let cursor = PAD.top + innerH;
          return (
            <g key={b.key}>
              {series.filter((s) => b[s.key] > 0).map((s) => {
                const h = Math.max((b[s.key] / max) * innerH, 1.5);
                cursor -= h;
                return (
                  <rect key={s.key} x={x(i)} y={cursor + 0.5} width={barW} height={Math.max(h - 1, 0.5)} fill={s.color}>
                    <title>{`${label(b)} — ${t(`members:analytics.overview.${s.key}`)}: ${formatMs(b[s.key])}`}</title>
                  </rect>
                );
              })}
            </g>
          );
        })}
        {buckets.map((b, i) =>
          i === 0 || i === buckets.length - 1 || i === peakIdx ? (
            <text key={b.key} x={x(i) + barW / 2} y={H - 6} textAnchor="middle" fontSize={10} fill="currentColor" className="text-muted">
              {label(b)}
            </text>
          ) : null,
        )}
      </svg>
    </figure>
  );
}

/** Two thin lines — Active and Idle — over the seven weekdays. */
export function ActivityTrendChart({ points }: { points: WeekdayPoint[] }) {
  const { t } = useTranslation("members");
  const max = Math.max(1, ...points.flatMap((p) => [p.active, p.idle]));
  const x = (i: number) => PAD.left + (i * (W - PAD.left - PAD.right)) / (points.length - 1);
  const y = (v: number) => PAD.top + (1 - v / max) * (H - PAD.top - PAD.bottom);
  const series = [
    { key: "active", label: t("members:analytics.trend.active"), color: "var(--color-chart-ink)", values: points.map((p) => p.active) },
    { key: "idle", label: t("members:analytics.trend.idle"), color: "var(--color-chart-context)", values: points.map((p) => p.idle) },
  ];
  const ticks = [0, 0.5, 1];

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
      <svg viewBox={`0 0 ${W} ${H}`} className="block h-auto w-full" role="img" aria-label={t("members:analytics.trend.hint")}>
        {ticks.map((f) => (
          <g key={f}>
            <line x1={PAD.left} x2={W - PAD.right} y1={y(max * f)} y2={y(max * f)} stroke="var(--color-chart-grid)" strokeWidth={1} />
            <text x={PAD.left - 6} y={y(max * f) + 3} textAnchor="end" fontSize={10} fill="currentColor" className="text-muted">
              {formatMs(max * f)}
            </text>
          </g>
        ))}
        {WEEKDAYS.map((day, i) => (
          <text key={day} x={x(i)} y={H - 6} textAnchor="middle" fontSize={10} fill="currentColor" className="text-muted">
            {day}
          </text>
        ))}
        {series.map((s) => (
          <g key={s.key}>
            <path
              d={s.values.map((v, i) => `${i === 0 ? "M" : "L"}${x(i).toFixed(1)},${y(v).toFixed(1)}`).join(" ")}
              fill="none"
              stroke={s.color}
              strokeWidth={1.5}
              strokeLinecap="butt"
              strokeLinejoin="miter"
            />
            {s.values.map((v, i) => (
              <circle key={WEEKDAYS[i]} cx={x(i)} cy={y(v)} r={2.5} fill={s.color}>
                <title>{`${WEEKDAYS[i]} · ${s.label}: ${formatMs(v)}`}</title>
              </circle>
            ))}
          </g>
        ))}
      </svg>
    </figure>
  );
}
