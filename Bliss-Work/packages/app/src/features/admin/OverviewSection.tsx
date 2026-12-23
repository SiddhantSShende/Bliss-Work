import { useMemo } from "react";
import { AlertCircle, ArrowUpRight, Database, Globe2, RefreshCw, ShieldCheck, Users } from "lucide-react";
import { BarChart, Button, RankedBars } from "@taskboard/ui";
import type { AdminApi } from "./api";
import type { AlertsResponse, OverviewResponse } from "./types";
import { useAdminData } from "./ui";
import {
  MetricCard,
  Panel,
  SectionHeading,
  ErrorBlock,
  LoadingBlock,
  StatusBadge,
  UnavailableBanner,
  formatDate,
  formatDateTime,
  shortId,
} from "./ui";

export interface AdminFilters {
  from: string;
  to: string;
  platform: string;
  workspace: string;
  currency: string;
}

function filterParams(filters: AdminFilters): Record<string, string> {
  return {
    from: filters.from,
    to: filters.to,
    platform: filters.platform,
    workspace: filters.workspace,
    currency: filters.currency,
  };
}

function metricValue(metrics: Record<string, { value: number | null }>, key: string): number {
  return metrics[key]?.value ?? 0;
}

export function OverviewSection({ api, filters }: { api: AdminApi; filters: AdminFilters }) {
  const overview = useAdminData<OverviewResponse>(api, "/overview", filterParams(filters));
  const alerts = useAdminData<AlertsResponse>(api, "/alerts", { status: "open", limit: 5 });

  const data = overview.data;
  const activityTrend = useMemo(
    () => data?.timeseries.activity.slice(-14).map((row) => row.activeUsers) ?? [],
    [data],
  );
  const userTrend = useMemo(
    () => data?.timeseries.users.slice(-14).map((row) => row.newUsers) ?? [],
    [data],
  );
  const creditTrend = useMemo(
    () => data?.timeseries.purchasedCredits.slice(-14).map((row) => row.credits) ?? [],
    [data],
  );

  if (overview.loading) return <LoadingBlock label="Loading platform overview…" />;
  if (overview.error) return <ErrorBlock message={overview.error} onRetry={overview.reload} />;
  if (!data) return null;

  const activityBars = data.timeseries.activity.map((row) => ({
    label: row.date,
    value: row.activeUsers,
    title: `${row.date}: ${row.activeUsers} active users`,
  }));

  const onlineNow = metricValue(data.metrics, "dau");
  const mauMetric = data.metrics.mau;

  return (
    <div className="space-y-5">
      <SectionHeading
        eyebrow="Platform overview"
        title="Everything happening across BlissWork"
        description="Platform-wide analytics. Lifetime totals are labelled; everything else is scoped to the selected UTC date range unless stated otherwise."
        actions={
          <>
            <Button size="sm" variant="secondary" onClick={overview.reload} loading={overview.refreshing}>
              <RefreshCw className="h-3.5 w-3.5" /> Refresh
            </Button>
            <span className="text-[11px] text-muted">Generated {formatDateTime(data.generatedAt)}</span>
          </>
        }
      />

      <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-4">
        <MetricCard label="Total registered users" metric={data.metrics.totalUsers} trend={userTrend} emphasis />
        <MetricCard label="Daily active accounts" metric={data.metrics.dau} trend={activityTrend} />
        <MetricCard label="Monthly active accounts" metric={data.metrics.mau} trend={activityTrend} />
        <MetricCard label="Total workspaces" metric={data.metrics.totalWorkspaces} emphasis />
      </div>

      <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-4">
        <MetricCard label="Credits purchased" metric={data.metrics.creditsPurchased} trend={creditTrend} />
        <MetricCard label="Credits consumed" metric={data.metrics.creditsConsumed} />
        <MetricCard label="Outstanding credits" metric={data.metrics.creditsOutstanding} />
        <MetricCard label="Revenue" metric={data.metrics.totalRevenue} />
      </div>

      <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-4">
        <MetricCard label="Active free trials" metric={data.metrics.activeTrials} />
        <MetricCard label="Active exemptions" metric={data.metrics.activeExemptions} />
        <MetricCard label="Website visitors" metric={data.metrics.websiteVisitors} />
        <MetricCard label="App downloads" metric={data.metrics.appDownloads} />
      </div>

      <div className="grid gap-4 xl:grid-cols-[minmax(0,1.55fr)_minmax(0,1fr)]">
        <Panel
          title="Activity over time"
          description="Distinct active workspace accounts per UTC day, from telemetry rollups."
        >
          {activityBars.length > 1 ? (
            <BarChart
              data={activityBars.slice(-31)}
              height={190}
              format={(value) => value.toLocaleString()}
              valueLabel="Active accounts"
            />
          ) : data.activityUnavailableReason ? (
            <UnavailableBanner
              title="Activity data is unavailable"
              reason={data.activityUnavailableReason}
            />
          ) : (
            <div className="flex min-h-40 items-center justify-center rounded-lg border border-dashed border-border text-sm text-muted">
              No daily activity recorded for this range.
            </div>
          )}
        </Panel>

        <Panel
          title="Platform mix"
          description="Telemetry session source plus coarse device label. Android is listed as unavailable, not zero."
        >
          <div className="space-y-2">
            {data.platforms.map((row) => (
              <div key={row.key} className="rounded-xl border border-border/60 p-3">
                <div className="flex items-center justify-between gap-2">
                  <div className="flex items-center gap-2 text-sm font-medium text-fg">
                    {row.key === "android" ? <Globe2 className="h-4 w-4 text-muted" /> : <Database className="h-4 w-4 text-accent-ink" />}
                    {row.platform}
                  </div>
                  {row.available ? (
                    <span className="text-sm font-semibold tabular-nums text-fg">
                      {(row.users ?? 0).toLocaleString()} users
                    </span>
                  ) : (
                    <span className="text-xs text-warning">Unavailable</span>
                  )}
                </div>
                {row.available ? (
                  <p className="mt-1 text-xs text-muted">
                    {(row.sessions ?? 0).toLocaleString()} sessions
                    {typeof row.avgSessionMinutes === "number" ? ` · ${row.avgSessionMinutes} min average` : ""}
                  </p>
                ) : (
                  <p className="mt-1 text-xs text-muted">{row.reason}</p>
                )}
              </div>
            ))}
          </div>
        </Panel>
      </div>

      <div className="grid gap-4 xl:grid-cols-3">
        <Panel title="Top modules" description="Activity surface, ranked by recorded events.">
          {data.topModulesUnavailableReason ? (
            <UnavailableBanner title="Module usage is unavailable" reason={data.topModulesUnavailableReason} />
          ) : (
            <RankedBars
              data={data.topModules.map((row) => ({
                key: row.key,
                label: row.name,
                value: row.events,
              }))}
              max={8}
              format={(value) => value.toLocaleString()}
              emptyHint="No module usage recorded for this range."
            />
          )}
        </Panel>

        <Panel title="Open alerts" description="Measured volume/anomaly conditions, not fraud determinations.">
          {alerts.loading ? (
            <LoadingBlock label="Loading alerts…" />
          ) : alerts.error ? (
            <p className="text-sm text-muted">{alerts.error}</p>
          ) : (alerts.data?.items.length ?? 0) === 0 ? (
            <div className="flex min-h-32 flex-col items-center justify-center text-center">
              <ShieldCheck className="h-6 w-6 text-success" />
              <p className="mt-2 text-sm font-medium text-fg">No open alerts</p>
              <p className="text-xs text-muted">Alert scans run on demand from the Alerts section.</p>
            </div>
          ) : (
            <ul className="space-y-2">
              {alerts.data?.items.slice(0, 5).map((alert) => (
                <li key={alert.id} className="rounded-lg border border-border/60 p-2.5">
                  <div className="flex items-center justify-between gap-2">
                    <span className="truncate text-xs font-medium text-fg">{alert.title}</span>
                    <StatusBadge status={alert.severity} />
                  </div>
                  <p className="mt-1 line-clamp-2 text-[11px] text-muted">{alert.detail}</p>
                </li>
              ))}
            </ul>
          )}
        </Panel>

        <Panel title="Exemptions" description="Grants that waive credit charges. Backend-enforced.">
          <div className="space-y-3">
            <div className="flex items-end justify-between">
              <div>
                <p className="text-2xl font-semibold tabular-nums text-fg">{data.exemptions.active}</p>
                <p className="text-xs text-muted">active grants</p>
              </div>
              <div className="text-right text-xs text-muted">
                <p>{data.exemptions.scheduled} scheduled</p>
                <p>{data.exemptions.expiringSoon} expiring in 7 days</p>
              </div>
            </div>
            <div className="rounded-lg bg-surface-2/70 px-3 py-2 text-[11px] text-muted">
              Precedence: <span className="font-medium text-fg">{data.exemptions.precedence}</span>
            </div>
            <p className="text-[11px] text-muted">{data.exemptions.creditsSavedReason}</p>
          </div>
        </Panel>
      </div>

      <Panel title="Data availability" description="What this dashboard can and cannot prove right now.">
        <div className="grid gap-3 md:grid-cols-3">
          {Object.entries(data.availability).map(([key, source]) => (
            <div key={key} className="rounded-xl border border-border/60 p-3">
              <div className="flex items-center justify-between gap-2">
                <span className="text-sm font-medium capitalize text-fg">{key}</span>
                <StatusBadge status={source.available ? "connected" : "not_connected"} />
              </div>
              <p className="mt-1 text-xs text-muted">{source.database}</p>
              {!source.available && source.reason && (
                <p className="mt-1 text-[11px] text-warning">{source.reason}</p>
              )}
            </div>
          ))}
        </div>
        {data.notes.length > 0 && (
          <ul className="mt-3 space-y-1.5 text-xs text-muted">
            {data.notes.map((note) => (
              <li key={note} className="flex gap-2">
                <AlertCircle className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                <span>{note}</span>
              </li>
            ))}
          </ul>
        )}
      </Panel>

      <div className="grid gap-4 lg:grid-cols-2">
        <Panel title="New accounts" description={`${formatDate(data.range.from)} → ${formatDate(data.range.to)}`}>
          <div className="grid gap-3 sm:grid-cols-2">
            <MetricCard label="New users" metric={data.newUsers} />
            <MetricCard label="New workspaces" metric={data.newWorkspaces} />
            <MetricCard label="New users who became active" metric={data.newActiveUsers} />
            <div className="rounded-xl border border-border/60 p-4">
              <p className="text-xs text-muted">Active-account share</p>
              <p className="mt-1 text-2xl font-semibold text-fg">
                {onlineNow > 0 && mauMetric?.available
                  ? `${Math.min(100, Math.round((onlineNow / Math.max(1, Number(mauMetric.value ?? 0))) * 100))}%`
                  : "—"}
              </p>
              <p className="mt-1 text-[11px] text-muted">DAU ÷ MAU, when both are available.</p>
            </div>
          </div>
        </Panel>

        <Panel title="Workspace creation" description="New workspaces per day in the selected range.">
          {data.timeseries.workspaces.length > 1 ? (
            <BarChart
              data={data.timeseries.workspaces.slice(-31).map((row) => ({
                label: row.date,
                value: row.newWorkspaces,
              }))}
              height={160}
              format={(value) => value.toLocaleString()}
              valueLabel="New workspaces"
            />
          ) : (
            <p className="py-8 text-center text-sm text-muted">No workspace creation events recorded for this range.</p>
          )}
        </Panel>
      </div>

      {!data.availability.billing.available && (
        <UnavailableBanner
          title="Billing metrics are unavailable"
          reason={
            data.availability.billing.reason ??
            "billingdb is not deployed or configured. Credits, revenue, trials and currency sections will show unavailable states rather than zeros."
          }
          action={
            <span className="inline-flex items-center gap-1 text-xs text-muted">
              <Users className="h-3.5 w-3.5" /> Configure BILLING_DATABASE_URL
            </span>
          }
        />
      )}
      <div className="flex flex-wrap items-center gap-3 text-[11px] text-muted">
        <span className="inline-flex items-center gap-1">
          <ArrowUpRight className="h-3 w-3" /> Admin audit id {shortId(data.generatedAt, 12)}
        </span>
        <span>All dates are UTC. Platform filter: {data.filters.platform ?? "all"}.</span>
        <span>Currency filter: {data.filters.currency ?? "all"}.</span>
      </div>
    </div>
  );
}
