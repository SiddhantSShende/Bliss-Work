import { useEffect, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import {
  Activity,
  BarChart3,
  CalendarClock,
  Clock,
  History,
  Layers,
  LayoutGrid,
  LogIn,
  TrendingUp,
  Zap,
} from "lucide-react";
import { EmptyState, Spinner } from "@taskboard/ui";
import { formatMs } from "../../i18n/format";
import { useRuntime } from "../../lib/runtime";
import { qk } from "../../lib/queryBridge";
import { relativeTime } from "../../lib/relativeTime";
import { Tabs } from "../Tabs";
import { activityRanges, computeRange, type RangeKey } from "../../lib/dateRange";
import { ActivityTrendChart, MiniSparkline, WorkHeatmap } from "./MemberAnalyticsCharts";
import {
  ActivityOverviewBody,
  ActivityDistributionBody,
  PatternsWorthLookBody,
  SectionCard,
  SummaryCard,
  TodayWorkBody,
  TopAppsBody,
  WorkRhythmBody,
} from "./MemberAnalyticsParts";
import { dayInTimeZone, percentChange, previousRange, weekdayAverages } from "./memberAnalyticsData";

/** Analytics for one member. `userId` may be "me" — the server resolves it. */
export function MemberAnalytics({ userId }: { userId: string }) {
  const { t } = useTranslation("members");
  const { api } = useRuntime();
  const [range, setRange] = useState<RangeKey>("30d");
  const [clock, setClock] = useState(() => new Date());
  useEffect(() => {
    const timer = window.setInterval(() => setClock(new Date()), 60_000);
    return () => window.clearInterval(timer);
  }, []);
  const { from, to } = computeRange(range);
  const prev = previousRange(from, to);

  const { data, isLoading } = useQuery({
    queryKey: qk.activitySummary(userId, from, to),
    queryFn: () => api.activitySummary(userId, { from, to }),
  });
  // The same window one period earlier, only to put a real "vs previous period"
  // figure under the totals. Absent or empty → no comparison is drawn.
  const { data: previous } = useQuery({
    queryKey: qk.activitySummary(userId, prev.from, prev.to),
    queryFn: () => api.activitySummary(userId, prev),
  });
  const reportTimeZone =
      Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
  const todayDay = dayInTimeZone(clock, reportTimeZone);
  // The summary carries the telemetry rollup timezone. It is the available
  // reporting-day authority; no member-specific timezone is stored today.
  const { data: recent, isLoading: isTimelineLoading, isError: isTimelineError } = useQuery({
    queryKey: [...qk.activityTimeline(userId), "analytics-today", todayDay],
    enabled: !!data,
    refetchInterval: 60_000,
    queryFn: async () => {
      let cursor: string | undefined;
      let latestActivityAt: string | null = null;
      let firstActivityAt: string | null = null;
      let lastActivityAt: string | null = null;
      let hasMore = true;
      while (hasMore) {
        const page = await api.activityTimeline(userId, { cursor, limit: 200 });
        if (latestActivityAt == null) latestActivityAt = page.entries[0]?.occurredAt ?? null;
        let reachedPreviousDay = false;
        for (const entry of page.entries) {
          const entryDay = dayInTimeZone(new Date(entry.occurredAt), reportTimeZone);
          if (entryDay < todayDay) {
            reachedPreviousDay = true;
            continue;
          }
          if (entryDay === todayDay) {
            if (firstActivityAt == null || entry.occurredAt < firstActivityAt) firstActivityAt = entry.occurredAt;
            if (lastActivityAt == null || entry.occurredAt > lastActivityAt) lastActivityAt = entry.occurredAt;
          }
        }
        hasMore = !reachedPreviousDay && page.nextCursor != null;
        cursor = page.nextCursor ?? undefined;
      }
      return { latestActivityAt, firstActivityAt, lastActivityAt };
    },
  });
  const {
    data: todaySummary,
    isLoading: isTodaySummaryLoading,
    isError: isTodaySummaryError,
  } = useQuery({
    queryKey: qk.activitySummary(userId, todayDay, todayDay),
    queryFn: () => api.activitySummary(userId, { from: todayDay, to: todayDay }),
    enabled: !!data,
    refetchInterval: 60_000,
  });

  const rangePicker = (
    <div className="flex justify-end">
      <Tabs tabs={activityRanges()} active={range} onChange={setRange} />
    </div>
  );

  if (isLoading)
    return (
      <div className="space-y-6">
        {rangePicker}
        <div className="flex justify-center p-8"><Spinner /></div>
      </div>
    );
  if (!data)
    return (
      <div className="space-y-6">
        {rangePicker}
        <EmptyState
          icon={<BarChart3 size={22} />}
          title={t("members:analytics.empty.title")}
          hint={t("members:analytics.empty.hint")}
        />
      </div>
    );

  const activeDays = data.days.filter((d) => d.activeMs > 0).length;
  const latestRecordedAt = recent?.latestActivityAt;
  const lastActiveAt = latestRecordedAt &&
    dayInTimeZone(new Date(latestRecordedAt), reportTimeZone) >= from &&
    dayInTimeZone(new Date(latestRecordedAt), reportTimeZone) <= to
    ? latestRecordedAt
    : null;
  const change = (cur: number, before: number | undefined) =>
    previous ? percentChange(cur, before ?? 0) : null;
  // Chronological per-day series for the KPI cards' sparklines — real rollup
  // data for the selected member and range, never fabricated. Days without a
  // rollup row are 0, not skipped, so the bars still read left-to-right as time.
  const sortedDays = [...data.days].sort((a, b) => (a.day < b.day ? -1 : a.day > b.day ? 1 : 0));
  const activeMsSeries = sortedDays.map((d) => d.activeMs);
  const sessionsSeries = sortedDays.map((d) => d.sessions);
  const eventsSeries = sortedDays.map((d) => d.events);
  // "Last Active" has no magnitude of its own to chart — only recency — so its
  // sparkline instead shows which of those same days had any activity at all,
  // the frequency pattern behind the "N minutes ago" headline.
  const activeDaySeries = sortedDays.map((d) => (d.activeMs > 0 ? 1 : 0));


  return (
    <div className="space-y-5">
      {rangePicker}
      {data.days.length === 0 && (
        <p className="rounded-xl border border-border/60 bg-surface px-4 py-3 text-sm text-muted">
          {t("members:analytics.empty.title")} — {t("members:analytics.empty.hint")}
        </p>
      )}

      <div className="grid grid-cols-2 gap-4 lg:grid-cols-4">
        <SummaryCard
          icon={<Clock size={16} />}
          label={t("members:analytics.summary.activeTime")}
          value={formatMs(data.totalActiveMs)}
          hint={t("members:analytics.summary.acrossDays", { count: activeDays })}
          change={change(data.totalActiveMs, previous?.totalActiveMs)}
          sparkline={<MiniSparkline values={activeMsSeries} color="var(--color-chart-ink)" title={t("members:analytics.summary.activeTime")} />}
        />
        <SummaryCard
          icon={<LogIn size={16} />}
          label={t("members:analytics.summary.sessions")}
          value={String(data.sessions)}
          hint={t("members:analytics.summary.sessionsHint")}
          change={change(data.sessions, previous?.sessions)}
          sparkline={<MiniSparkline values={sessionsSeries} color="var(--color-chart-ink)" title={t("members:analytics.summary.sessions")} />}
        />
        <SummaryCard
          icon={<Zap size={16} />}
          label={t("members:analytics.summary.events")}
          value={String(data.events)}
          hint={t("members:analytics.summary.eventsHint")}
          change={change(data.events, previous?.events)}
          sparkline={<MiniSparkline values={eventsSeries} color="var(--color-chart-ink)" title={t("members:analytics.summary.events")} />}
        />
        <SummaryCard
          icon={<History size={16} />}
          label={t("members:analytics.summary.lastActive")}
          value={!isTimelineError && lastActiveAt ? relativeTime(lastActiveAt) : "—"}
          hint={
            isTimelineError
              ? "Activity could not be loaded"
              : lastActiveAt
              ? new Date(lastActiveAt).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short", timeZone: reportTimeZone })
              : t("members:analytics.summary.lastActiveNone")
          }
          sparkline={<MiniSparkline values={activeDaySeries} color="var(--color-chart-context)" title={t("members:analytics.summary.lastActive")} />}
        />
      </div>

      <div className="grid grid-cols-1 gap-4 lg:grid-cols-[minmax(0,1.4fr)_minmax(0,1fr)]">
        <SectionCard
          icon={<Activity size={17} />}
          title="Activity Distribution"
          hint="Recorded time by activity category"
        >
          <ActivityDistributionBody data={data} />
        </SectionCard>
        <SectionCard
          icon={<CalendarClock size={17} />}
          title="Work Rhythm Insights"
          hint="Patterns in the selected period"
        >
          <WorkRhythmBody data={data} from={from} to={to} />
        </SectionCard>
      </div>

      <PatternsWorthLookBody anomalies={data.anomalies ?? []} />

      <div className="grid grid-cols-1 gap-4 lg:grid-cols-2 xl:grid-cols-[minmax(0,1.25fr)_minmax(0,1fr)_minmax(0,1fr)]">
        <SectionCard
          className="lg:col-span-2 xl:col-span-1"
          icon={<Activity size={17} />}
          title={t("members:analytics.overview.title")}
          hint={t("members:analytics.overview.hint")}
        >
          <ActivityOverviewBody data={data} from={from} to={to} />
        </SectionCard>
        <SectionCard
          icon={<LayoutGrid size={17} />}
          title={t("members:analytics.topApps.title")}
          hint={t("members:analytics.topApps.hint")}
        >
          <TopAppsBody apps={data.topApps} />
        </SectionCard>
        <SectionCard
          icon={<Layers size={17} />}
          title="Today's Work"
          hint={`Reporting timezone: ${reportTimeZone}`}
        >
          <TodayWorkBody
            data={todaySummary}
            firstActivityAt={recent?.firstActivityAt}
            lastActivityAt={recent?.lastActivityAt}
            timeZone={reportTimeZone}
            isLoading={isTodaySummaryLoading}
            hasError={isTodaySummaryError}
            timelineLoading={isTimelineLoading}
            timelineError={isTimelineError}
          />
        </SectionCard>
      </div>

      <div className="grid grid-cols-1 gap-4 lg:grid-cols-[minmax(0,1.3fr)_minmax(0,1fr)]">
        <SectionCard
          icon={<CalendarClock size={17} />}
          title={t("members:analytics.work.title")}
          hint={t("members:analytics.work.hint")}
        >
          <WorkHeatmap slots={data.dailySlots} />
        </SectionCard>
        <SectionCard
          icon={<TrendingUp size={17} />}
          title={t("members:analytics.trend.title")}
          hint={t("members:analytics.trend.hint")}
        >
          <ActivityTrendChart points={weekdayAverages(data.days, from, to)} />
        </SectionCard>
      </div>
    </div>
  );
}
