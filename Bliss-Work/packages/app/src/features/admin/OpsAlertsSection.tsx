import { useState } from "react";
import { Check, RefreshCw, ShieldAlert, SlidersHorizontal } from "lucide-react";
import { toast } from "sonner";
import { Button, Input } from "@taskboard/ui";
import type { AdminApi } from "./api";
import type { AlertsResponse } from "./types";
import { EmptyBlock, ErrorBlock, LoadingBlock, Panel, SectionHeading, StatusBadge, formatDateTime } from "./ui";
import { useAdminData } from "./ui";
import type { AdminFilters } from "./OverviewSection";

export function AlertsSection({ api, filters }: { api: AdminApi; filters: AdminFilters }) {
  const [status, setStatus] = useState("");
  const [scanning, setScanning] = useState(false);
  const [scanNote, setScanNote] = useState<string | null>(null);
  const data = useAdminData<AlertsResponse>(api, "/alerts", { status, limit: 200 });

  const scan = async () => {
    setScanning(true);
    setScanNote(null);
    try {
      const result = await api.post<{ scan: { generated: number; skipped: Array<{ check: string; reason: string }> } }>(
        "/alerts/scan",
        undefined,
        { from: filters.from, to: filters.to, workspace: filters.workspace },
      );
      const skipped = result.scan.skipped.length;
      setScanNote(
        `Scan complete. ${result.scan.generated} condition${result.scan.generated === 1 ? "" : "s"} updated.` +
          (skipped > 0 ? ` ${skipped} check(s) skipped because a data source is unavailable.` : ""),
      );
      data.reload();
    } catch (err) {
      setScanNote(err instanceof Error ? err.message : "Alert scan failed.");
    } finally {
      setScanning(false);
    }
  };

  const act = async (alertId: string, action: "ack" | "resolve") => {
    try {
      await api.post(`/alerts/${alertId}/${action}`, { note: null });
      toast.success(action === "ack" ? "Alert acknowledged" : "Alert resolved");
      data.reload();
    } catch (err) {
      toast.error(err instanceof Error ? err.message : "Could not update the alert.");
    }
  };

  if (data.loading) return <LoadingBlock label="Loading alerts…" />;
  if (data.error) return <ErrorBlock message={data.error} onRetry={data.reload} />;
  if (!data.data) return null;

  return (
    <div className="space-y-4">
      <SectionHeading
        eyebrow="Operations"
        title="Alerts"
        description="Conditions derived from measured data: expiring exemptions, failed-login volume, failed payments, unusual credit consumption, activity drops and integration errors. A volume signal is never labelled fraud."
        actions={
          <>
            <select
              aria-label="Filter alerts by status"
              className="h-9 rounded-xl border border-border-strong bg-surface px-3 text-xs text-fg"
              value={status}
              onChange={(event) => setStatus(event.target.value)}
            >
              <option value="">All statuses</option>
              <option value="open">Open</option>
              <option value="acknowledged">Acknowledged</option>
              <option value="resolved">Resolved</option>
            </select>
            <Button size="sm" variant="secondary" onClick={data.reload} loading={data.refreshing}>
              <RefreshCw className="h-3.5 w-3.5" /> Refresh
            </Button>
            <Button size="sm" onClick={() => void scan()} loading={scanning}>
              <ShieldAlert className="h-3.5 w-3.5" /> Run scan
            </Button>
          </>
        }
      />
      {scanNote && <div className="rounded-xl border border-accent/30 bg-accent-soft/50 px-3 py-2 text-xs text-fg">{scanNote}</div>}

      <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-4">
        <AlertCount label="Open" items={data.data.items.filter((item) => item.status === "open")} />
        <AlertCount label="Acknowledged" items={data.data.items.filter((item) => item.status === "acknowledged")} />
        <AlertCount label="Critical" items={data.data.items.filter((item) => item.severity === "critical" && item.status !== "resolved")} />
        <AlertCount label="Resolved" items={data.data.items.filter((item) => item.status === "resolved")} />
      </div>

      <Panel title="Alert queue" description="Same condition updates occurrences instead of creating duplicate rows. Resolved conditions reopen the same row if they recur.">
        {data.data.items.length === 0 ? (
          <EmptyBlock
            title="No alerts"
            hint="Run a scan to evaluate the current thresholds. Billing checks are skipped when billingdb is not available."
          />
        ) : (
          <div className="space-y-2">
            {data.data.items.map((alert) => (
              <div key={alert.id} className="rounded-xl border border-border/70 p-3">
                <div className="flex flex-wrap items-start justify-between gap-2">
                  <div className="min-w-0">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-sm font-semibold text-fg">{alert.title}</span>
                      <StatusBadge status={alert.severity} />
                      <StatusBadge status={alert.status} />
                    </div>
                    <p className="mt-1 text-sm text-muted">{alert.detail}</p>
                    <p className="mt-1 text-[11px] text-muted">
                      {alert.occurrences} occurrence{alert.occurrences === 1 ? "" : "s"} · first {formatDateTime(alert.firstSeenAt)} · last {formatDateTime(alert.lastSeenAt)}
                    </p>
                  </div>
                  <div className="flex gap-1">
                    {alert.status === "open" && (
                      <Button size="sm" variant="secondary" onClick={() => void act(alert.id, "ack")}>Acknowledge</Button>
                    )}
                    {alert.status !== "resolved" && (
                      <Button size="sm" variant="ghost" onClick={() => void act(alert.id, "resolve")}>
                        <Check className="h-3.5 w-3.5" /> Resolve
                      </Button>
                    )}
                  </div>
                </div>
              </div>
            ))}
          </div>
        )}
      </Panel>

      <AlertSettingsForm key={JSON.stringify(data.data.settings)} api={api} initial={data.data.settings} onSaved={data.reload} />
    </div>
  );
}

function AlertCount({ label, items }: { label: string; items: Array<{ severity: string }> }) {
  const critical = items.filter((item) => item.severity === "critical").length;
  return (
    <div className="rounded-2xl border border-border/70 bg-surface p-4">
      <p className="text-xs text-muted">{label}</p>
      <p className="mt-1 text-2xl font-semibold tabular-nums text-fg">{items.length}</p>
      <p className="text-[11px] text-muted">{critical} critical</p>
    </div>
  );
}

/** Shared with OpsSettingsSection.tsx's SettingsSection, which renders the
 *  same alert thresholds form a second time under Operations > Settings. */
export function AlertSettingsForm({
  api,
  initial,
  onSaved,
}: {
  api: AdminApi;
  initial: Record<string, number>;
  onSaved: () => void;
}) {
  const [values, setValues] = useState<Record<string, string>>(
    Object.fromEntries(Object.entries(initial).map(([key, value]) => [key, String(value)])),
  );
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      const parsed: Record<string, number> = {};
      for (const [key, raw] of Object.entries(values)) {
        const value = Number(raw);
        if (Number.isNaN(value) || value < 0) throw new Error(`${key} must be a non-negative number`);
        parsed[key] = value;
      }
      await api.patch("/alerts/settings", { values: parsed });
      toast.success("Alert thresholds saved");
      onSaved();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not save alert settings.");
    } finally {
      setBusy(false);
    }
  };

  return (
    <Panel
      title="Alert thresholds"
      description="Defaults are conservative; tune them to the platform's normal volume. Changes are audited."
      actions={<SlidersHorizontal className="h-4 w-4 text-muted" />}
    >
      <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-3">
        {Object.entries(values).map(([key, value]) => (
          <label key={key} className="text-xs font-medium text-muted">
            {labelize(key)}
            <Input className="mt-1" type="number" min={0} value={value} onChange={(event) => setValues((prev) => ({ ...prev, [key]: event.target.value }))} />
          </label>
        ))}
      </div>
      {error && <p className="mt-2 text-sm text-danger">{error}</p>}
      <Button className="mt-3" size="sm" loading={busy} onClick={() => void save()}>Save thresholds</Button>
    </Panel>
  );
}

function labelize(value: string): string {
  return value.replaceAll(/_/g, " ").replaceAll(/([A-Z])/g, " $1").replace(/^./, (char) => char.toUpperCase());
}
