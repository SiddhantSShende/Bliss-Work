import { useMemo, useState } from "react";
import { toast } from "sonner";
import { Badge, Button, Input, Textarea } from "@taskboard/ui";
import type { AdminApi } from "./api";
import type { WorkspacesResponse } from "./types";
import { EmptyBlock, ErrorBlock, LoadingBlock, Panel, SectionHeading, formatDateTime, useAdminData } from "./ui";
import {
  MOBILE_PLATFORMS,
  PLATFORM_LABEL,
  documentFromDraft,
  draftFromDocument,
  invalidRuntimes,
  moveWidget,
  parseRuntimeList,
  readProblem,
  withKill,
  withPlatformKill,
  type Catalogue,
  type MobilePlatform,
  type PolicyDraft,
  type ConfigDocument,
  type Draft,
  type Scope,
  type ServerProblem,
  type Tri,
} from "./featureControlModel";

const BASE = "/feature-control";

interface ConfigResponse {
  scope: Scope;
  orgId: string | null;
  version: number;
  document: ConfigDocument;
  updatedAt: string | null;
}
interface Revision {
  id: string;
  version: number;
  changeType: "publish" | "kill_switch" | "rollback";
  changes: { path: string; old: unknown; new: unknown }[];
  reason: string;
  rolledBackTo: number | null;
  actor: { id: string; email: string | null };
  auditId: string | null;
  createdAt: string;
  rollbackEligible?: boolean;
}
interface Preview {
  changes: { path: string; old: unknown; new: unknown }[];
  highImpact: string[];
  requiresConfirmation: boolean;
  effectiveChanged: string[] | null;
  /** Per target (desktop/android/ios): the effective feature ids this change flips. */
  effectiveChangedByPlatform?: Record<string, string[]> | null;
}
interface Effective {
  served: { configVersion: number; features: Record<string, boolean>; killSwitches: string[]; platform?: string; version: { state: string; runtimeSupported?: boolean | null } | null };
  explain: Record<string, { enabled: boolean; reason: string }>;
}

const REASON_LABEL: Record<string, string> = {
  default: "default",
  global: "global setting",
  organization: "organisation override",
  global_platform: "global platform setting",
  organization_platform: "organisation platform override",
  kill_switch_global: "GLOBAL KILL SWITCH",
  kill_switch_global_platform: "GLOBAL PLATFORM KILL SWITCH",
  kill_switch_organization: "ORGANISATION KILL SWITCH",
  kill_switch_organization_platform: "ORGANISATION PLATFORM KILL SWITCH",
  parent_disabled: "parent module is off",
};

const fmt = (v: unknown) => (v === undefined ? "—" : typeof v === "string" ? v : JSON.stringify(v));

function ProblemBox({ problem }: { problem: ServerProblem | null }) {
  if (!problem) return null;
  return (
    <div role="alert" className="rounded-lg border border-danger/40 bg-danger/10 p-3 text-sm text-fg">
      <p className="font-medium">{problem.message}</p>
      {problem.code === "stale_base_version" && (
        <p className="mt-1 text-xs text-muted">Someone else published (now at version {problem.currentVersion}). Reload, review, and re-apply your change.</p>
      )}
      {problem.errors.length > 0 && (
        <ul className="mt-2 list-disc space-y-0.5 pl-5 text-xs">
          {problem.errors.map((e, i) => (
            <li key={i}><code>{e.path}</code> — {e.message}</li>
          ))}
        </ul>
      )}
    </div>
  );
}

function ChangeList({ changes }: { changes: { path: string; old: unknown; new: unknown }[] }) {
  if (changes.length === 0) return <p className="text-xs text-muted">No differences.</p>;
  return (
    <ul className="space-y-0.5 text-xs">
      {changes.map((c) => (
        <li key={c.path}>
          <code>{c.path}</code>: <span className="text-muted">{fmt(c.old)}</span> → <span className="font-medium text-fg">{fmt(c.new)}</span>
        </li>
      ))}
    </ul>
  );
}

const cat0Has = (c: Catalogue | undefined, platform: string) => !!c && c.platforms.includes(platform);

export function FeatureControlSection({ api }: { api: AdminApi }) {
  const [scope, setScope] = useState<Scope>("global");
  const [orgId, setOrgId] = useState("");
  const catalogue = useAdminData<Catalogue>(api, `${BASE}/catalogue`);
  const workspaces = useAdminData<WorkspacesResponse>(api, "/workspaces", { page: 1, pageSize: 200 });
  const overrides = useAdminData<{ organizations: { orgId: string; name: string | null; version: number; killSwitches: number }[] }>(api, `${BASE}/overrides`);
  const ready = scope === "global" || orgId !== "";
  const params = { scope, orgId: scope === "organization" ? orgId : undefined };
  const config = useAdminData<ConfigResponse>(api, `${BASE}/config`, params, ready);
  const history = useAdminData<{ revisions: Revision[] }>(api, `${BASE}/history`, { ...params, limit: 30 }, ready);
  const effective = useAdminData<Effective>(api, `${BASE}/effective`, { orgId }, scope === "organization" && orgId !== "");
  const [probe, setProbe] = useState<{ platform: string; version: string; runtime: string }>({ platform: "android", version: "", runtime: "" });
  const probeParams = { orgId, platform: probe.platform, version: probe.version.trim() || undefined, runtime: probe.runtime.trim() || undefined };
  const compat = useAdminData<Effective>(api, `${BASE}/effective`, probeParams, scope === "organization" && orgId !== "" && cat0Has(catalogue.data, "android"));

  const changed = () => {
    config.reload();
    history.reload();
    overrides.reload();
    effective.reload();
    compat.reload();
  };

  if (catalogue.loading) return <LoadingBlock label="Loading app controls…" />;
  if (catalogue.error) return <ErrorBlock message={catalogue.error} onRetry={catalogue.reload} />;
  if (!catalogue.data) return null;
  const cat = catalogue.data;

  const orgName = (id: string) => workspaces.data?.items.find((w) => w.id === id)?.name ?? overrides.data?.organizations.find((o) => o.orgId === id)?.name ?? id;

  return (
    <div className="space-y-4">
      <SectionHeading
        eyebrow="Product"
        title="App controls — Desktop, Android, iOS"
        description="Remotely switch registered features, apply emergency kill switches, set the minimum supported version per app and choose which dashboard widgets appear. Shared settings apply to every app; Android and iOS can be overridden separately. Configuration is data only — it never ships code."
      />
      <div role="note" className="rounded-lg border border-warning/40 bg-warning/10 p-3 text-xs text-fg">
        These controls change what the Desktop, Android and iOS apps <strong>show</strong>. They are not an access-control system: hiding a module does not stop an
        authenticated user's client from calling its API — backend permissions and tenant isolation are always enforced by the services themselves. Older
        installed versions that predate this feature do not read this configuration. Every change is recorded in the audit log and can be rolled back.
      </div>
      <aside aria-label="Configuration is not an app release" className="rounded-lg border border-border bg-surface-2 p-3 text-xs text-fg">
        <strong>Publishing here is a configuration change only.</strong> It does <em>not</em> publish an Expo (EAS) update, and it does not release a Desktop or
        Store build. A new mobile JavaScript bundle is published separately through EAS, and a native change needs a new Store build; this page only decides
        what already-installed apps show and which builds are still supported.
      </aside>

      <Panel title="Scope" description="Global applies to every organisation; an organisation override applies on top of it for one workspace.">
        <div className="flex flex-wrap items-end gap-3">
          <label className="text-xs text-muted">
            Scope
            <select
              aria-label="Scope"
              className="mt-1 block rounded-lg border border-border-strong bg-surface-2 px-2 py-1.5 text-sm text-fg"
              value={scope}
              onChange={(e) => setScope(e.target.value as Scope)}
            >
              <option value="global">Global (all organisations)</option>
              <option value="organization">Organisation override</option>
            </select>
          </label>
          {scope === "organization" && (
            <label className="text-xs text-muted">
              Organisation
              <select
                aria-label="Organisation"
                className="mt-1 block min-w-64 rounded-lg border border-border-strong bg-surface-2 px-2 py-1.5 text-sm text-fg"
                value={orgId}
                onChange={(e) => setOrgId(e.target.value)}
              >
                <option value="">Select an organisation…</option>
                {(workspaces.data?.items ?? []).map((w) => (
                  <option key={w.id} value={w.id}>{w.name}</option>
                ))}
              </select>
            </label>
          )}
        </div>
        {scope === "organization" && (overrides.data?.organizations.length ?? 0) > 0 && (
          <p className="mt-3 text-xs text-muted">
            Organisations with overrides:{" "}
            {overrides.data!.organizations.map((o) => (
              <button key={o.orgId} type="button" className="mr-2 underline" onClick={() => setOrgId(o.orgId)}>
                {o.name ?? o.orgId.slice(0, 8)}{o.killSwitches > 0 ? ` (${o.killSwitches} kill)` : ""}
              </button>
            ))}
          </p>
        )}
      </Panel>

      {!ready ? (
        <EmptyBlock title="Choose an organisation" hint="Select the organisation whose override you want to view or change." />
      ) : config.loading ? (
        <LoadingBlock label="Loading configuration…" />
      ) : config.error ? (
        <ErrorBlock message={config.error} onRetry={config.reload} />
      ) : config.data ? (
        <>
          <Editor
            key={`${scope}:${orgId}:${config.data.version}`}
            api={api}
            cat={cat}
            scope={scope}
            orgId={scope === "organization" ? orgId : null}
            config={config.data}
            onChanged={changed}
          />
          {scope === "organization" && effective.data && (
            <Panel title="Effective for this organisation" description={`What ${orgName(orgId)}'s desktop clients are served right now, and why.`}>
              <table className="w-full text-xs">
                <thead><tr className="text-left text-muted"><th scope="col" className="py-1">Feature</th><th scope="col">State</th><th scope="col">Because</th></tr></thead>
                <tbody>
                  {Object.entries(effective.data.explain).map(([id, e]) => (
                    <tr key={id} className="border-t border-border/50">
                      <td className="py-1"><code>{id}</code></td>
                      <td>{e.enabled ? <Badge tone="success">on</Badge> : <Badge tone="danger">off</Badge>}</td>
                      <td>{REASON_LABEL[e.reason] ?? e.reason}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </Panel>
          )}
          {scope === "organization" && cat.platforms.some((p) => p === "android" || p === "ios") && (
            <CompatibilityChecker probe={probe} setProbe={setProbe} state={compat} orgLabel={orgName(orgId)} />
          )}
          <History
            api={api}
            scope={scope}
            orgId={scope === "organization" ? orgId : null}
            version={config.data.version}
            state={history}
            onChanged={changed}
          />
        </>
      ) : null}
    </div>
  );
}

function Editor({
  api, cat, scope, orgId, config, onChanged,
}: {
  api: AdminApi; cat: Catalogue; scope: Scope; orgId: string | null; config: ConfigResponse; onChanged: () => void;
}) {
  const [draft, setDraft] = useState<Draft>(() => draftFromDocument(config.document, cat));
  const [reason, setReason] = useState("");
  const [confirm, setConfirm] = useState(false);
  const [preview, setPreview] = useState<Preview | null>(null);
  const [problem, setProblem] = useState<ServerProblem | null>(null);
  const [busy, setBusy] = useState(false);

  const set = (patch: Partial<Draft>) => {
    setDraft((d) => ({ ...d, ...patch }));
    setPreview(null);
    setConfirm(false);
    setProblem(null);
  };
  const document = useMemo(() => documentFromDraft(draft, scope, cat, config.document), [draft, scope, cat, config.document]);
  const body = { scope, orgId: orgId ?? undefined, document };

  const doPreview = async () => {
    setBusy(true);
    setProblem(null);
    try {
      setPreview(await api.post<Preview>(`${BASE}/preview`, body));
    } catch (e) {
      setPreview(null);
      setProblem(readProblem(e));
    } finally {
      setBusy(false);
    }
  };

  const needsConfirm = preview?.requiresConfirmation ?? false;
  const canPublish = !busy && reason.trim().length > 0 && preview !== null && preview.changes.length > 0 && (!needsConfirm || confirm);

  const doPublish = async () => {
    setBusy(true);
    setProblem(null);
    try {
      const rev = await api.post<Revision>(`${BASE}/publish`, { ...body, baseVersion: config.version, reason: reason.trim(), confirmHighImpact: confirm });
      toast.success(`Published version ${rev.version}`);
      onChanged();
    } catch (e) {
      const p = readProblem(e);
      setProblem(p);
      if (p.code === "confirmation_required") setPreview((x) => (x ? { ...x, requiresConfirmation: true, highImpact: p.highImpact } : x));
    } finally {
      setBusy(false);
    }
  };

  const killed = new Set(draft.killSwitches);
  const sel = "rounded-md border border-border bg-surface-2 px-1.5 py-1 text-xs text-fg";

  return (
    <div className="space-y-4">
      <Panel
        title={`Features — ${scope === "global" ? "global" : "organisation override"} (current version ${config.version})`}
        description="Shared: applies to Desktop, Android and iOS unless a platform layer below says otherwise. 'Inherit' removes this scope's opinion. A kill switch overrides everything below it and is itself reversible."
      >
        <table className="w-full text-xs">
          <thead><tr className="text-left text-muted"><th scope="col" className="py-1">Feature</th><th scope="col">Setting</th><th scope="col">Kill switch</th></tr></thead>
          <tbody>
            {cat.features.map((f) => (
              <tr key={f.id} className="border-t border-border/50 align-top">
                <td className="py-1.5 pr-3">
                  <code className="text-fg">{f.id}</code>{" "}
                  <Badge>{f.kind}</Badge>{!f.wiredIn && <Badge tone="warning">not wired in client</Badge>}
                  <p className="text-muted">{f.description}</p>
                </td>
                <td className="pr-3">
                  <select
                    aria-label={`Setting for ${f.id}`}
                    className={sel}
                    value={draft.features[f.id]}
                    onChange={(e) => set({ features: { ...draft.features, [f.id]: e.target.value as Tri } })}
                  >
                    <option value="inherit">inherit (default {f.default ? "on" : "off"})</option>
                    <option value="on">on</option>
                    <option value="off">off</option>
                  </select>
                </td>
                <td>
                  <label className="flex items-center gap-1.5">
                    <input
                      type="checkbox"
                      aria-label={`Kill switch for ${f.id}`}
                      checked={killed.has(f.id)}
                      onChange={(e) => {
                        setDraft((d) => withKill(d, f.id, e.target.checked));
                        setPreview(null); setConfirm(false); setProblem(null);
                      }}
                    />
                    {killed.has(f.id) ? <span className="font-semibold text-danger">KILLED</span> : <span className="text-muted">off</span>}
                  </label>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </Panel>

      {MOBILE_PLATFORMS.filter((p) => cat.platforms.includes(p)).map((p) => (
        <Panel
          key={p}
          title={`${PLATFORM_LABEL[p]} overrides — ${scope === "global" ? "global" : "organisation override"}`}
          description={`Applied only to the ${PLATFORM_LABEL[p]} app, after the shared setting above. Features not wired into the ${PLATFORM_LABEL[p]} app are marked and have no effect there yet.`}
        >
          <table className="w-full text-xs">
            <thead><tr className="text-left text-muted"><th scope="col" className="py-1">Feature</th><th scope="col">{PLATFORM_LABEL[p]} setting</th><th scope="col">{PLATFORM_LABEL[p]} kill switch</th></tr></thead>
            <tbody>
              {cat.features.filter((f) => f.platforms.includes(p)).map((f) => {
                const killedHere = draft.platformKills[p].includes(f.id);
                return (
                  <tr key={f.id} className="border-t border-border/50 align-top">
                    <td className="py-1.5 pr-3">
                      <code className="text-fg">{f.id}</code>{" "}
                      {f.wiredInMobile === false && <Badge tone="warning">not wired in the mobile app</Badge>}
                    </td>
                    <td className="pr-3">
                      <select
                        aria-label={`${PLATFORM_LABEL[p]} setting for ${f.id}`}
                        className={sel}
                        value={draft.platformFeatures[p][f.id] ?? "inherit"}
                        onChange={(e) => set({ platformFeatures: { ...draft.platformFeatures, [p]: { ...draft.platformFeatures[p], [f.id]: e.target.value as Tri } } })}
                      >
                        <option value="inherit">inherit (shared setting)</option>
                        <option value="on">on</option>
                        <option value="off">off</option>
                      </select>
                    </td>
                    <td>
                      <label className="flex items-center gap-1.5">
                        <input
                          type="checkbox"
                          aria-label={`${PLATFORM_LABEL[p]} kill switch for ${f.id}`}
                          checked={killedHere}
                          onChange={(e) => {
                            setDraft((d) => withPlatformKill(d, p, f.id, e.target.checked));
                            setPreview(null); setConfirm(false); setProblem(null);
                          }}
                        />
                        {killedHere ? <span className="font-semibold text-danger">KILLED ({PLATFORM_LABEL[p]})</span> : <span className="text-muted">off</span>}
                      </label>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </Panel>
      ))}

      <Panel title="Dashboard widgets" description="Order and visibility of the Analytics overview. The most specific scope that sets this replaces the other.">
        <ul className="space-y-1 text-sm">
          {draft.widgetOrder.map((w, i) => (
            <li key={w} className="flex items-center gap-2">
              <label className="flex flex-1 items-center gap-2">
                <input
                  type="checkbox"
                  aria-label={`Show ${w}`}
                  checked={!draft.widgetHidden.includes(w)}
                  onChange={(e) => set({ widgetHidden: e.target.checked ? draft.widgetHidden.filter((x) => x !== w) : [...draft.widgetHidden, w] })}
                />
                <code>{w}</code>
              </label>
              <Button size="sm" variant="subtle" aria-label={`Move ${w} up`} disabled={i === 0} onClick={() => set({ widgetOrder: moveWidget(draft.widgetOrder, w, -1) })}>↑</Button>
              <Button size="sm" variant="subtle" aria-label={`Move ${w} down`} disabled={i === draft.widgetOrder.length - 1} onClick={() => set({ widgetOrder: moveWidget(draft.widgetOrder, w, 1) })}>↓</Button>
            </li>
          ))}
        </ul>
      </Panel>

      <Panel title="Announcement" description="Plain text only (no markup). English is required; other languages already stored are preserved.">
        <label className="flex items-center gap-2 text-sm">
          <input type="checkbox" aria-label="Show an announcement" checked={draft.noticeOn} onChange={(e) => set({ noticeOn: e.target.checked })} />
          Show an announcement
        </label>
        {draft.noticeOn && (
          <div className="mt-3 grid gap-3 sm:grid-cols-2">
            <label className="text-xs text-muted">Id (change it to show again to people who dismissed it)
              <Input aria-label="Announcement id" value={draft.noticeId} maxLength={64} onChange={(e) => set({ noticeId: e.target.value })} />
            </label>
            <label className="text-xs text-muted">Severity
              <select aria-label="Announcement severity" className={`${sel} mt-1 block w-full`} value={draft.noticeSeverity} onChange={(e) => set({ noticeSeverity: e.target.value as "info" | "warning" })}>
                {cat.limits.noticeSeverities.map((s) => <option key={s} value={s}>{s}</option>)}
              </select>
            </label>
            <label className="text-xs text-muted sm:col-span-2">Text (English, ≤ 280 characters)
              <Textarea aria-label="Announcement text" value={draft.noticeText} maxLength={280} onChange={(e) => set({ noticeText: e.target.value })} />
            </label>
            <label className="text-xs text-muted">Expires at (ISO-8601, optional)
              <Input aria-label="Announcement expiry" placeholder="2026-12-31T00:00:00Z" value={draft.noticeExpiresAt} onChange={(e) => set({ noticeExpiresAt: e.target.value })} />
            </label>
            <fieldset className="text-xs text-muted sm:col-span-2">
              <legend>Show on (none ticked = every app)</legend>
              <div className="mt-1 flex flex-wrap gap-4 text-fg">
                {["desktop", "android", "ios"].filter((t) => cat.platforms.includes(t)).map((t) => (
                  <label key={t} className="flex items-center gap-1.5">
                    <input
                      type="checkbox"
                      aria-label={`Show announcement on ${PLATFORM_LABEL[t]}`}
                      checked={draft.noticePlatforms.includes(t)}
                      onChange={(e) => set({ noticePlatforms: e.target.checked ? [...draft.noticePlatforms, t] : draft.noticePlatforms.filter((x) => x !== t) })}
                    />
                    {PLATFORM_LABEL[t]}
                  </label>
                ))}
              </div>
            </fieldset>
          </div>
        )}
      </Panel>

      {scope === "global" && (
        <>
          <Panel title="Desktop version policy (Microsoft Store app)" description="'notify' only suggests updating. 'restrict' blocks builds below the minimum — a high-impact change that needs confirmation. Installed versions without OTA support cannot be affected.">
            <div className="grid gap-3 sm:grid-cols-2">
              <label className="text-xs text-muted">Minimum supported version
                <Input aria-label="Minimum supported version" placeholder="0.3.0" value={draft.minimumSupportedVersion} onChange={(e) => set({ minimumSupportedVersion: e.target.value })} />
              </label>
              <label className="text-xs text-muted">Recommended version
                <Input aria-label="Recommended version" placeholder="0.4.0" value={draft.recommendedVersion} onChange={(e) => set({ recommendedVersion: e.target.value })} />
              </label>
              <label className="text-xs text-muted">Enforcement
                <select aria-label="Enforcement" className={`${sel} mt-1 block w-full`} value={draft.enforcement} onChange={(e) => set({ enforcement: e.target.value as "notify" | "restrict" })}>
                  {cat.limits.enforcementModes.map((m) => <option key={m} value={m}>{m}</option>)}
                </select>
              </label>
              <label className="text-xs text-muted">Microsoft Store URL (https, apps.microsoft.com)
                <Input aria-label="Store URL" value={draft.storeUrl} onChange={(e) => set({ storeUrl: e.target.value })} />
              </label>
              <label className="text-xs text-muted sm:col-span-2">Update message (English, plain text)
                <Textarea aria-label="Update message" value={draft.messageEn} maxLength={280} onChange={(e) => set({ messageEn: e.target.value })} />
              </label>
            </div>
          </Panel>
          {MOBILE_PLATFORMS.filter((p) => cat.platforms.includes(p)).map((p) => (
            <MobilePolicyPanel
              key={p}
              platform={p}
              value={draft.mobilePolicy[p]}
              enforcementModes={cat.limits.enforcementModes}
              onChange={(next) => set({ mobilePolicy: { ...draft.mobilePolicy, [p]: next } })}
            />
          ))}
          <Panel title="Refresh" description={`How long clients trust a configuration. TTL ${cat.limits.ttlSeconds[0]}–${cat.limits.ttlSeconds[1]} s; offline grace ${cat.limits.maxStaleSeconds[0]}–${cat.limits.maxStaleSeconds[1]} s. Blank = defaults.`}>
            <div className="grid gap-3 sm:grid-cols-2">
              <label className="text-xs text-muted">Refresh interval (seconds)
                <Input aria-label="Refresh interval" inputMode="numeric" value={draft.ttlSeconds} onChange={(e) => set({ ttlSeconds: e.target.value.replace(/[^\d]/g, "") })} />
              </label>
              <label className="text-xs text-muted">Maximum offline age (seconds)
                <Input aria-label="Maximum offline age" inputMode="numeric" value={draft.maxStaleSeconds} onChange={(e) => set({ maxStaleSeconds: e.target.value.replace(/[^\d]/g, "") })} />
              </label>
            </div>
          </Panel>
        </>
      )}

      <Panel title="Review and publish">
        <label className="text-xs text-muted">Reason (required, recorded in the audit log)
          <Textarea aria-label="Reason" value={reason} maxLength={500} onChange={(e) => setReason(e.target.value)} />
        </label>
        <div className="mt-3 flex flex-wrap items-center gap-2">
          <Button variant="subtle" disabled={busy} onClick={() => void doPreview()}>Preview changes</Button>
          <Button disabled={!canPublish} onClick={() => void doPublish()}>Publish</Button>
        </div>
        {preview && (
          <div className="mt-3 space-y-2" data-testid="fc-preview">
            <ChangeList changes={preview.changes} />
            {preview.effectiveChanged && preview.effectiveChanged.length > 0 && (
              <p className="text-xs">Effective features that will change: <code>{preview.effectiveChanged.join(", ")}</code></p>
            )}
            {preview.effectiveChangedByPlatform && Object.values(preview.effectiveChangedByPlatform).some((l) => l.length > 0) && (
              <ul className="text-xs" aria-label="Effective changes by app">
                {Object.entries(preview.effectiveChangedByPlatform).filter(([, l]) => l.length > 0).map(([plat, l]) => (
                  <li key={plat}><strong>{PLATFORM_LABEL[plat] ?? plat}</strong>: <code>{l.join(", ")}</code></li>
                ))}
              </ul>
            )}
            {preview.requiresConfirmation && (
              <div className="rounded-lg border border-danger/40 bg-danger/10 p-3 text-xs">
                <p className="font-semibold">High-impact change — confirm to publish:</p>
                <ul className="list-disc pl-5">{preview.highImpact.map((r) => <li key={r}>{r}</li>)}</ul>
                <label className="mt-2 flex items-center gap-2">
                  <input type="checkbox" aria-label="I understand and confirm" checked={confirm} onChange={(e) => setConfirm(e.target.checked)} />
                  I understand and confirm
                </label>
              </div>
            )}
            {preview.changes.length === 0 && <p className="text-xs text-muted">Nothing to publish.</p>}
          </div>
        )}
        <div className="mt-3"><ProblemBox problem={problem} /></div>
      </Panel>
    </div>
  );
}

function History({
  api, scope, orgId, version, state, onChanged,
}: {
  api: AdminApi; scope: Scope; orgId: string | null; version: number;
  state: { data?: { revisions: Revision[] }; loading: boolean; error: string | null; reload: () => void };
  onChanged: () => void;
}) {
  const [target, setTarget] = useState<Revision | null>(null);
  const [reason, setReason] = useState("");
  const [confirm, setConfirm] = useState(false);
  const [highImpact, setHighImpact] = useState<string[]>([]);
  const [problem, setProblem] = useState<ServerProblem | null>(null);
  const [busy, setBusy] = useState(false);

  const close = () => { setTarget(null); setReason(""); setConfirm(false); setHighImpact([]); setProblem(null); };

  const rollback = async () => {
    if (!target) return;
    setBusy(true);
    setProblem(null);
    try {
      const rev = await api.post<Revision>(`${BASE}/rollback`, {
        scope, orgId: orgId ?? undefined, targetVersion: target.version, baseVersion: version, reason: reason.trim(), confirmHighImpact: confirm,
      });
      toast.success(`Rolled back to version ${target.version} as version ${rev.version}`);
      close();
      onChanged();
    } catch (e) {
      const p = readProblem(e);
      setProblem(p);
      if (p.code === "confirmation_required") setHighImpact(p.highImpact);
    } finally {
      setBusy(false);
    }
  };

  return (
    <Panel title="History" description="Append-only. A rollback creates a new revision; nothing is ever deleted.">
      {state.loading ? <LoadingBlock label="Loading history…" /> : state.error ? <ErrorBlock message={state.error} onRetry={state.reload} /> : (state.data?.revisions.length ?? 0) === 0 ? (
        <p className="text-xs text-muted">No revisions yet — every feature is at its default.</p>
      ) : (
        <table className="w-full text-xs">
          <thead><tr className="text-left text-muted"><th scope="col" className="py-1">Version</th><th scope="col">When</th><th scope="col">Who</th><th scope="col">What / why</th><th scope="col" /></tr></thead>
          <tbody>
            {state.data!.revisions.map((r) => (
              <tr key={r.id} className="border-t border-border/50 align-top">
                <td className="py-1.5">v{r.version}{r.version === version && <Badge tone="success">current</Badge>}</td>
                <td>{formatDateTime(r.createdAt)}</td>
                <td>{r.actor.email ?? r.actor.id}</td>
                <td>
                  <Badge>{r.changeType}{r.rolledBackTo ? ` → v${r.rolledBackTo}` : ""}</Badge> {r.reason}
                  <details><summary className="cursor-pointer text-muted">{r.changes.length} change(s)</summary><ChangeList changes={r.changes} /></details>
                </td>
                <td>
                  {r.version !== version && (
                    <Button size="sm" variant="subtle" disabled={r.rollbackEligible === false} title={r.rollbackEligible === false ? "This revision no longer validates under today's schema" : undefined} onClick={() => setTarget(r)}>
                      Roll back to v{r.version}
                    </Button>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {target && (
        <div role="dialog" aria-label={`Roll back to version ${target.version}`} className="mt-4 space-y-2 rounded-lg border border-border bg-surface-2 p-3">
          <p className="text-sm font-medium">Restore the configuration of v{target.version} as a new revision.</p>
          <label className="block text-xs text-muted">Reason (required)
            <Textarea aria-label="Rollback reason" value={reason} maxLength={500} onChange={(e) => setReason(e.target.value)} />
          </label>
          {highImpact.length > 0 && (
            <div className="rounded-lg border border-danger/40 bg-danger/10 p-2 text-xs">
              <ul className="list-disc pl-5">{highImpact.map((h) => <li key={h}>{h}</li>)}</ul>
              <label className="mt-1 flex items-center gap-2"><input type="checkbox" aria-label="Confirm rollback" checked={confirm} onChange={(e) => setConfirm(e.target.checked)} /> I understand and confirm</label>
            </div>
          )}
          <ProblemBox problem={problem} />
          <div className="flex gap-2">
            <Button disabled={busy || reason.trim() === "" || (highImpact.length > 0 && !confirm)} onClick={() => void rollback()}>Roll back</Button>
            <Button variant="subtle" onClick={close}>Cancel</Button>
          </div>
        </div>
      )}
    </Panel>
  );
}


function MobilePolicyPanel({
  platform, value, enforcementModes, onChange,
}: {
  platform: MobilePlatform; value: PolicyDraft; enforcementModes: string[]; onChange: (next: PolicyDraft) => void;
}) {
  const name = PLATFORM_LABEL[platform];
  const store = platform === "ios" ? "App Store (apps.apple.com)" : "Google Play (play.google.com)";
  const bad = invalidRuntimes(value.runtimes);
  const sel = "rounded-md border border-border bg-surface-2 px-1.5 py-1 text-xs text-fg";
  const patch = (p: Partial<PolicyDraft>) => onChange({ ...value, ...p });
  return (
    <Panel
      title={`${name} version policy`}
      description={`Native store version of the ${name} app (versionName / CFBundleShortVersionString) and the Expo runtime versions you still accept. 'restrict' blocks builds below the minimum or on an unlisted runtime — high-impact, needs confirmation. Builds that do not report a version or runtime are never blocked.`}
    >
      <div className="grid gap-3 sm:grid-cols-2">
        <label className="text-xs text-muted">Minimum supported version
          <Input aria-label={`${name} minimum supported version`} placeholder="1.2.0" value={value.minimumSupportedVersion} onChange={(e) => patch({ minimumSupportedVersion: e.target.value })} />
        </label>
        <label className="text-xs text-muted">Recommended version
          <Input aria-label={`${name} recommended version`} placeholder="1.3.0" value={value.recommendedVersion} onChange={(e) => patch({ recommendedVersion: e.target.value })} />
        </label>
        <label className="text-xs text-muted">Enforcement
          <select aria-label={`${name} enforcement`} className={`${sel} mt-1 block w-full`} value={value.enforcement} onChange={(e) => patch({ enforcement: e.target.value as "notify" | "restrict" })}>
            {enforcementModes.map((m) => <option key={m} value={m}>{m}</option>)}
          </select>
        </label>
        <label className="text-xs text-muted">{store} URL (https)
          <Input aria-label={`${name} store URL`} value={value.storeUrl} onChange={(e) => patch({ storeUrl: e.target.value })} />
        </label>
        <label className="text-xs text-muted sm:col-span-2">Supported runtime versions (comma separated; blank = any)
          <Input aria-label={`${name} supported runtime versions`} placeholder="1, 2" value={value.runtimes} onChange={(e) => patch({ runtimes: e.target.value })} aria-invalid={bad.length > 0} />
          {bad.length > 0 && <span role="alert" className="mt-1 block text-danger">Not a valid runtime version: {bad.join(", ")} (letters, digits, dot, dash, underscore; up to 40 characters)</span>}
          {parseRuntimeList(value.runtimes).length > 0 && bad.length === 0 && (
            <span className="mt-1 block">
              A build whose runtime is not in this list is treated as below the minimum. Remove a runtime only after its users have moved to a newer Store build.
            </span>
          )}
        </label>
        <label className="text-xs text-muted sm:col-span-2">Update message (English, plain text)
          <Textarea aria-label={`${name} update message`} value={value.messageEn} maxLength={280} onChange={(e) => patch({ messageEn: e.target.value })} />
        </label>
      </div>
    </Panel>
  );
}

function CompatibilityChecker({
  probe, setProbe, state, orgLabel,
}: {
  probe: { platform: string; version: string; runtime: string };
  setProbe: (p: { platform: string; version: string; runtime: string }) => void;
  state: { data?: Effective; loading: boolean; error: string | null };
  orgLabel: string;
}) {
  const [input, setInput] = useState(probe);
  const sel = "rounded-md border border-border bg-surface-2 px-1.5 py-1 text-xs text-fg";
  const v = state.data?.served.version ?? null;
  return (
    <Panel
      title="Mobile build compatibility check"
      description={`What ${orgLabel} is served for a specific build. Native version, Expo runtime version, EAS update id and schema version are four different things: this check uses the first two. A new EAS update never changes the verdict (it can only run on a binary whose runtime already matches).`}
    >
      <div className="flex flex-wrap items-end gap-3">
        <label className="text-xs text-muted">App
          <select aria-label="Check platform" className={`${sel} mt-1 block`} value={input.platform} onChange={(e) => setInput({ ...input, platform: e.target.value })}>
            <option value="android">Android</option>
            <option value="ios">iOS</option>
          </select>
        </label>
        <label className="text-xs text-muted">Native app version
          <Input aria-label="Check native version" placeholder="1.2.0" value={input.version} onChange={(e) => setInput({ ...input, version: e.target.value })} />
        </label>
        <label className="text-xs text-muted">Expo runtime version
          <Input aria-label="Check runtime version" placeholder="1" value={input.runtime} onChange={(e) => setInput({ ...input, runtime: e.target.value })} />
        </label>
        <Button variant="subtle" onClick={() => setProbe(input)}>Check</Button>
      </div>
      {state.loading ? (
        <p className="mt-3 text-xs text-muted">Checking…</p>
      ) : state.error ? (
        <p role="alert" className="mt-3 text-xs text-danger">{state.error}</p>
      ) : state.data ? (
        <div className="mt-3 space-y-1 text-xs" data-testid="fc-compat">
          <p>
            Verdict for {PLATFORM_LABEL[probe.platform] ?? probe.platform}{probe.version ? ` ${probe.version}` : ""}{probe.runtime ? ` (runtime ${probe.runtime})` : ""}:{" "}
            {v ? <Badge tone={v.state === "update_required" ? "danger" : v.state === "update_available" ? "warning" : "success"}>{v.state}</Badge> : <Badge>no policy</Badge>}
            {v && v.runtimeSupported === false && <span className="ml-2 text-danger">runtime not on the accepted list</span>}
          </p>
          <p className="text-muted">Served configuration version {state.data.served.configVersion}. Features off for this build: {Object.entries(state.data.served.features).filter(([, on]) => !on).map(([id]) => id).join(", ") || "none"}.</p>
        </div>
      ) : null}
    </Panel>
  );
}
