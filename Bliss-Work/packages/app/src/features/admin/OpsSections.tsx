import { useEffect, useState } from "react";
import { Bell, Check, ExternalLink, Moon, RefreshCw, ShieldAlert, ShieldCheck, SlidersHorizontal, Sun } from "lucide-react";
import { toast } from "sonner";
import { Button, Input, Textarea } from "@taskboard/ui";
import { useAdminTheme, type AdminThemeId } from "./adminTheme";
import type { AdminApi } from "./api";
import type {
  AdminSettingsResponse,
  AlertsResponse,
  AuditResponse,
  AuditVerifyResponse,
  IntegrationsResponse,
  IntegrationRow,
  Metric,
} from "./types";
import {
  DataTable,
  EmptyBlock,
  ErrorBlock,
  ExportButton,
  LoadingBlock,
  MetricCard,
  Pagination,
  Panel,
  SectionHeading,
  StatusBadge,
  Td,
  Th,
  UnavailableBanner,
  formatDateTime,
  shortId,
} from "./ui";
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
              className="h-9 rounded-xl border border-border bg-surface px-3 text-xs text-fg"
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

function AlertSettingsForm({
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

export function AuditSection({ api, filters }: { api: AdminApi; filters: AdminFilters }) {
  const [action, setAction] = useState("");
  const [outcome, setOutcome] = useState("");
  const [q, setQ] = useState("");
  const [page, setPage] = useState(1);
  const [verify, setVerify] = useState<AuditVerifyResponse | null>(null);
  const [verifying, setVerifying] = useState(false);
  const data = useAdminData<AuditResponse>(api, "/audit", {
    from: filters.from,
    to: filters.to,
    action,
    outcome,
    q,
    page,
    pageSize: 50,
  });

  const runVerify = async () => {
    setVerifying(true);
    try {
      setVerify(await api.get<AuditVerifyResponse>("/audit/verify"));
    } catch (err) {
      toast.error(err instanceof Error ? err.message : "Chain verification failed.");
    } finally {
      setVerifying(false);
    }
  };

  return (
    <div className="space-y-4">
      <SectionHeading
        eyebrow="Operations"
        title="Audit logs"
        description="Who changed what, from where, and with what outcome. Entries are append-only and hash-chained; verification recomputes the chain instead of trusting a flag."
        actions={
          <>
            <ExportButton
              api={api}
              path="/export/audit.csv"
              label="Export audit"
              params={{ from: filters.from, to: filters.to }}
            />
            <Button size="sm" onClick={() => void runVerify()} loading={verifying}>
              <ShieldCheck className="h-3.5 w-3.5" /> Verify chain
            </Button>
          </>
        }
      />

      {verify && (
        <div className={`rounded-xl border p-3 text-sm ${verify.valid ? "border-success/40 bg-success/10 text-fg" : "border-danger/40 bg-danger/10 text-fg"}`}>
          <p className="font-semibold">{verify.valid ? "Chain valid" : "Chain broken"}</p>
          <p className="mt-1 text-xs text-muted">
            {verify.checked.toLocaleString()} entries checked
            {verify.truncated ? " (verification truncated at the safety limit)" : ""}
            {verify.brokenAt ? ` · first break at ${verify.brokenAt}` : ""}
            {verify.reason ? ` · ${verify.reason}` : ""}
          </p>
        </div>
      )}

      <Panel>
        <div className="grid gap-2 sm:grid-cols-3">
          <label className="text-xs font-medium text-muted">
            Action
            <Input className="mt-1" value={action} placeholder="exemption.created" onChange={(event) => { setPage(1); setAction(event.target.value); }} />
          </label>
          <label className="text-xs font-medium text-muted">
            Outcome
            <select
              className="mt-1 h-11 w-full rounded-xl border border-border bg-surface px-3 text-sm text-fg"
              value={outcome}
              onChange={(event) => { setPage(1); setOutcome(event.target.value); }}
            >
              <option value="">All outcomes</option>
              <option value="success">Success</option>
              <option value="failure">Failure</option>
            </select>
          </label>
          <label className="text-xs font-medium text-muted">
            Search
            <Input className="mt-1" value={q} placeholder="Actor, action or target id" onChange={(event) => { setPage(1); setQ(event.target.value); }} />
          </label>
        </div>
      </Panel>

      {data.loading ? (
        <LoadingBlock label="Loading audit log…" />
      ) : data.error ? (
        <ErrorBlock message={data.error} onRetry={data.reload} />
      ) : !data.data || data.data.items.length === 0 ? (
        <EmptyBlock title="No audit entries" hint="Sensitive admin actions such as grants, revocations and exports appear here." />
      ) : (
        <>
          <DataTable>
            <thead>
              <tr>
                <Th>When</Th>
                <Th>Actor</Th>
                <Th>Action</Th>
                <Th>Target</Th>
                <Th>Outcome</Th>
                <Th>Hash</Th>
              </tr>
            </thead>
            <tbody>
              {data.data.items.map((entry) => (
                <tr key={entry.id}>
                  <Td><span className="text-xs text-muted">{formatDateTime(entry.at)}</span></Td>
                  <Td><span className="text-xs">{entry.actorEmail ?? entry.actorId}</span></Td>
                  <Td><span className="font-mono text-xs">{entry.action}</span></Td>
                  <Td>
                    <span className="text-xs">{entry.targetType ?? "—"}</span>
                    <p className="font-mono text-[11px] text-muted">{shortId(entry.targetId, 16)}</p>
                  </Td>
                  <Td><StatusBadge status={entry.outcome} /></Td>
                  <Td><span className="font-mono text-[11px] text-muted" title={entry.entryHash ?? undefined}>{shortId(entry.entryHash, 10)}</span></Td>
                </tr>
              ))}
            </tbody>
          </DataTable>
          <Pagination page={data.data.page} pageSize={data.data.pageSize} total={data.data.total} onChange={setPage} />
        </>
      )}
    </div>
  );
}

export function IntegrationsSection({ api }: { api: AdminApi }) {
  const data = useAdminData<IntegrationsResponse>(api, "/integrations");

  const update = async (provider: string, body: Record<string, string>) => {
    try {
      await api.patch(`/integrations/${provider}`, body);
      toast.success(`${provider} updated`);
      data.reload();
    } catch (err) {
      toast.error(err instanceof Error ? err.message : "Could not update the integration.");
    }
  };

  if (data.loading) return <LoadingBlock label="Loading integrations…" />;
  if (data.error) return <ErrorBlock message={data.error} onRetry={data.reload} />;
  if (!data.data) return null;

  const grouped = new Map<string, IntegrationRow[]>();
  for (const item of data.data.items) {
    const rows = grouped.get(item.category) ?? [];
    rows.push(item);
    grouped.set(item.category, rows);
  }

  return (
    <div className="space-y-4">
      <SectionHeading
        eyebrow="Operations"
        title="Integrations"
        description="External providers and their connection state. Credentials are configured through the deployment's secret store, never entered into this page. A connected status means an operator recorded it; provider metrics are only shown after a successful sync."
      />
      <div className="rounded-xl border border-border/60 bg-surface-2/40 p-3 text-xs text-muted">{data.data.note}</div>

      {[...grouped.entries()].map(([category, rows]) => (
        <div key={category}>
          <h3 className="mb-2 text-xs font-semibold uppercase tracking-[0.16em] text-muted">{category}</h3>
          <div className="grid gap-3 md:grid-cols-2 xl:grid-cols-3">
            {rows.map((item) => (
              <div key={item.provider} className="rounded-2xl border border-border/70 bg-surface p-4">
                <div className="flex items-start justify-between gap-2">
                  <div>
                    <p className="text-sm font-semibold capitalize text-fg">{item.provider}</p>
                    <p className="text-[11px] text-muted">{item.accountLabel ?? "No account label"}</p>
                  </div>
                  <StatusBadge status={item.status} />
                </div>
                <p className="mt-2 text-[11px] text-muted">Last sync: {formatDateTime(item.lastSyncAt)}</p>
                {item.setupHint && <p className="mt-2 rounded-lg bg-surface-2/60 p-2 text-[11px] text-muted">{item.setupHint}</p>}
                {item.lastSyncError && <p className="mt-2 text-[11px] text-danger">{item.lastSyncError}</p>}
                <div className="mt-3 flex flex-wrap gap-1">
                  <Button size="sm" variant="secondary" onClick={() => void update(item.provider, { status: "connected" })}>
                    <Check className="h-3.5 w-3.5" /> Mark connected
                  </Button>
                  {item.status === "connected" && (
                    <Button size="sm" variant="ghost" onClick={() => void update(item.provider, { status: "not_connected" })}>Disconnect</Button>
                  )}
                  <Button size="sm" variant="ghost" onClick={() => void update(item.provider, { status: "error", lastSyncError: "Operator marked this integration as failing." })}>
                    Report error
                  </Button>
                </div>
              </div>
            ))}
          </div>
        </div>
      ))}
      {data.data.items.length === 0 && (
        <EmptyBlock title="No integrations configured" hint="Provider rows are seeded by the admin migration and can be updated here." />
      )}

      <Panel title="Credentials & permissions" description="This page never accepts secrets.">
        <ul className="space-y-2 text-xs text-muted">
          <li>• Configure provider credentials via the deployment secret store, not a browser form.</li>
          <li>• Grant the narrowest scopes needed for read-only metrics.</li>
          <li>• A provider error is surfaced verbatim; it is not retried into a false success.</li>
          <li>• Payment provider credentials are managed by billing-svc, not by the admin UI.</li>
        </ul>
      </Panel>
    </div>
  );
}

/**
 * Pure client-side preference — not one of AdminSettingsResponse's
 * server-backed fields above, and deliberately not wired into
 * AdminSettingsForm's save-to-backend flow. See adminTheme.tsx: this is a
 * per-browser localStorage choice scoped to the Admin Panel only.
 */
function AppearancePanel() {
  const { theme, setTheme } = useAdminTheme();

  const option = (id: AdminThemeId, label: string, Icon: typeof Sun) => (
    <button
      type="button"
      onClick={() => setTheme(id)}
      aria-pressed={theme === id}
      className={`flex flex-1 items-center justify-center gap-2 rounded-xl border px-3 py-2.5 text-sm font-medium transition-colors ${
        theme === id
          ? "border-accent bg-accent-soft text-accent"
          : "border-border bg-surface-2 text-muted hover:text-fg"
      }`}
    >
      <Icon className="h-4 w-4" aria-hidden />
      {label}
    </button>
  );

  return (
    <Panel title="Appearance" description="Admin Panel only — the website and desktop app theme are unaffected.">
      <div className="flex gap-2">
        {option("light", "Light", Sun)}
        {option("dark", "Dark", Moon)}
      </div>
      <p className="mt-3 text-[11px] text-muted">
        Currently using <span className="font-medium text-fg">{theme === "dark" ? "Dark" : "Light"}</span> mode.
        Saved on this browser.
      </p>
    </Panel>
  );
}

export function SettingsSection({ api, email }: { api: AdminApi; email: string }) {
  const data = useAdminData<AdminSettingsResponse>(api, "/settings");
  const me = useAdminData<{ email: string; role: string; permissions: string[] }>(api, "/me");

  if (data.loading) return <LoadingBlock label="Loading settings…" />;
  if (data.error) return <ErrorBlock message={data.error} onRetry={data.reload} />;
  if (!data.data) return null;

  return (
    <div className="space-y-4">
      <SectionHeading
        eyebrow="Operations"
        title="Settings"
        description="Platform-admin preferences and the effective permission set for this credential. Security-sensitive changes are audited."
      />

      <div className="grid gap-4 lg:grid-cols-2">
        <Panel title="Account" description="The platform operator credential.">
          <dl className="space-y-2 text-sm">
            <div className="flex justify-between gap-3"><dt className="text-muted">Email</dt><dd className="text-fg">{email}</dd></div>
            <div className="flex justify-between gap-3"><dt className="text-muted">Role</dt><dd className="text-fg">super_admin</dd></div>
            <div className="flex justify-between gap-3"><dt className="text-muted">Session</dt><dd className="text-fg">JWT · short-lived</dd></div>
          </dl>
          <p className="mt-3 text-[11px] text-muted">
            There is no normal user session behind this credential. The token lives in sessionStorage and is discarded
            when this tab closes; logout clears it immediately.
          </p>
        </Panel>

        <Panel title="Permissions" description="Server-enforced; hiding a link is not an authorization control.">
          {me.loading ? (
            <LoadingBlock label="Loading permissions…" />
          ) : me.error ? (
            <p className="text-sm text-danger">{me.error}</p>
          ) : (
            <div className="flex flex-wrap gap-1.5">
              {(me.data?.permissions ?? []).map((permission) => (
                <span key={permission} className="rounded-full border border-border bg-surface-2 px-2 py-1 font-mono text-[11px] text-fg">{permission}</span>
              ))}
            </div>
          )}
        </Panel>

        <AppearancePanel />
      </div>

      <AdminSettingsForm key={JSON.stringify(data.data.settings)} api={api} initial={data.data.settings} onSaved={data.reload} />

      <AlertSettingsForm key={`alerts-${JSON.stringify(data.data.alertSettings)}`} api={api} initial={data.data.alertSettings} onSaved={data.reload} />

      <Panel title="Security notes" description="Operational guardrails built into this panel.">
        <div className="grid gap-2 md:grid-cols-2">
          {[
            ["Backend authorization", "Every /admin/v1 route requires a verified super_admin JWT. The frontend gate is not the control."],
            ["PII minimization", "IP analytics use coarse prefixes. Full IPs are encrypted and not exposed by the admin API."],
            ["Export auditing", "CSV exports are audited with row counts and the acting admin."],
            ["Exemption enforcement", "Credits are waived at the ledger choke point via an internal service check, never by UI state."],
          ].map(([title, detail]) => (
            <div key={title} className="rounded-xl border border-border/60 p-3">
              <p className="text-xs font-semibold text-fg">{title}</p>
              <p className="mt-1 text-[11px] text-muted">{detail}</p>
            </div>
          ))}
        </div>
      </Panel>
    </div>
  );
}

function AdminSettingsForm({
  api,
  initial,
  onSaved,
}: {
  api: AdminApi;
  initial: Record<string, unknown>;
  onSaved: () => void;
}) {
  const [retention, setRetention] = useState(String(initial.retention_days ?? 365));
  const [note, setNote] = useState(String(initial.attribution_note ?? ""));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      await api.patch("/settings", { values: { retention_days: Number(retention), attribution_note: note } });
      toast.success("Settings saved");
      onSaved();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Could not save settings.");
    } finally {
      setBusy(false);
    }
  };

  return (
    <Panel title="Admin preferences" description="Retention is a target for operators; it does not silently delete rows.">
      <div className="grid gap-3 sm:grid-cols-2">
        <label className="text-xs font-medium text-muted">
          Analytics retention (days)
          <Input className="mt-1" type="number" min={30} max={3650} value={retention} onChange={(event) => setRetention(event.target.value)} />
        </label>
        <label className="text-xs font-medium text-muted">
          Attribution note
          <Textarea className="mt-1 min-h-11" value={note} onChange={(event) => setNote(event.target.value)} placeholder="How platform attribution is explained to operators" />
        </label>
      </div>
      {error && <p className="mt-2 text-sm text-danger">{error}</p>}
      <Button className="mt-3" size="sm" loading={busy} onClick={() => void save()}>Save preferences</Button>
    </Panel>
  );
}

function labelize(value: string): string {
  return value.replaceAll(/_/g, " ").replaceAll(/([A-Z])/g, " $1").replace(/^./, (char) => char.toUpperCase());
}

// Re-exported for consumers that want a typed empty metric without constructing
// the object inline. Kept here rather than in ui.tsx because only settings-like
// screens need it today.
export function unavailableMetric(reason: string): Metric {
  return { value: null, previous: null, changePct: null, available: false, reason, lifetime: false, unit: null };
}
