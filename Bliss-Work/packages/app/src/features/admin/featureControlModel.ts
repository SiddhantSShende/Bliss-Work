/**
 * Pure model behind the Desktop controls admin section: turns a server document into an editable draft and back,
 * and reads the server's structured error bodies. No React, no network — unit-tested on its own.
 *
 * The SERVER is the authority: it validates every document against the catalogue, requires confirmation for
 * high-impact changes and enforces optimistic concurrency. Nothing here is a security boundary; it only keeps the
 * form from composing obviously wrong documents and presents the server's answer faithfully.
 */
import { AdminApiError } from "./api";

export type Scope = "global" | "organization";
/** The two mobile targets that have their own layer and version policy. Desktop has a policy but no feature layer. */
export const MOBILE_PLATFORMS = ["android", "ios"] as const;
export type MobilePlatform = (typeof MOBILE_PLATFORMS)[number];
export const PLATFORM_LABEL: Record<string, string> = { desktop: "Desktop", android: "Android", ios: "iOS" };
export type Tri = "inherit" | "on" | "off";

export interface CatalogueFeature {
  id: string;
  kind: "module" | "feature";
  description: string;
  default: boolean;
  failClosed: boolean;
  parent: string | null;
  platforms: string[];
  wiredIn: boolean;
  /** Mobile client reads this id (a feature may be registered for a platform but not yet wired in the app). */
  wiredInMobile?: boolean;
}
export interface Catalogue {
  schemaVersion: number;
  platforms: string[];
  features: CatalogueFeature[];
  dashboardWidgets: string[];
  limits: { ttlSeconds: [number, number]; maxStaleSeconds: [number, number]; noticeSeverities: string[]; enforcementModes: string[] };
}

export interface PolicyDocument {
  recommendedVersion?: string | null;
  minimumSupportedVersion?: string | null;
  enforcement?: "notify" | "restrict";
  storeUrl?: string | null;
  message?: Record<string, string> | null;
  /** Mobile only: Expo runtime versions accepted. Absent = any. */
  supportedRuntimeVersions?: string[] | null;
}

export interface ConfigDocument {
  schemaVersion: number;
  features?: Record<string, { enabled: boolean }>;
  killSwitches?: string[];
  desktop?: PolicyDocument;
  /** Per-platform feature layers (applied after the shared `features`, before kill switches). */
  platforms?: Partial<Record<MobilePlatform, { features?: Record<string, { enabled: boolean }>; killSwitches?: string[] }>>;
  /** Mobile version policies (global scope only). */
  mobile?: Partial<Record<MobilePlatform, PolicyDocument>>;
  refresh?: { ttlSeconds?: number; maxStaleSeconds?: number };
  ui?: {
    dashboardWidgets?: { order?: string[]; hidden?: string[] };
    notice?: { id: string; severity: "info" | "warning"; text: Record<string, string>; expiresAt?: string | null; platforms?: string[] | null } | null;
  };
}

export interface PolicyDraft {
  recommendedVersion: string;
  minimumSupportedVersion: string;
  enforcement: "notify" | "restrict";
  storeUrl: string;
  messageEn: string;
  /** Mobile only. Comma/space separated; blank = any runtime. */
  runtimes: string;
}

export interface Draft {
  features: Record<string, Tri>;
  killSwitches: string[];
  widgetOrder: string[];
  widgetHidden: string[];
  recommendedVersion: string;
  minimumSupportedVersion: string;
  enforcement: "notify" | "restrict";
  storeUrl: string;
  messageEn: string;
  ttlSeconds: string;
  maxStaleSeconds: string;
  noticeOn: boolean;
  noticeId: string;
  noticeSeverity: "info" | "warning";
  noticeText: string;
  noticeExpiresAt: string;
  /** Which targets the announcement is shown to. Empty = every target. */
  noticePlatforms: string[];
  platformFeatures: Record<MobilePlatform, Record<string, Tri>>;
  platformKills: Record<MobilePlatform, string[]>;
  mobilePolicy: Record<MobilePlatform, PolicyDraft>;
}

const emptyPolicy = (): PolicyDraft => ({ recommendedVersion: "", minimumSupportedVersion: "", enforcement: "notify", storeUrl: "", messageEn: "", runtimes: "" });

function policyDraft(p: PolicyDocument | undefined): PolicyDraft {
  return {
    recommendedVersion: p?.recommendedVersion ?? "",
    minimumSupportedVersion: p?.minimumSupportedVersion ?? "",
    enforcement: p?.enforcement ?? "notify",
    storeUrl: p?.storeUrl ?? "",
    messageEn: p?.message?.en ?? "",
    runtimes: (p?.supportedRuntimeVersions ?? []).join(", "),
  };
}

/** "1, 2 3" -> ["1","2","3"] (deduplicated, order kept). The server validates the alphabet; this only splits. */
export function parseRuntimeList(text: string): string[] {
  return [...new Set(text.split(/[\s,;]+/).map((x) => x.trim()).filter(Boolean))];
}

/** Same alphabet/length as the server (versions.py valid_runtime): letters, digits, '.', '_', '-'; ≤ 40; must start alphanumeric. */
export const RUNTIME_RE = /^[A-Za-z0-9][A-Za-z0-9._-]{0,39}$/;
export const invalidRuntimes = (text: string): string[] => parseRuntimeList(text).filter((r) => !RUNTIME_RE.test(r));

export function draftFromDocument(doc: ConfigDocument | null | undefined, catalogue: Catalogue): Draft {
  const d = doc ?? { schemaVersion: catalogue.schemaVersion };
  const features: Record<string, Tri> = {};
  for (const f of catalogue.features) {
    const o = d.features?.[f.id];
    features[f.id] = o === undefined ? "inherit" : o.enabled ? "on" : "off";
  }
  const order = d.ui?.dashboardWidgets?.order ?? [];
  const widgetOrder = [...order.filter((w) => catalogue.dashboardWidgets.includes(w)), ...catalogue.dashboardWidgets.filter((w) => !order.includes(w))];
  const n = d.ui?.notice ?? null;
  const platformFeatures = { android: {}, ios: {} } as Record<MobilePlatform, Record<string, Tri>>;
  const platformKills = { android: [], ios: [] } as Record<MobilePlatform, string[]>;
  for (const p of MOBILE_PLATFORMS) {
    for (const f of catalogue.features) {
      if (!f.platforms.includes(p)) continue;
      const o = d.platforms?.[p]?.features?.[f.id];
      platformFeatures[p][f.id] = o === undefined ? "inherit" : o.enabled ? "on" : "off";
    }
    platformKills[p] = [...(d.platforms?.[p]?.killSwitches ?? [])].sort();
  }
  return {
    features,
    killSwitches: [...(d.killSwitches ?? [])].sort(),
    widgetOrder,
    widgetHidden: [...(d.ui?.dashboardWidgets?.hidden ?? [])],
    recommendedVersion: d.desktop?.recommendedVersion ?? "",
    minimumSupportedVersion: d.desktop?.minimumSupportedVersion ?? "",
    enforcement: d.desktop?.enforcement ?? "notify",
    storeUrl: d.desktop?.storeUrl ?? "",
    messageEn: d.desktop?.message?.en ?? "",
    ttlSeconds: d.refresh?.ttlSeconds === undefined ? "" : String(d.refresh.ttlSeconds),
    maxStaleSeconds: d.refresh?.maxStaleSeconds === undefined ? "" : String(d.refresh.maxStaleSeconds),
    noticeOn: n !== null,
    noticeId: n?.id ?? "",
    noticeSeverity: n?.severity ?? "info",
    noticeText: n?.text?.en ?? "",
    noticeExpiresAt: n?.expiresAt ?? "",
    noticePlatforms: [...(n?.platforms ?? [])],
    platformFeatures,
    platformKills,
    mobilePolicy: { android: policyDraft(d.mobile?.android), ios: policyDraft(d.mobile?.ios) },
  };
}

const blank = (s: string) => s.trim() === "";

/**
 * Compose the document to send. Absent == inherit/default, so an untouched form for an empty scope yields
 * `{schemaVersion}` only. Locale entries other than `en` that already exist on the server are preserved by the
 * caller passing `base` (the loaded document); this form edits the English text only.
 */
export function documentFromDraft(
  draft: Draft,
  scope: Scope,
  catalogue: Pick<Catalogue, "schemaVersion" | "dashboardWidgets">,
  base?: ConfigDocument | null,
): ConfigDocument {
  const schemaVersion = catalogue.schemaVersion;
  const doc: ConfigDocument = { schemaVersion };
  const features: Record<string, { enabled: boolean }> = {};
  for (const [id, v] of Object.entries(draft.features)) if (v !== "inherit") features[id] = { enabled: v === "on" };
  if (Object.keys(features).length) doc.features = features;
  if (draft.killSwitches.length) doc.killSwitches = [...new Set(draft.killSwitches)].sort();

  const widgets: { order?: string[]; hidden?: string[] } = {};
  if (draft.widgetHidden.length) widgets.hidden = [...draft.widgetHidden];
  // Persist the order only when it differs from the catalogue order (or one was already stored), to keep documents minimal.
  const orderChanged = draft.widgetOrder.join("|") !== catalogue.dashboardWidgets.join("|");
  if (orderChanged || (base?.ui?.dashboardWidgets?.order?.length ?? 0) > 0) widgets.order = [...draft.widgetOrder];
  const ui: NonNullable<ConfigDocument["ui"]> = {};
  if (widgets.hidden?.length || widgets.order?.length) ui.dashboardWidgets = widgets;
  if (draft.noticeOn) {
    const baseText = base?.ui?.notice?.text ?? {};
    ui.notice = {
      id: draft.noticeId.trim(),
      severity: draft.noticeSeverity,
      text: { ...baseText, en: draft.noticeText },
      ...(blank(draft.noticeExpiresAt) ? {} : { expiresAt: draft.noticeExpiresAt.trim() }),
      ...(draft.noticePlatforms.length ? { platforms: [...draft.noticePlatforms] } : {}),
    };
  }
  if (Object.keys(ui).length) doc.ui = ui;

  // Per-platform layers apply at both scopes; absent == nothing to say, so an untouched draft adds no key.
  const layers: NonNullable<ConfigDocument["platforms"]> = {};
  for (const p of MOBILE_PLATFORMS) {
    const pf: Record<string, { enabled: boolean }> = {};
    for (const [id, v] of Object.entries(draft.platformFeatures[p] ?? {})) if (v !== "inherit") pf[id] = { enabled: v === "on" };
    const kills = [...new Set(draft.platformKills[p] ?? [])].sort();
    if (Object.keys(pf).length || kills.length) layers[p] = { ...(Object.keys(pf).length ? { features: pf } : {}), ...(kills.length ? { killSwitches: kills } : {}) };
  }
  if (Object.keys(layers).length) doc.platforms = layers;

  if (scope === "global") {
    const mobile: NonNullable<ConfigDocument["mobile"]> = {};
    for (const p of MOBILE_PLATFORMS) {
      const pd = draft.mobilePolicy[p];
      const policy: PolicyDocument = {};
      if (!blank(pd.recommendedVersion)) policy.recommendedVersion = pd.recommendedVersion.trim();
      if (!blank(pd.minimumSupportedVersion)) policy.minimumSupportedVersion = pd.minimumSupportedVersion.trim();
      if (pd.enforcement !== "notify") policy.enforcement = pd.enforcement;
      if (!blank(pd.storeUrl)) policy.storeUrl = pd.storeUrl.trim();
      if (!blank(pd.messageEn)) policy.message = { ...(base?.mobile?.[p]?.message ?? {}), en: pd.messageEn };
      const runtimes = parseRuntimeList(pd.runtimes);
      if (runtimes.length) policy.supportedRuntimeVersions = runtimes;
      if (Object.keys(policy).length) mobile[p] = policy;
    }
    if (Object.keys(mobile).length) doc.mobile = mobile;
    const desktop: NonNullable<ConfigDocument["desktop"]> = {};
    if (!blank(draft.recommendedVersion)) desktop.recommendedVersion = draft.recommendedVersion.trim();
    if (!blank(draft.minimumSupportedVersion)) desktop.minimumSupportedVersion = draft.minimumSupportedVersion.trim();
    if (draft.enforcement !== "notify") desktop.enforcement = draft.enforcement;
    if (!blank(draft.storeUrl)) desktop.storeUrl = draft.storeUrl.trim();
    if (!blank(draft.messageEn)) desktop.message = { ...(base?.desktop?.message ?? {}), en: draft.messageEn };
    if (Object.keys(desktop).length) doc.desktop = desktop;
    const refresh: NonNullable<ConfigDocument["refresh"]> = {};
    if (!blank(draft.ttlSeconds)) refresh.ttlSeconds = Number(draft.ttlSeconds);
    if (!blank(draft.maxStaleSeconds)) refresh.maxStaleSeconds = Number(draft.maxStaleSeconds);
    if (Object.keys(refresh).length) doc.refresh = refresh;
  }
  return doc;
}

/** Toggle one kill switch in a draft. */
export function withKill(draft: Draft, id: string, active: boolean): Draft {
  const set = new Set(draft.killSwitches);
  if (active) set.add(id);
  else set.delete(id);
  return { ...draft, killSwitches: [...set].sort() };
}

/** Toggle one kill switch in ONE platform's layer. */
export function withPlatformKill(draft: Draft, platform: MobilePlatform, id: string, active: boolean): Draft {
  const set = new Set(draft.platformKills[platform]);
  if (active) set.add(id);
  else set.delete(id);
  return { ...draft, platformKills: { ...draft.platformKills, [platform]: [...set].sort() } };
}

export function moveWidget(order: string[], id: string, delta: -1 | 1): string[] {
  const i = order.indexOf(id);
  const j = i + delta;
  if (i < 0 || j < 0 || j >= order.length) return order;
  const next = [...order];
  [next[i], next[j]] = [next[j]!, next[i]!];
  return next;
}

export interface ServerProblem {
  status: number;
  code: string | null;
  message: string;
  errors: { path: string; message: string }[];
  highImpact: string[];
  currentVersion: number | null;
}

/** Normalise any failure into something the form can show. Never throws. */
export function readProblem(err: unknown): ServerProblem {
  if (!(err instanceof AdminApiError)) {
    return { status: 0, code: null, message: err instanceof Error ? err.message : "The request failed.", errors: [], highImpact: [], currentVersion: null };
  }
  const body = (err.body ?? {}) as { detail?: unknown };
  const detail = body.detail;
  if (detail && typeof detail === "object" && !Array.isArray(detail)) {
    const d = detail as Record<string, unknown>;
    const errors = Array.isArray(d.errors)
      ? (d.errors as unknown[]).flatMap((e) => {
          const r = e as Record<string, unknown>;
          return typeof r?.path === "string" ? [{ path: r.path, message: String(r.message ?? "") }] : [];
        })
      : [];
    return {
      status: err.status,
      code: typeof d.code === "string" ? d.code : null,
      message: typeof d.message === "string" ? d.message : err.message,
      errors,
      highImpact: Array.isArray(d.highImpact) ? (d.highImpact as unknown[]).map(String) : [],
      currentVersion: typeof d.currentVersion === "number" ? d.currentVersion : null,
    };
  }
  return { status: err.status, code: null, message: err.message, errors: [], highImpact: [], currentVersion: null };
}
