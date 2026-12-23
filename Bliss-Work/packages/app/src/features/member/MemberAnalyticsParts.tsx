import { useTranslation } from "react-i18next";
import { useState } from "react";
import { AlertTriangle, ArrowDown, ArrowUp, ChevronDown, ChevronUp, Clock3, Info, Moon, Sun, Timer } from "lucide-react";
import { Card } from "@taskboard/ui";
import { formatMs, formatTotalDuration } from "../../i18n/format";
import type { ActivitySummaryDTO, AnomalyIndicator, NamedCount } from "@taskboard/shared";
import { resolveAppName } from "./appNames";
import { getAppIcon } from "./appIcons";
import { ActivityStackedChart } from "./MemberAnalyticsCharts";
import { activityBuckets, todayWorkDurations, workRhythm } from "./memberAnalyticsData";
import { peakLocalHours, toLocalSlotGrid } from "./heatmapSlots";

/** One headline number: icon, label, value and a line of small supporting text,
 *  with an optional compact chart vertically centered to its right. `change` is
 *  a real % versus the previous period, or null/undefined to omit it. */
export function SummaryCard({
  icon,
  label,
  value,
  hint,
  change,
  sparkline,
}: {
  icon: React.ReactNode;
  label: string;
  value: string;
  hint?: string;
  change?: number | null;
  /** A small chart (e.g. MiniSparkline) placed beside the text, centered on the
   *  card's height. Omitted when there isn't enough real data to draw one. */
  sparkline?: React.ReactNode;
}) {
  const { t } = useTranslation("members");
  return (
    <Card className="flex items-center justify-between gap-3 p-5">
      <div className="flex min-w-0 flex-col gap-1.5">
        <div className="flex items-center gap-2 text-muted">
          <span className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg bg-accent-soft text-accent-ink">
            {icon}
          </span>
          <span className="text-sm font-medium">{label}</span>
        </div>
        <div className="mt-1 text-2xl font-semibold tabular-nums text-fg">{value}</div>
        {hint && <div className="text-xs text-muted">{hint}</div>}
        {change != null && change !== 0 && (
          <div className={`flex items-center gap-1 text-xs ${change > 0 ? "text-success" : "text-danger"}`}>
            {change > 0 ? <ArrowUp size={12} /> : <ArrowDown size={12} />}
            <span className="font-medium tabular-nums">{Math.abs(change)}%</span>
            <span className="text-muted">{t("members:analytics.summary.vsPrevious")}</span>
          </div>
        )}
      </div>
      {sparkline && <div className="flex shrink-0 items-center self-center">{sparkline}</div>}
    </Card>
  );
}
/** A titled white card for one section of the dashboard. */
export function SectionCard({
  icon,
  title,
  hint,
  children,
  className = "",
}: {
  icon: React.ReactNode;
  title: string;
  hint?: string;
  children: React.ReactNode;
  className?: string;
}) {
  return (
    <Card className={`flex min-w-0 flex-col p-5 ${className}`}>
      <div className="mb-5 flex items-start gap-3">
        <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-accent-soft text-accent-ink">
          {icon}
        </span>
        <div className="min-w-0">
          <h4 className="text-sm font-semibold text-fg">{title}</h4>
          {hint && <p className="text-xs text-muted">{hint}</p>}
        </div>
      </div>
      {children}
    </Card>
  );
}

/** Active vs idle for the period: headline totals, then a stacked bar chart
 *  of active/idle per time bucket (same style as Workspace Analytics' Status
 *  Flow chart) showing how that split moves across the range. */
export function ActivityOverviewBody({ data, from, to }: { data: ActivitySummaryDTO; from: string; to: string }) {
  const { t } = useTranslation("members");
  const signedIn = data.totalActiveMs + data.totalIdleMs;
  const share = signedIn > 0 ? Math.round((data.totalActiveMs / signedIn) * 100) : 0;
  const buckets = activityBuckets(data.days, from, to);
  return (
    <div className="flex flex-col gap-4">
      <div className="flex items-end justify-between gap-3">
        <div className="text-3xl font-semibold tabular-nums text-fg">{formatMs(data.totalActiveMs)}</div>
        <div className="text-sm tabular-nums text-muted">{signedIn > 0 ? `${share}%` : "—"}</div>
      </div>
      <ActivityStackedChart buckets={buckets} />
      <dl className="grid grid-cols-2 gap-4 border-t border-border/60 pt-4">
        <Legend color="var(--color-chart-ink)" label={t("members:analytics.overview.active")} value={formatMs(data.totalActiveMs)} />
        <Legend
          color="var(--color-chart-context)"
          label={t("members:analytics.overview.idle")}
          value={formatMs(data.totalIdleMs)}
          hint={t("members:analytics.overview.idleHint")}
        />
      </dl>
    </div>
  );
}

const DISTRIBUTION_COLORS = [
  ["Active", "var(--color-chart-ink)"],
  ["Idle", "var(--color-chart-blue, #4f78ff)"],
  ["Away", "#f59e0b"],
  ["In Meetings", "#a78bfa"],
  ["Not Observed", "var(--color-chart-context)"],
] as const;

export function ActivityDistributionBody({ data }: { data: ActivitySummaryDTO }) {
  const rows = [
    { label: "Active", ms: data.totalActiveMs },
    { label: "Idle", ms: data.totalIdleMs },
    { label: "Away", ms: data.totalAwayMs ?? 0 },
    { label: "In Meetings", ms: data.totalMeetingMs ?? 0 },
    { label: "Not Observed", ms: data.totalUnknownMs ?? 0 },
  ];
  const total = rows.reduce((sum, row) => sum + row.ms, 0);
  let offset = 0;
  const radius = 54;
  const circumference = 2 * Math.PI * radius;

  return (
    <div className="grid items-center gap-5 sm:grid-cols-[12rem_1fr]">
      <svg viewBox="0 0 140 140" className="mx-auto h-36 w-36" role="img" aria-label="Activity distribution">
        <circle cx="70" cy="70" r={radius} fill="none" stroke="var(--color-chart-grid)" strokeWidth="14" />
        {rows.map((row, index) => {
          const length = total > 0 ? (row.ms / total) * circumference : 0;
          const dashOffset = -offset;
          offset += length;
          return row.ms > 0 ? (
            <circle
              key={row.label}
              cx="70"
              cy="70"
              r={radius}
              fill="none"
              stroke={DISTRIBUTION_COLORS[index]![1]}
              strokeWidth="14"
              strokeDasharray={`${length} ${circumference - length}`}
              strokeDashoffset={dashOffset}
              transform="rotate(-90 70 70)"
            >
              <title>{`${row.label}: ${formatMs(row.ms)}`}</title>
            </circle>
          ) : null;
        })}
        <text x="70" y="67" textAnchor="middle" className="fill-fg text-lg font-semibold">{formatMs(total)}</text>
        <text x="70" y="84" textAnchor="middle" className="fill-muted text-[9px]">total recorded</text>
      </svg>
      <dl className="space-y-2">
        {rows.map((row, index) => (
          <div key={row.label} className="flex items-center gap-2 text-xs">
            <span className="h-2.5 w-2.5 shrink-0 rounded-full" style={{ background: DISTRIBUTION_COLORS[index]![1] }} />
            <dt className="min-w-0 flex-1 text-fg">{row.label}</dt>
            <dd className="tabular-nums text-muted">{formatMs(row.ms)}</dd>
            <dd className="w-10 text-right tabular-nums text-muted">{total > 0 ? `${Math.round((row.ms / total) * 100)}%` : "0%"}</dd>
          </div>
        ))}
      </dl>
    </div>
  );
}

function formatHour(hour: number) {
  const normalized = ((hour % 24) + 24) % 24;
  const suffix = normalized >= 12 ? "PM" : "AM";
  const value = normalized % 12 || 12;
  return `${value} ${suffix}`;
}

export function WorkRhythmBody({ data, from, to }: { data: ActivitySummaryDTO; from: string; to: string }) {
  // `data.hourly` is the server's UTC-hour grid, not the viewer's clock, so the peak is taken from the real
  // half-hour slots converted to the viewer's zone. Without measured slots there is no peak to show.
  const local = toLocalSlotGrid(data.dailySlots);
  const rhythm = { ...workRhythm(data.days, [], from, to), peakHours: peakLocalHours(local.grid) };
  const activeDays = data.days.filter((d) => d.activeMs > 0).length;
  if (!rhythm.sufficientData) {
    return <p className="text-sm text-muted">Not enough activity history to identify a work rhythm.</p>;
  }
  const blocks = [
    { icon: <Sun size={15} />, label: "Most Active Day", value: rhythm.mostActiveDay ?? "—" },
    {
      icon: <Clock3 size={15} />,
      label: "Peak Activity Hours",
      value: rhythm.peakHours ? `${formatHour(rhythm.peakHours.start)} – ${formatHour(rhythm.peakHours.end)}` : "—",
    },
    { icon: <Timer size={15} />, label: "Average Daily Active Time", value: rhythm.averageDailyMs == null ? "—" : formatMs(rhythm.averageDailyMs) },
    { icon: <Moon size={15} />, label: "Activity Consistency", value: rhythm.consistency == null ? "—" : `${rhythm.consistency}%` },
  ];
  return (
    <div className="grid grid-cols-1 gap-2.5 sm:grid-cols-2" title={`${activeDays} active day(s) with recorded activity`}>
      {blocks.map((block) => (
        <div key={block.label} className="rounded-xl bg-accent-soft/60 p-3">
          <div className="mb-2 flex items-center gap-2 text-accent-ink">{block.icon}<span className="text-[11px] font-medium text-muted">{block.label}</span></div>
          <div className="text-base font-semibold tabular-nums text-fg">{block.value}</div>
        </div>
      ))}
    </div>
  );
}

export function PatternsWorthLookBody({ anomalies }: { anomalies: AnomalyIndicator[] }) {
  const [open, setOpen] = useState<string | null>(null);
  return (
    <SectionCard icon={<Info size={17} />} title="Patterns Worth a Second Look" hint="Data-quality patterns, not findings about a person">
      {anomalies.length === 0 && (
        <p className="text-sm text-muted">No patterns require a second look in this period.</p>
      )}
      <div className="divide-y divide-border/60">
        {anomalies.map((a) => {
          const expanded = open === a.code;
          const title = a.code === "active_without_connection"
            ? "Activity reported while no connection was recorded"
            : a.code === "late_bulk_delivery"
              ? "A large share of activity arrived more than a day late"
              : a.code.replaceAll("_", " ").replace(/\b\w/g, (c) => c.toUpperCase());
          return (
            <div key={a.code} className="py-2 first:pt-0 last:pb-0">
              <button
                type="button"
                aria-expanded={expanded}
                onClick={() => setOpen(expanded ? null : a.code)}
                className="flex w-full items-center gap-3 rounded-lg text-left"
              >
                {a.level === "review" ? <AlertTriangle size={16} className="shrink-0 text-warning" /> : <Info size={16} className="shrink-0 text-accent-ink" />}
                <span className="min-w-0 flex-1">
                  <span className="block text-sm font-medium text-fg">{title}</span>
                  <span className="block text-xs text-muted">{a.level === "review" ? "Review required" : "For information"} · {a.days} affected day(s)</span>
                </span>
                {a.value > 0 && <span className="text-xs tabular-nums text-muted">{formatMs(a.value)}</span>}
                {expanded ? <ChevronUp size={16} /> : <ChevronDown size={16} />}
              </button>
              {expanded && (
                <p className="ml-7 mt-2 text-xs text-muted">
                  This pattern was generated from the existing activity rollups. It describes the report and not an individual's behavior or verified presence.
                </p>
              )}
            </div>
          );
        })}
      </div>
    </SectionCard>
  );
}

function Legend({ color, label, value, hint }: { color: string; label: string; value: string; hint?: string }) {
  return (
    <div>
      <dt className="flex items-center gap-1.5 text-xs text-muted">
        <span className="h-2 w-2 rounded-full" style={{ background: color }} />
        {label}
      </dt>
      <dd className="mt-1 text-xl font-semibold tabular-nums text-fg">{value}</dd>
      {hint && <p className="text-[11px] text-muted">{hint}</p>}
    </div>
  );
}

export function TodayWorkBody({
  data,
  firstActivityAt,
  lastActivityAt,
  timeZone,
  isLoading,
  hasError,
  timelineLoading,
  timelineError,
}: {
  data?: ActivitySummaryDTO;
  firstActivityAt?: string | null;
  lastActivityAt?: string | null;
  timeZone: string;
  isLoading: boolean;
  hasError: boolean;
  timelineLoading: boolean;
  timelineError: boolean;
}) {
  if (isLoading) return <p role="status" className="text-sm text-muted">Loading today's activity…</p>;
  if (hasError) return <p role="alert" className="text-sm text-danger">Today's activity could not be loaded. Check your connection and try again.</p>;
  // One source for segments, legend and centre total (all ms from the summary).
  const { activeMs, idleMs, awayMs, meetingMs, totalMs: total } = todayWorkDurations(data);
  const rows = [
    { label: "Active", ms: activeMs, color: "var(--color-chart-ink)" },
    { label: "Idle", ms: idleMs, color: "var(--color-chart-blue, #4f78ff)" },
    { label: "Away", ms: awayMs, color: "#f59e0b" },
    { label: "In Meetings", ms: meetingMs, color: "#a78bfa" },
  ];
  const totalLabel = formatTotalDuration(total);
  // Keep the total on one line inside the ring's ~90px inner circle; only an
  // extreme value (>10 chars) steps down to a small size and may wrap in two.
  const n = totalLabel.length;
  const totalClass = n <= 4 ? "text-xl whitespace-nowrap" : n <= 6 ? "text-lg whitespace-nowrap" : n <= 8 ? "text-base whitespace-nowrap" : n <= 10 ? "text-sm whitespace-nowrap" : "max-w-[4.5rem] text-xs [overflow-wrap:anywhere]";
  let offset = 0;
  const radius = 48;
  const circumference = 2 * Math.PI * radius;
  return (
    <div className="flex h-full flex-col">
      <div className="flex min-w-0 max-w-full flex-wrap items-center justify-center gap-x-6 gap-y-4 pb-5">
        <div className="relative h-32 w-32 shrink-0">
          <svg viewBox="0 0 120 120" className="block h-full w-full" role="img" aria-label={`Today's activity distribution, total ${totalLabel}`}>
            <circle cx="60" cy="60" r={radius} fill="none" stroke="var(--color-chart-grid)" strokeWidth="12" />
            {rows.map((row) => {
              const length = total > 0 ? (row.ms / total) * circumference : 0;
              const dashOffset = -offset;
              offset += length;
              return row.ms > 0 ? (
                <circle key={row.label} cx="60" cy="60" r={radius} fill="none" stroke={row.color} strokeWidth="12"
                  strokeDasharray={`${length} ${circumference - length}`} strokeDashoffset={dashOffset} transform="rotate(-90 60 60)">
                  <title>{`${row.label}: ${formatMs(row.ms)}${total > 0 ? ` (${Math.round((row.ms / total) * 100)}%)` : ""}`}</title>
                </circle>
              ) : null;
            })}
          </svg>
          <div className="pointer-events-none absolute inset-0 flex flex-col items-center justify-center text-center">
            <span data-testid="today-work-total" className={`text-center font-semibold leading-tight tabular-nums text-fg ${totalClass}`}>{totalLabel}</span>
            <span className="text-[10px] text-muted">Total</span>
          </div>
        </div>
        <dl className="m-0 box-border w-full min-w-[min(10rem,100%)] max-w-[14rem] flex-1 space-y-2.5">
          {rows.map((row) => (
            <div key={row.label} className="flex min-w-0 items-center gap-2 text-xs">
              <span aria-hidden="true" className="h-2.5 w-2.5 shrink-0 rounded-full" style={{ background: row.color }} />
              <dt className="min-w-0 flex-1 text-fg [overflow-wrap:anywhere]">{row.label}</dt>
              <dd className="m-0 shrink-0 whitespace-nowrap text-right tabular-nums text-muted">{formatMs(row.ms)}</dd>
            </div>
          ))}
        </dl>
      </div>
      <dl className="mt-auto grid grid-cols-3 gap-3 border-t border-border/60 pt-4">
        <div className="min-w-0"><dt className="text-[11px] text-muted">Sessions</dt><dd className="mt-1 text-sm font-semibold tabular-nums text-fg">{Number.isFinite(data?.sessions) ? data?.sessions : 0}</dd></div>
        <div className="min-w-0"><dt className="text-[11px] text-muted">First Activity</dt><dd className="mt-1 break-words text-sm font-semibold text-fg">{timelineError ? "Unavailable" : timelineLoading ? "…" : firstActivityAt ? new Date(firstActivityAt).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit", timeZone }) : "—"}</dd></div>
        <div className="min-w-0"><dt className="text-[11px] text-muted">Last Activity</dt><dd className="mt-1 break-words text-sm font-semibold text-fg">{timelineError ? "Unavailable" : timelineLoading ? "…" : lastActivityAt ? new Date(lastActivityAt).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit", timeZone }) : "—"}</dd></div>
      </dl>
      <p className="mt-3 text-[10px] text-muted">
        Uses telemetry reporting timezone ({timeZone}); member-specific timezone is unavailable.
      </p>
      {timelineError && (
        <p role="alert" className="mt-2 text-xs text-danger">Activity timestamps could not be loaded.</p>
      )}
    </div>
  );
}

/** Most-used applications as plain horizontal bars. `apps` is the summary's
 *  `topApps`; each row is led by a real brand icon when one exists for that
 *  executable (see appIcons.ts), falling back to the neutral initial tile. */
export function TopAppsBody({ apps }: { apps: NamedCount[] }) {
  const { t } = useTranslation("members");
  const rows = apps.filter((a) => a.valueMs > 0).slice(0, 5);
  if (rows.length === 0) return <p className="text-sm text-muted">{t("members:analytics.topApps.empty")}</p>;
  const max = Math.max(...rows.map((a) => a.valueMs));
  return (
    <ul className="m-0 list-none space-y-4 p-0">
      {rows.map((a) => {
        const name = resolveAppName(a.key);
        const AppIcon = getAppIcon(a.key);
        return (
          <li key={a.key} className="flex items-center gap-3">
            {AppIcon ? (
              <span className="flex h-8 w-8 shrink-0 items-center justify-center">
                <AppIcon size={24} />
              </span>
            ) : (
              <span className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg bg-surface-2 text-xs font-semibold text-muted">
                {name.charAt(0).toUpperCase()}
              </span>
            )}
            <div className="min-w-0 flex-1">
              <div className="flex items-baseline justify-between gap-2 text-sm">
                <span className="truncate text-fg" title={name}>{name}</span>
                <span className="shrink-0 text-xs tabular-nums text-muted">{formatMs(a.valueMs)}</span>
              </div>
              <div className="mt-1.5 h-1.5 w-full overflow-hidden rounded-bar" style={{ background: "var(--color-chart-grid)" }}>
                <div
                  className="h-full rounded-bar"
                  style={{ width: `${Math.max(3, (a.valueMs / max) * 100)}%`, background: "var(--color-chart-ink)" }}
                />
              </div>
            </div>
          </li>
        );
      })}
    </ul>
  );
}
