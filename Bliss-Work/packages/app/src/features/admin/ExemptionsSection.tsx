import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { Ban, Check, Plus, RefreshCw, ShieldCheck, X } from "lucide-react";
import { toast } from "sonner";
import { Button, Input, Textarea } from "@taskboard/ui";
import type { AdminApi, AdminApiError } from "./api";
import type { AuditRow, Exemption, ExemptionsResponse } from "./types";
import {
  DataTable,
  EmptyBlock,
  ErrorBlock,
  LoadingBlock,
  Panel,
  SectionHeading,
  StatusBadge,
  Td,
  Th,
  formatDate,
  formatDateTime,
  shortId,
} from "./ui";
import { useAdminData } from "./ui";
import type { AdminFilters } from "./OverviewSection";
import { useDialogBehavior } from "../Modal";

const SCOPES = ["module", "feature", "user", "workspace"] as const;
type Scope = (typeof SCOPES)[number];

interface FormState {
  scope: Scope;
  userId: string;
  workspaceId: string;
  moduleKey: string;
  featureKey: string;
  startsAt: string;
  expiresAt: string;
  usageLimit: string;
  reason: string;
  confirmPermanent: boolean;
}

const EMPTY_FORM: FormState = {
  scope: "module",
  userId: "",
  workspaceId: "",
  moduleKey: "",
  featureKey: "",
  startsAt: "",
  expiresAt: "",
  usageLimit: "",
  reason: "",
  confirmPermanent: false,
};

function localToIso(value: string): string | undefined {
  if (!value) return undefined;
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return undefined;
  return date.toISOString();
}

export function ExemptionsSection({ api, filters }: { api: AdminApi; filters: AdminFilters }) {
  const [status, setStatus] = useState("");
  const [scope, setScope] = useState("");
  const [q, setQ] = useState("");
  const [page, setPage] = useState(1);
  const data = useAdminData<ExemptionsResponse>(api, "/exemptions", {
    scope,
    status,
    q,
    page,
    pageSize: 25,
  });
  const [showForm, setShowForm] = useState(false);
  const [revoking, setRevoking] = useState<Exemption | null>(null);
  const [auditFor, setAuditFor] = useState<Exemption | null>(null);

  const refresh = () => {
    setPage(1);
    data.reload();
  };

  return (
    <div className="space-y-4">
      <SectionHeading
        eyebrow="Operations"
        title="Exemptions"
        description="Waive credit charges for a user, workspace, module or feature. Enforcement is backend-side; a hidden button is never the control. Precedence is feature > module > user > workspace."
        actions={
          <>
            <Button size="sm" variant="secondary" onClick={data.reload} loading={data.refreshing}>
              <RefreshCw className="h-3.5 w-3.5" /> Refresh
            </Button>
            <Button size="sm" onClick={() => setShowForm((value) => !value)}>
              <Plus className="h-3.5 w-3.5" /> {showForm ? "Close form" : "New exemption"}
            </Button>
          </>
        }
      />

      {showForm && (
        <ExemptionForm
          api={api}
          onCreated={() => {
            setShowForm(false);
            refresh();
          }}
          onCancel={() => setShowForm(false)}
        />
      )}

      <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-5">
        <StatBox label="Active" value={data.data?.stats.active ?? 0} hint="Live grants with slots left" />
        <StatBox label="Scheduled" value={data.data?.stats.scheduled ?? 0} hint="Start in the future" />
        <StatBox label="Exhausted" value={data.data?.stats.exhausted ?? 0} hint="Usage limit reached" />
        <StatBox label="Expiring in 7 days" value={data.data?.stats.expiringSoon ?? 0} hint="Needs review" />
        <StatBox label="Covered usage events" value={data.data?.stats.usageEvents ?? 0} hint="Consumed slots" />
      </div>

      <div className="rounded-xl border border-accent/25 bg-accent-soft/40 p-3 text-xs text-fg">
        <ShieldCheck className="mr-1 inline h-4 w-4 text-accent-ink" />
        Precedence: <span className="font-semibold">{data.data?.stats.precedence ?? "feature > module > user > workspace"}</span>.
        A user/workspace grant covers all modules; module covers all features in that module; feature covers exactly one feature.
        Same-target overlapping live grants are rejected, and every create/revoke is written to the hash-chained audit log.
      </div>

      <Panel>
        <div className="flex flex-wrap items-end gap-2">
          <div className="min-w-48 flex-1">
            <label className="mb-1 block text-[11px] font-medium text-muted" htmlFor="exemption-q">Search</label>
            <Input
              id="exemption-q"
              value={q}
              placeholder="Reason, module, feature, user or workspace id"
              onChange={(event) => setQ(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter") {
                  setPage(1);
                  data.reload();
                }
              }}
            />
          </div>
          <div>
            <label className="mb-1 block text-[11px] font-medium text-muted" htmlFor="exemption-scope-filter">Scope</label>
            <select
              id="exemption-scope-filter"
              className="h-11 rounded-xl border border-border-strong bg-surface px-3 text-sm text-fg"
              value={scope}
              onChange={(event) => {
                setPage(1);
                setScope(event.target.value);
              }}
            >
              <option value="">All scopes</option>
              {SCOPES.map((item) => <option key={item} value={item}>{item}</option>)}
            </select>
          </div>
          <div>
            <label className="mb-1 block text-[11px] font-medium text-muted" htmlFor="exemption-status-filter">Status</label>
            <select
              id="exemption-status-filter"
              className="h-11 rounded-xl border border-border-strong bg-surface px-3 text-sm text-fg"
              value={status}
              onChange={(event) => {
                setPage(1);
                setStatus(event.target.value);
              }}
            >
              <option value="">All statuses</option>
              <option value="active">Active</option>
              <option value="scheduled">Scheduled</option>
              <option value="exhausted">Exhausted</option>
              <option value="expired">Expired</option>
              <option value="revoked">Revoked</option>
            </select>
          </div>
          <Button size="md" variant="secondary" onClick={() => { setPage(1); data.reload(); }}>
            Apply
          </Button>
        </div>
      </Panel>

      {data.loading ? (
        <LoadingBlock label="Loading exemptions…" />
      ) : data.error ? (
        <ErrorBlock message={data.error} onRetry={data.reload} />
      ) : !data.data || data.data.items.length === 0 ? (
        <EmptyBlock
          title={status || scope || q ? "No exemptions match" : "No exemptions yet"}
          hint={
            status || scope || q
              ? "Clear a filter and try again."
              : "Create a grant only for a documented business exception. Every grant is audited and enforced by the backend."
          }
        />
      ) : (
        <>
          <DataTable>
            <thead>
              <tr>
                <Th>Scope</Th>
                <Th>Target</Th>
                <Th>Window</Th>
                <Th>Usage</Th>
                <Th>Status</Th>
                <Th>Reason</Th>
                <Th>Actions</Th>
              </tr>
            </thead>
            <tbody>
              {data.data.items.map((exemption) => (
                <tr key={exemption.id}>
                  <Td><StatusBadge status={exemption.scope} /></Td>
                  <Td>
                    <span className="break-all font-mono text-xs">{exemption.target ?? "—"}</span>
                    {exemption.scope === "feature" && exemption.moduleKey && (
                      <p className="mt-0.5 text-[11px] text-muted">module: {exemption.moduleKey}</p>
                    )}
                  </Td>
                  <Td>
                    <p className="text-xs">{formatDate(exemption.startsAt)} → {exemption.expiresAt ? formatDate(exemption.expiresAt) : "permanent"}</p>
                    <p className="text-[11px] text-muted">{formatDateTime(exemption.startsAt)}</p>
                  </Td>
                  <Td>
                    <span className="text-xs tabular-nums">
                      {exemption.usageCount.toLocaleString()}
                      {exemption.usageLimit ? ` / ${exemption.usageLimit.toLocaleString()}` : " / unlimited"}
                    </span>
                  </Td>
                  <Td><StatusBadge status={exemption.status} /></Td>
                  <Td>
                    <p className="max-w-56 text-xs text-fg">{exemption.reason}</p>
                    <p className="mt-0.5 text-[11px] text-muted">by {exemption.createdByEmail ?? exemption.createdBy}</p>
                  </Td>
                  <Td>
                    <div className="flex flex-wrap gap-1">
                      <Button size="sm" variant="ghost" onClick={() => setAuditFor(auditFor?.id === exemption.id ? null : exemption)}>
                        Audit
                      </Button>
                      {exemption.status !== "revoked" && exemption.status !== "expired" && (
                        <Button size="sm" variant="ghost" className="text-danger" onClick={() => setRevoking(exemption)}>
                          <Ban className="h-3.5 w-3.5" /> Revoke
                        </Button>
                      )}
                    </div>
                  </Td>
                </tr>
              ))}
            </tbody>
          </DataTable>
          {data.data.total > data.data.pageSize && (
            <div className="mt-4 flex items-center justify-between text-xs text-muted">
              <span>{data.data.total.toLocaleString()} exemptions</span>
              <div className="flex gap-2">
                <Button size="sm" variant="secondary" disabled={page <= 1} onClick={() => setPage((n) => n - 1)}>Previous</Button>
                <Button size="sm" variant="secondary" disabled={page * data.data.pageSize >= data.data.total} onClick={() => setPage((n) => n + 1)}>Next</Button>
              </div>
            </div>
          )}
        </>
      )}

      {auditFor && <ExemptionAudit api={api} exemption={auditFor} onClose={() => setAuditFor(null)} />}
      {revoking && (
        <RevokeDialog
          api={api}
          exemption={revoking}
          onClose={() => setRevoking(null)}
          onRevoked={() => {
            setRevoking(null);
            refresh();
          }}
        />
      )}
    </div>
  );
}

function StatBox({ label, value, hint }: { label: string; value: number; hint: string }) {
  return (
    <div className="rounded-2xl border border-border/70 bg-surface p-4">
      <p className="text-xs text-muted">{label}</p>
      <p className="mt-1 text-2xl font-semibold tabular-nums text-fg">{value.toLocaleString()}</p>
      <p className="text-[11px] text-muted">{hint}</p>
    </div>
  );
}

function ExemptionForm({ api, onCreated, onCancel }: { api: AdminApi; onCreated: () => void; onCancel: () => void }) {
  const [form, setForm] = useState<FormState>(EMPTY_FORM);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const update = <K extends keyof FormState>(key: K, value: FormState[K]) => {
    setForm((prev) => ({ ...prev, [key]: value }));
  };

  const submit = async (event: React.FormEvent) => {
    event.preventDefault();
    setError(null);
    if (!form.reason.trim() || form.reason.trim().length < 3) {
      setError("A reason of at least 3 characters is required.");
      return;
    }
    if (form.scope === "user" && !form.userId.trim()) {
      setError("A user exemption requires a user id.");
      return;
    }
    if (form.scope === "workspace" && !form.workspaceId.trim()) {
      setError("A workspace exemption requires a workspace id.");
      return;
    }
    if ((form.scope === "module" || form.scope === "feature") && !form.moduleKey.trim()) {
      setError("A module key is required.");
      return;
    }
    if (form.scope === "feature" && !form.featureKey.trim()) {
      setError("A feature key is required.");
      return;
    }
    if (!form.expiresAt && !form.confirmPermanent) {
      setError("A permanent exemption must be explicitly confirmed.");
      return;
    }
    setBusy(true);
    try {
      await api.post<Exemption>("/exemptions", {
        scope: form.scope,
        userId: form.scope === "user" ? form.userId.trim() : null,
        workspaceId: form.scope === "workspace" ? form.workspaceId.trim() : null,
        moduleKey: form.scope === "module" || form.scope === "feature" ? form.moduleKey.trim() : null,
        featureKey: form.scope === "feature" ? form.featureKey.trim() : null,
        startsAt: localToIso(form.startsAt) ?? null,
        expiresAt: localToIso(form.expiresAt) ?? null,
        usageLimit: form.usageLimit ? Number(form.usageLimit) : null,
        reason: form.reason.trim(),
        confirmPermanent: form.confirmPermanent,
      });
      toast.success("Exemption created");
      setForm(EMPTY_FORM);
      onCreated();
    } catch (err) {
      const message = err instanceof Error ? err.message : "Could not create the exemption.";
      setError(message);
    } finally {
      setBusy(false);
    }
  };

  return (
    <Panel title="New exemption" description="Grants are audited and enforced by the backend. Permanent grants require a separate confirmation.">
      <form className="space-y-4" onSubmit={(event) => void submit(event)}>
        <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-4">
          <label className="text-xs font-medium text-muted">
            Scope
            <select
              className="mt-1 h-11 w-full rounded-xl border border-border-strong bg-surface px-3 text-sm text-fg"
              value={form.scope}
              onChange={(event) => update("scope", event.target.value as Scope)}
            >
              {SCOPES.map((scope) => <option key={scope} value={scope}>{scope}</option>)}
            </select>
          </label>
          {form.scope === "user" && (
            <label className="text-xs font-medium text-muted">
              User ID
              <Input className="mt-1" value={form.userId} onChange={(event) => update("userId", event.target.value)} placeholder="UUID" />
            </label>
          )}
          {form.scope === "workspace" && (
            <label className="text-xs font-medium text-muted">
              Workspace ID
              <Input className="mt-1" value={form.workspaceId} onChange={(event) => update("workspaceId", event.target.value)} placeholder="UUID" />
            </label>
          )}
          {(form.scope === "module" || form.scope === "feature") && (
            <label className="text-xs font-medium text-muted">
              Module key
              <Input className="mt-1" value={form.moduleKey} onChange={(event) => update("moduleKey", event.target.value)} placeholder="tasks" />
            </label>
          )}
          {form.scope === "feature" && (
            <label className="text-xs font-medium text-muted">
              Feature key
              <Input className="mt-1" value={form.featureKey} onChange={(event) => update("featureKey", event.target.value)} placeholder="task.create" />
            </label>
          )}
          <label className="text-xs font-medium text-muted">
            Usage limit
            <Input className="mt-1" type="number" min={1} value={form.usageLimit} onChange={(event) => update("usageLimit", event.target.value)} placeholder="Unlimited" />
          </label>
        </div>

        <div className="grid gap-3 sm:grid-cols-2">
          <label className="text-xs font-medium text-muted">
            Starts at (optional, defaults to now)
            <Input className="mt-1" type="datetime-local" value={form.startsAt} onChange={(event) => update("startsAt", event.target.value)} />
          </label>
          <label className="text-xs font-medium text-muted">
            Expires at (blank = permanent)
            <Input className="mt-1" type="datetime-local" value={form.expiresAt} onChange={(event) => update("expiresAt", event.target.value)} />
          </label>
        </div>

        <label className="block text-xs font-medium text-muted">
          Reason
          <Textarea className="mt-1" value={form.reason} onChange={(event) => update("reason", event.target.value)} placeholder="Business justification, approver reference, ticket link…" />
        </label>

        {!form.expiresAt && (
          <label className="flex items-start gap-2 rounded-xl border border-warning/40 bg-warning/10 p-3 text-xs text-fg">
            <input
              type="checkbox"
              className="mt-0.5"
              checked={form.confirmPermanent}
              onChange={(event) => update("confirmPermanent", event.target.checked)}
            />
            <span>
              I confirm this exemption is intentionally permanent (no expiry). It will remain active until manually revoked.
            </span>
          </label>
        )}

        {error && <p className="rounded-lg bg-danger/10 px-3 py-2 text-sm text-danger" role="alert">{error}</p>}

        <div className="flex flex-wrap gap-2">
          <Button type="submit" loading={busy}>
            {!busy && <Check className="h-4 w-4" />} Create exemption
          </Button>
          <Button type="button" variant="ghost" onClick={onCancel}>
            <X className="h-4 w-4" /> Cancel
          </Button>
        </div>
      </form>
    </Panel>
  );
}

function RevokeDialog({
  api,
  exemption,
  onClose,
  onRevoked,
}: {
  api: AdminApi;
  exemption: Exemption;
  onClose: () => void;
  onRevoked: () => void;
}) {
  const { t } = useTranslation("a11y");
  const [reason, setReason] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const titleId = useId();
  // Escape, Tab trap, focus in on open and restored on close — shared with Modal (A-09).
  // Escape does nothing while the request is in flight.
  const panelRef = useDialogBehavior(true, busy ? () => {} : onClose);

  const submit = async () => {
    if (reason.trim().length < 3) {
      setError(t("exemptions.revoke.reasonRequired"));
      return;
    }
    setBusy(true);
    try {
      await api.post(`/exemptions/${exemption.id}/revoke`, { reason: reason.trim() });
      toast.success(t("exemptions.revoke.done"));
      onRevoked();
    } catch (err) {
      setError(err instanceof Error ? err.message : t("exemptions.revoke.failed"));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="fixed inset-0 z-[500] flex items-center justify-center bg-black/50 p-4" role="dialog" aria-modal="true" aria-labelledby={titleId}>
      <div ref={panelRef} tabIndex={-1} className="w-full max-w-md rounded-2xl border border-border bg-surface p-5 shadow-card">
        <h3 id={titleId} className="text-base font-semibold text-fg">{t("exemptions.revoke.title", { scope: exemption.scope })}</h3>
        <p className="mt-1 break-all text-xs text-muted">{exemption.target}</p>
        <p className="mt-2 text-sm text-muted">{t("exemptions.revoke.body")}</p>
        <Textarea
          className="mt-3"
          value={reason}
          onChange={(event) => setReason(event.target.value)}
          aria-label={t("exemptions.revoke.reasonLabel")}
          aria-invalid={error ? true : undefined}
          placeholder={t("exemptions.revoke.reasonLabel")}
        />
        {error && <p role="alert" className="mt-2 text-sm text-danger">{error}</p>}
        <div className="mt-4 flex justify-end gap-2">
          <Button variant="ghost" onClick={onClose} disabled={busy}>{t("exemptions.revoke.cancel")}</Button>
          <Button variant="danger" loading={busy} onClick={() => void submit()}>{t("exemptions.revoke.confirm")}</Button>
        </div>
      </div>
    </div>
  );
}

function ExemptionAudit({ api, exemption, onClose }: { api: AdminApi; exemption: Exemption; onClose: () => void }) {
  const data = useAdminData<{ items: AuditRow[] }>(api, `/exemptions/${exemption.id}/audit`);
  return (
    <Panel
      title="Exemption audit trail"
      description={`${shortId(exemption.id)} · hash-chained operator history`}
      actions={<Button size="sm" variant="ghost" onClick={onClose}>Close</Button>}
    >
      {data.loading ? (
        <LoadingBlock label="Loading audit history…" />
      ) : data.error ? (
        <ErrorBlock message={data.error} onRetry={data.reload} />
      ) : !data.data || data.data.items.length === 0 ? (
        <p className="text-sm text-muted">No audit entries for this exemption.</p>
      ) : (
        <ol className="space-y-2">
          {data.data.items.map((entry) => (
            <li key={entry.id} className="rounded-lg border border-border/60 p-3 text-xs">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="font-medium text-fg">{entry.action}</span>
                <StatusBadge status={entry.outcome} />
              </div>
              <p className="mt-1 text-muted">{formatDateTime(entry.at)} · {entry.actorEmail ?? entry.actorId}</p>
              {"reason" in entry.meta && typeof entry.meta.reason === "string" && (
                <p className="mt-1 text-muted">Reason: {entry.meta.reason}</p>
              )}
            </li>
          ))}
        </ol>
      )}
    </Panel>
  );
}
