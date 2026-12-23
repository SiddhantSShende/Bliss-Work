import { useCallback, useEffect, useRef, useState } from "react";
import { AlertTriangle, Download, Loader2, RefreshCw } from "lucide-react";
import { toast } from "sonner";
import { Badge, Button, Card } from "@taskboard/ui";
import type { AdminApi } from "./api";
import { saveDownload } from "./api";
import type { Metric } from "./types";

export interface AsyncState<T> {
  data: T | undefined;
  error: string | null;
  loading: boolean;
  refreshing: boolean;
  reload: () => void;
}

/**
 * Small fetch lifecycle for one admin endpoint.
 *
 * The sequence counter is what prevents an older, slower response from
 * overwriting a newer filter selection. It is deliberately not React Query:
 * these endpoints are read-mostly, the section unmounts on navigation, and a
 * dedicated cache would add invalidation rules for data that is always
 * range-scoped and cheap to re-request.
 */
export function useAdminData<T>(
  api: AdminApi,
  path: string,
  params?: Record<string, string | number | boolean | null | undefined>,
  enabled = true,
): AsyncState<T> {
  const paramsKey = JSON.stringify(params ?? {});
  const [state, setState] = useState<{
    data: T | undefined;
    error: string | null;
    loading: boolean;
    refreshing: boolean;
  }>({ data: undefined, error: null, loading: enabled, refreshing: false });
  const [tick, setTick] = useState(0);
  const sequence = useRef(0);

  const reload = useCallback(() => setTick((n) => n + 1), []);

  useEffect(() => {
    if (!enabled) {
      setState({ data: undefined, error: null, loading: false, refreshing: false });
      return;
    }
    const current = ++sequence.current;
    setState((prev) => ({
      data: prev.data,
      error: null,
      loading: prev.data === undefined,
      refreshing: prev.data !== undefined,
    }));
    void api
      .get<T>(path, JSON.parse(paramsKey) as Record<string, string | number | boolean | null | undefined>)
      .then((data) => {
        if (sequence.current !== current) return;
        setState({ data, error: null, loading: false, refreshing: false });
      })
      .catch((err: unknown) => {
        if (sequence.current !== current) return;
        setState((prev) => ({
          data: prev.data,
          error: err instanceof Error ? err.message : "The admin request failed.",
          loading: false,
          refreshing: false,
        }));
      });
  }, [api, path, paramsKey, enabled, tick]);

  return { ...state, reload };
}

export function LoadingBlock({ label = "Loading…" }: { label?: string }) {
  return (
    <div className="flex min-h-40 items-center justify-center gap-2 rounded-xl border border-border/60 text-sm text-muted" role="status">
      <Loader2 className="h-4 w-4 animate-spin" />
      <span>{label}</span>
    </div>
  );
}

export function ErrorBlock({ message, onRetry }: { message: string; onRetry?: () => void }) {
  return (
    <div className="rounded-xl border border-danger/35 bg-danger/5 p-4" role="alert">
      <div className="flex items-start gap-3">
        <AlertTriangle className="mt-0.5 h-5 w-5 shrink-0 text-danger" />
        <div className="min-w-0 flex-1">
          <p className="text-sm font-semibold text-fg">This section could not load</p>
          <p className="mt-1 text-sm text-muted">{message}</p>
          {onRetry && (
            <Button className="mt-3" size="sm" variant="secondary" onClick={onRetry}>
              <RefreshCw className="h-3.5 w-3.5" /> Retry
            </Button>
          )}
        </div>
      </div>
    </div>
  );
}

export function EmptyBlock({
  title,
  hint,
  action,
}: {
  title: string;
  hint?: string;
  action?: React.ReactNode;
}) {
  return (
    <div className="rounded-xl border border-dashed border-border px-6 py-12 text-center">
      <p className="text-sm font-semibold text-fg">{title}</p>
      {hint && <p className="mx-auto mt-1 max-w-lg text-sm text-muted">{hint}</p>}
      {action && <div className="mt-4 flex justify-center">{action}</div>}
    </div>
  );
}

export function UnavailableBanner({
  title = "Not available yet",
  reason,
  action,
}: {
  title?: string;
  reason: string;
  action?: React.ReactNode;
}) {
  return (
    <div className="rounded-xl border border-warning/40 bg-warning/10 p-4">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0">
          <div className="flex items-center gap-2">
            <AlertTriangle className="h-4 w-4 text-warning" />
            <p className="text-sm font-semibold text-fg">{title}</p>
          </div>
          <p className="mt-1 max-w-3xl text-sm text-muted">{reason}</p>
        </div>
        {action}
      </div>
    </div>
  );
}

export function SectionHeading({
  eyebrow,
  title,
  description,
  actions,
}: {
  eyebrow?: string;
  title: string;
  description?: string;
  actions?: React.ReactNode;
}) {
  return (
    <div className="mb-5 flex flex-wrap items-end justify-between gap-3">
      <div className="min-w-0">
        {eyebrow && (
          <p className="text-[11px] font-semibold uppercase tracking-[0.18em] text-accent-ink">{eyebrow}</p>
        )}
        <h2 className="mt-1 text-2xl font-semibold tracking-tight text-fg">{title}</h2>
        {description && <p className="mt-1 max-w-3xl text-sm text-muted">{description}</p>}
      </div>
      {actions && <div className="flex flex-wrap items-center gap-2">{actions}</div>}
    </div>
  );
}

export function Panel({
  title,
  description,
  actions,
  children,
  className = "",
}: {
  title?: string;
  description?: string;
  actions?: React.ReactNode;
  children: React.ReactNode;
  className?: string;
}) {
  return (
    <Card className={`p-4 sm:p-5 ${className}`}>
      {(title || actions) && (
        <div className="mb-4 flex flex-wrap items-start justify-between gap-3">
          <div className="min-w-0">
            {title && <h3 className="text-sm font-semibold text-fg">{title}</h3>}
            {description && <p className="mt-0.5 text-xs text-muted">{description}</p>}
          </div>
          {actions}
        </div>
      )}
      {children}
    </Card>
  );
}

export function MetricCard({
  label,
  metric,
  trend,
  hint,
  emphasis = false,
}: {
  label: string;
  metric: Metric | undefined;
  trend?: number[];
  hint?: string;
  emphasis?: boolean;
}) {
  const available = Boolean(metric?.available);
  const value = metric?.value ?? null;
  const display = !available
    ? "—"
    : value === null
      ? "—"
      : formatMetricValue(metric);
  const change = metric?.changePct ?? null;
  const changeText =
    change === null
      ? null
      : `${change > 0 ? "+" : ""}${change.toFixed(1)}% vs previous period`;
  const meta = !available
    ? (metric?.reason ?? "Not available")
    : hint
      ? hint
      : changeText ?? (metric?.lifetime ? "Lifetime total" : "Selected period");

  return (
    <div
      className={
        emphasis
          ? "rounded-2xl border border-accent/30 bg-accent-soft/40 p-4"
          : "h-full rounded-2xl border border-border/70 bg-surface p-4"
      }
    >
      <div className="flex items-start justify-between gap-2">
        <p className="text-xs font-medium text-muted">{label}</p>
        {metric?.lifetime && <Badge tone="neutral">Lifetime</Badge>}
      </div>
      <p className="mt-1 text-2xl font-semibold tracking-tight tabular-nums text-fg">{display}</p>
      <p
        className={`mt-1 line-clamp-2 text-[11px] ${
          !available ? "text-warning" : change !== null && change < 0 ? "text-muted" : "text-muted"
        }`}
        title={meta ?? undefined}
      >
        {change !== null && available && (
          <span className={change >= 0 ? "font-medium text-success" : "font-medium text-danger"}>
            {change > 0 ? "▲" : "▼"} {Math.abs(change).toFixed(1)}%
          </span>
        )}
        {change !== null && available && " · "}
        {meta}
      </p>
      {trend && trend.length > 1 && (
        <MiniTrend values={trend} />
      )}
    </div>
  );
}

function MiniTrend({ values }: { values: number[] }) {
  const width = 120;
  const height = 24;
  const max = Math.max(...values);
  const min = Math.min(...values);
  const span = max - min || 1;
  const points = values
    .map((value, index) => {
      const x = values.length === 1 ? 0 : (index / (values.length - 1)) * width;
      const y = height - ((value - min) / span) * (height - 2) - 1;
      return `${x.toFixed(1)},${y.toFixed(1)}`;
    })
    .join(" ");
  return (
    <svg className="mt-2 block" width={width} height={height} viewBox={`0 0 ${width} ${height}`} aria-hidden="true">
      <polyline points={points} fill="none" stroke="var(--color-chart-ink)" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

export function StatusBadge({ status }: { status: string }) {
  const tone =
    status === "active" || status === "connected" || status === "success" || status === "authenticated"
      ? "success"
      : status === "scheduled" || status === "exhausted" || status === "acknowledged" || status === "warning"
        ? "warning"
        : status === "revoked" || status === "expired" || status === "error" || status === "critical"
          ? "danger"
          : "neutral";
  return <Badge tone={tone}>{status.replaceAll("_", " ")}</Badge>;
}

export function ExportButton({
  api,
  path,
  params,
  label = "Export CSV",
  onDone,
}: {
  api: AdminApi;
  path: string;
  params?: Record<string, string | number | boolean | null | undefined>;
  label?: string;
  onDone?: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const download = async () => {
    setBusy(true);
    try {
      const file = await api.download(path, params);
      saveDownload(file.blob, file.filename);
      toast.success("Export downloaded");
      onDone?.();
    } catch (err) {
      toast.error(err instanceof Error ? err.message : "The export failed.");
    } finally {
      setBusy(false);
    }
  };
  return (
    <Button size="sm" variant="secondary" loading={busy} onClick={() => void download()}>
      {!busy && <Download className="h-3.5 w-3.5" />}
      {label}
    </Button>
  );
}

export function Pagination({
  page,
  pageSize,
  total,
  onChange,
}: {
  page: number;
  pageSize: number;
  total: number;
  onChange: (page: number) => void;
}) {
  const pages = Math.max(1, Math.ceil(total / pageSize));
  if (pages <= 1) return null;
  return (
    <div className="mt-4 flex flex-wrap items-center justify-between gap-2 text-xs text-muted">
      <span>
        Page {page} of {pages} · {total.toLocaleString()} rows
      </span>
      <div className="flex gap-2">
        <Button size="sm" variant="secondary" disabled={page <= 1} onClick={() => onChange(page - 1)}>
          Previous
        </Button>
        <Button size="sm" variant="secondary" disabled={page >= pages} onClick={() => onChange(page + 1)}>
          Next
        </Button>
      </div>
    </div>
  );
}

export function DataTable({ children }: { children: React.ReactNode }) {
  return (
    <div className="overflow-x-auto rounded-xl border border-border/70">
      <table className="w-full min-w-[680px] border-collapse text-left text-sm">{children}</table>
    </div>
  );
}

export function Th({ children, className = "" }: { children: React.ReactNode; className?: string }) {
  return (
    <th scope="col" className={`border-b border-border/70 bg-surface-2/60 px-3 py-2.5 text-[11px] font-semibold uppercase tracking-wide text-muted ${className}`}>
      {children}
    </th>
  );
}

export function Td({ children, className = "" }: { children: React.ReactNode; className?: string }) {
  return <td className={`border-b border-border/50 px-3 py-2.5 align-top text-fg ${className}`}>{children}</td>;
}

export function formatMetricValue(metric: Metric | undefined): string {
  if (!metric || metric.value === null) return "—";
  if (metric.unit === "cents") {
    return formatCents(metric.value, metric.currency ?? null);
  }
  return metric.value.toLocaleString();
}

export function formatCents(cents: number, currency: string | null): string {
  if (!currency) return `${(cents / 100).toLocaleString(undefined, { maximumFractionDigits: 2 })} (minor units)`;
  try {
    return new Intl.NumberFormat(undefined, {
      style: "currency",
      currency,
      maximumFractionDigits: 2,
    }).format(cents / 100);
  } catch {
    return `${currency} ${(cents / 100).toFixed(2)}`;
  }
}

export function formatDateTime(value: string | null | undefined): string {
  if (!value) return "—";
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return "—";
  return date.toLocaleString(undefined, {
    year: "numeric",
    month: "short",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  });
}

export function formatDate(value: string | null | undefined): string {
  if (!value) return "—";
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  return date.toLocaleDateString(undefined, { year: "numeric", month: "short", day: "2-digit" });
}

export function shortId(value: string | null | undefined, length = 8): string {
  if (!value) return "—";
  return value.length > length ? `${value.slice(0, length)}…` : value;
}

export function isoDateDaysAgo(days: number): string {
  const date = new Date();
  date.setUTCDate(date.getUTCDate() - days);
  return date.toISOString().slice(0, 10);
}

export function isoToday(): string {
  return new Date().toISOString().slice(0, 10);
}

export function rangeParams(from: string, to: string): Record<string, string> {
  return { from, to };
}

export function rangeFromPreset(preset: string, customFrom: string, customTo: string): { from: string; to: string } {
  if (preset === "custom") return { from: customFrom, to: customTo };
  const days = preset === "today" ? 0 : preset === "7d" ? 6 : preset === "90d" ? 89 : 29;
  return { from: isoDateDaysAgo(days), to: isoToday() };
}
