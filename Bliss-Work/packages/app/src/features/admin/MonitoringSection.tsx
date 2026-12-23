/**
 * Infra/observability monitoring — /admin/dashboard/monitoring.
 *
 * Reads only from /admin/v1/monitoring/* (auth-svc), which itself only ever
 * reports real Prometheus/Alertmanager queries or `available: false` with a
 * reason — nothing here invents a number. Grafana is linked out to, not
 * embedded: the dev compose stack runs it with anonymous admin access for
 * local convenience, which is not a safe posture to iframe into an
 * authenticated admin surface.
 */
import { useState } from "react";
import { ExternalLink, ServerCrash } from "lucide-react";
import { Badge, Button } from "@taskboard/ui";
import type { AdminApi } from "./api";
import {
  DataTable,
  ErrorBlock,
  LoadingBlock,
  MetricCard,
  Panel,
  SectionHeading,
  Td,
  Th,
  UnavailableBanner,
  formatDateTime,
  useAdminData,
} from "./ui";
import type { Metric } from "./types";

type RangeKey = "15m" | "1h" | "6h" | "24h";

const RANGES: Array<{ key: RangeKey; label: string }> = [
  { key: "15m", label: "15m" },
  { key: "1h", label: "1h" },
  { key: "6h", label: "6h" },
  { key: "24h", label: "24h" },
];

interface MonitoringOverview {
  available: boolean;
  reason: string | null;
  scrapeTargetsHealthy?: number;
  scrapeTargetsUnhealthy?: number;
  scrapeTargetsTotal?: number;
  requestRate?: Metric;
  errorRatePct?: Metric;
  p99LatencySeconds?: Metric;
  cpuCoresUsed?: Metric;
  memoryBytesUsed?: Metric;
}

interface MonitoringServiceRow {
  service: string;
  status: "healthy" | "degraded" | "down" | "unknown";
  targetsUp: number;
  targetsTotal: number;
  lastScrape: string | null;
  lastError: string | null;
  requestRate: Metric;
  errorRatePct: Metric;
  p99LatencySeconds: Metric;
}

interface MonitoringServices {
  available: boolean;
  reason: string | null;
  services?: MonitoringServiceRow[];
}

interface TimeseriesSeries {
  available: boolean;
  reason: string | null;
  points: Array<{ t: number; value: number }>;
}

interface MonitoringTimeseries {
  available: boolean;
  reason: string | null;
  range?: RangeKey;
  series?: Record<string, TimeseriesSeries>;
}

interface MonitoringAlert {
  name: string;
  severity: string;
  service: string | null;
  status: string | null;
  startsAt: string | null;
  summary: string | null;
}

interface MonitoringAlerts {
  available: boolean;
  reason: string | null;
  alerts?: MonitoringAlert[];
}

interface MonitoringLinks {
  grafanaUrl: string;
}

function statusTone(status: string): "success" | "warning" | "danger" | "neutral" {
  if (status === "healthy") return "success";
  if (status === "degraded") return "warning";
  if (status === "down") return "danger";
  return "neutral";
}

function formatSeconds(value: number | null): string {
  if (value === null) return "—";
  if (value < 1) return `${Math.round(value * 1000)} ms`;
  return `${value.toFixed(2)} s`;
}

function formatRatePerSec(value: number | null): string {
  if (value === null) return "—";
  return `${value.toFixed(2)} /s`;
}

function formatPct(value: number | null): string {
  if (value === null) return "—";
  return `${value.toFixed(2)}%`;
}

export function MonitoringSection({ api }: { api: AdminApi }) {
  const [range, setRange] = useState<RangeKey>("1h");

  const overview = useAdminData<MonitoringOverview>(api, "/monitoring/overview");
  const services = useAdminData<MonitoringServices>(api, "/monitoring/services");
  const timeseries = useAdminData<MonitoringTimeseries>(api, "/monitoring/timeseries", { range });
  const alerts = useAdminData<MonitoringAlerts>(api, "/monitoring/alerts");
  const links = useAdminData<MonitoringLinks>(api, "/monitoring/links");

  return (
    <div className="space-y-6">
      <SectionHeading
        eyebrow="Operations"
        title="System monitoring"
        description="Live Prometheus/Alertmanager data. Anything not currently measurable reads as N/A rather than a fabricated value."
        actions={
          links.data?.grafanaUrl && (
            <Button
              size="sm"
              variant="secondary"
              onClick={() => window.open(links.data!.grafanaUrl, "_blank", "noopener,noreferrer")}
            >
              Open Grafana <ExternalLink className="h-3.5 w-3.5" />
            </Button>
          )
        }
      />

      <OverviewPanel data={overview.data} loading={overview.loading} error={overview.error} onRetry={overview.reload} />

      <Panel title="Service monitoring" description="One row per Prometheus scrape job (infra/observability/prometheus.yml).">
        <ServiceTable data={services.data} loading={services.loading} error={services.error} onRetry={services.reload} />
      </Panel>

      <Panel
        title="Performance"
        description="Time-series pulled from Prometheus for the selected window."
        actions={
          <div className="flex gap-1 rounded-lg border border-border p-0.5">
            {RANGES.map((r) => (
              <button
                key={r.key}
                type="button"
                onClick={() => setRange(r.key)}
                className={`rounded-md px-2.5 py-1 text-xs font-medium transition-colors ${
                  range === r.key ? "bg-accent-soft text-accent-ink" : "text-muted hover:text-fg"
                }`}
              >
                {r.label}
              </button>
            ))}
          </div>
        }
      >
        <ChartsPanel data={timeseries.data} loading={timeseries.loading} error={timeseries.error} onRetry={timeseries.reload} />
      </Panel>

      <Panel title="Alerts & incidents" description="Active alerts from Alertmanager (infra/observability/alertmanager).">
        <AlertsPanel data={alerts.data} loading={alerts.loading} error={alerts.error} onRetry={alerts.reload} />
      </Panel>
    </div>
  );
}

function OverviewPanel({
  data,
  loading,
  error,
  onRetry,
}: {
  data: MonitoringOverview | undefined;
  loading: boolean;
  error: string | null;
  onRetry: () => void;
}) {
  if (loading) return <LoadingBlock label="Loading monitoring overview…" />;
  if (error) return <ErrorBlock message={error} onRetry={onRetry} />;
  if (!data) return null;
  if (!data.available) {
    return <UnavailableBanner reason={data.reason ?? "Prometheus is not reachable from auth-svc."} />;
  }

  const healthy = data.scrapeTargetsHealthy ?? 0;
  const total = data.scrapeTargetsTotal ?? 0;
  const unhealthy = data.scrapeTargetsUnhealthy ?? 0;

  return (
    <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-5">
      <div className="h-full rounded-2xl border border-border/70 bg-surface p-4">
        <p className="text-xs font-medium text-muted">Scrape targets</p>
        <p className="mt-1 text-2xl font-semibold tracking-tight tabular-nums text-fg">
          {healthy}/{total}
        </p>
        <p className="mt-1 text-[11px] text-muted">
          {unhealthy > 0 ? (
            <span className="font-medium text-danger">{unhealthy} unhealthy</span>
          ) : (
            "All scrape targets healthy"
          )}
        </p>
      </div>
      <MetricCard label="Request rate" metric={data.requestRate} />
      <MetricCard label="Error rate" metric={data.errorRatePct} />
      <MetricCard label="p99 latency" metric={data.p99LatencySeconds} />
      <MetricCard label="CPU used" metric={data.cpuCoresUsed} hint="Sum across containers (cAdvisor)" />
    </div>
  );
}

function ServiceTable({
  data,
  loading,
  error,
  onRetry,
}: {
  data: MonitoringServices | undefined;
  loading: boolean;
  error: string | null;
  onRetry: () => void;
}) {
  if (loading) return <LoadingBlock label="Loading services…" />;
  if (error) return <ErrorBlock message={error} onRetry={onRetry} />;
  if (!data) return null;
  if (!data.available) {
    return <UnavailableBanner reason={data.reason ?? "Prometheus is not reachable from auth-svc."} />;
  }
  const rows = data.services ?? [];
  if (rows.length === 0) {
    return <p className="py-8 text-center text-sm text-muted">No scrape targets are configured.</p>;
  }

  return (
    <DataTable>
      <thead>
        <tr>
          <Th>Service</Th>
          <Th>Status</Th>
          <Th>Targets up</Th>
          <Th>Last scrape</Th>
          <Th>Request rate</Th>
          <Th>Error rate</Th>
          <Th>p99 latency</Th>
        </tr>
      </thead>
      <tbody>
        {rows.map((row) => (
          <tr key={row.service}>
            <Td className="font-medium">{row.service}</Td>
            <Td>
              <Badge tone={statusTone(row.status)}>{row.status}</Badge>
              {row.lastError && (
                <p className="mt-1 max-w-xs truncate text-[11px] text-danger" title={row.lastError}>
                  {row.lastError}
                </p>
              )}
            </Td>
            <Td>
              {row.targetsUp}/{row.targetsTotal}
            </Td>
            <Td>{formatDateTime(row.lastScrape)}</Td>
            <Td>{row.requestRate.available ? formatRatePerSec(row.requestRate.value) : "N/A"}</Td>
            <Td>{row.errorRatePct.available ? formatPct(row.errorRatePct.value) : "N/A"}</Td>
            <Td>{row.p99LatencySeconds.available ? formatSeconds(row.p99LatencySeconds.value) : "N/A"}</Td>
          </tr>
        ))}
      </tbody>
    </DataTable>
  );
}

const CHART_SPECS: Array<{ key: string; label: string; unit: "rate" | "pct" | "seconds" | "cores" | "bytes" }> = [
  { key: "requestRate", label: "Requests per second", unit: "rate" },
  { key: "errorRate4xx", label: "HTTP 4xx per second", unit: "rate" },
  { key: "errorRate5xx", label: "HTTP 5xx per second", unit: "rate" },
  { key: "latencyP99Seconds", label: "p99 latency", unit: "seconds" },
  { key: "cpuCoresUsed", label: "CPU used (cores)", unit: "cores" },
  { key: "memoryBytesUsed", label: "Memory used", unit: "bytes" },
];

function formatBytes(value: number): string {
  if (value >= 1e9) return `${(value / 1e9).toFixed(2)} GB`;
  if (value >= 1e6) return `${(value / 1e6).toFixed(1)} MB`;
  if (value >= 1e3) return `${(value / 1e3).toFixed(1)} KB`;
  return `${Math.round(value)} B`;
}

function formatChartValue(value: number, unit: (typeof CHART_SPECS)[number]["unit"]): string {
  if (unit === "pct") return `${value.toFixed(2)}%`;
  if (unit === "seconds") return formatSeconds(value);
  if (unit === "cores") return `${value.toFixed(2)}`;
  if (unit === "bytes") return formatBytes(value);
  return `${value.toFixed(2)}/s`;
}

function ChartsPanel({
  data,
  loading,
  error,
  onRetry,
}: {
  data: MonitoringTimeseries | undefined;
  loading: boolean;
  error: string | null;
  onRetry: () => void;
}) {
  if (loading) return <LoadingBlock label="Loading charts…" />;
  if (error) return <ErrorBlock message={error} onRetry={onRetry} />;
  if (!data) return null;
  if (!data.available) {
    return <UnavailableBanner reason={data.reason ?? "Prometheus is not reachable from auth-svc."} />;
  }
  const series = data.series ?? {};

  return (
    <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
      {CHART_SPECS.map((spec) => {
        const s = series[spec.key];
        return (
          <div key={spec.key} className="rounded-xl border border-border/70 p-3">
            <p className="text-xs font-medium text-muted">{spec.label}</p>
            {s?.available && s.points.length > 1 ? (
              <TimeSeriesChart points={s.points} unit={spec.unit} />
            ) : (
              <p className="mt-6 pb-4 text-center text-sm text-muted">
                N/A{s?.reason ? ` — ${s.reason}` : ""}
              </p>
            )}
          </div>
        );
      })}
    </div>
  );
}

/**
 * Inline-SVG line chart, matching the house style of ui.tsx's MiniTrend
 * (this codebase has no charting library dependency — see package.json).
 */
function TimeSeriesChart({
  points,
  unit,
}: {
  points: Array<{ t: number; value: number }>;
  unit: (typeof CHART_SPECS)[number]["unit"];
}) {
  const width = 320;
  const height = 72;
  const values = points.map((p) => p.value);
  const max = Math.max(...values, 0);
  const min = Math.min(...values, 0);
  const span = max - min || 1;
  const path = points
    .map((p, index) => {
      const x = points.length === 1 ? 0 : (index / (points.length - 1)) * width;
      const y = height - ((p.value - min) / span) * (height - 4) - 2;
      return `${x.toFixed(1)},${y.toFixed(1)}`;
    })
    .join(" ");
  const last = values[values.length - 1] ?? null;

  return (
    <div className="mt-2">
      <svg className="block w-full" width={width} height={height} viewBox={`0 0 ${width} ${height}`} preserveAspectRatio="none" aria-hidden="true">
        <polyline points={path} fill="none" stroke="var(--color-chart-ink)" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
      <div className="mt-1 flex items-center justify-between text-[11px] text-muted">
        <span>{formatChartValue(min, unit)}</span>
        <span className="font-medium text-fg">{last !== null ? formatChartValue(last, unit) : "—"}</span>
        <span>{formatChartValue(max, unit)}</span>
      </div>
    </div>
  );
}

function AlertsPanel({
  data,
  loading,
  error,
  onRetry,
}: {
  data: MonitoringAlerts | undefined;
  loading: boolean;
  error: string | null;
  onRetry: () => void;
}) {
  if (loading) return <LoadingBlock label="Loading alerts…" />;
  if (error) return <ErrorBlock message={error} onRetry={onRetry} />;
  if (!data) return null;
  if (!data.available) {
    return <UnavailableBanner reason={data.reason ?? "Alertmanager is not reachable from auth-svc."} />;
  }
  const alerts = data.alerts ?? [];
  if (alerts.length === 0) {
    return (
      <div className="flex items-center gap-2 py-6 text-sm text-muted">
        <ServerCrash className="h-4 w-4" /> No active alerts.
      </div>
    );
  }

  return (
    <DataTable>
      <thead>
        <tr>
          <Th>Alert</Th>
          <Th>Severity</Th>
          <Th>Service</Th>
          <Th>Status</Th>
          <Th>Started</Th>
          <Th>Summary</Th>
        </tr>
      </thead>
      <tbody>
        {alerts.map((alert, index) => (
          <tr key={`${alert.name}-${index}`}>
            <Td className="font-medium">{alert.name}</Td>
            <Td>
              <Badge tone={alert.severity === "critical" ? "danger" : alert.severity === "warning" ? "warning" : "neutral"}>
                {alert.severity}
              </Badge>
            </Td>
            <Td>{alert.service ?? "—"}</Td>
            <Td>{alert.status ?? "—"}</Td>
            <Td>{formatDateTime(alert.startsAt)}</Td>
            <Td className="max-w-sm">
              <span className="block truncate" title={alert.summary ?? undefined}>
                {alert.summary ?? "—"}
              </span>
            </Td>
          </tr>
        ))}
      </tbody>
    </DataTable>
  );
}
