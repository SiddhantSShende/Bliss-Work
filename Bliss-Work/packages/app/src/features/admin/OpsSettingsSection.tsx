import { useState } from "react";
import { Moon, Sun } from "lucide-react";
import { toast } from "sonner";
import { Button, Input, Textarea } from "@taskboard/ui";
import { useAdminTheme, type AdminThemeId } from "./adminTheme";
import type { AdminApi } from "./api";
import type { AdminSettingsResponse } from "./types";
import { ErrorBlock, LoadingBlock, Panel, SectionHeading } from "./ui";
import { useAdminData } from "./ui";
import { AlertSettingsForm } from "./OpsAlertsSection";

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
          ? "border-accent bg-accent-soft text-accent-ink"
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
                <span key={permission} className="rounded-pill border border-border bg-surface-2 px-2 py-1 font-mono text-[11px] text-fg">{permission}</span>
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
