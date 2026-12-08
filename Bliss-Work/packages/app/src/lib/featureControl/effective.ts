/**
 * Pure: (validated config | null) -> what the UI should do. No I/O, no clock except the `now` argument.
 *
 * config === null means "no valid configuration": never fetched, fetch failed with nothing cached, cache corrupt, or
 * cache past its hard expiry. Everything then takes its catalogue fallback, except `failClosed` features which are OFF.
 */
import { FEATURE_IDS, FEATURES, type FeatureId, WIDGET_IDS, type WidgetId } from "./catalogue";
import type { ClientConfig, ClientConfigNotice } from "./schema";
import { versionState, type VersionPolicy, type VersionState } from "./version";

export type FeatureMap = Readonly<Record<FeatureId, boolean>>;

export function resolveFeatures(config: ClientConfig | null): FeatureMap {
  const out = {} as Record<FeatureId, boolean>;
  const decide = (id: FeatureId): boolean => {
    if (id in out) return out[id];
    const def = FEATURES[id];
    let value = config ? (config.features[id] ?? def.fallback) : def.failClosed ? false : def.fallback;
    // Defence in depth: the server already folds kill switches into `features`; a kill listed here wins regardless.
    if (config?.killSwitches.includes(id)) value = false;
    if (value && def.parent && !decide(def.parent)) value = false;
    out[id] = value;
    return value;
  };
  for (const id of FEATURE_IDS) decide(id);
  return out;
}

export const DEFAULT_FEATURES: FeatureMap = resolveFeatures(null);

export interface DashboardLayout {
  /** Widgets to render, in order. Hidden ones are already removed. */
  visible: readonly WidgetId[];
  hidden: ReadonlySet<WidgetId>;
}

export function resolveDashboard(config: ClientConfig | null): DashboardLayout {
  const hidden = new Set<WidgetId>(config?.dashboard.hidden ?? []);
  const order = config?.dashboard.order ?? WIDGET_IDS;
  return { visible: order.filter((w) => !hidden.has(w)), hidden };
}

export function resolveNotice(config: ClientConfig | null, now: number): ClientConfigNotice | null {
  const n = config?.notice;
  if (!n) return null;
  if (n.expiresAt) {
    const t = Date.parse(n.expiresAt);
    if (!Number.isFinite(t) || t <= now) return null;
  }
  return n;
}

export interface VersionVerdict {
  state: VersionState;
  policy: VersionPolicy | null;
}

export function resolveVersion(config: ClientConfig | null, appVersion: string | null, runtimeVersion: string | null = null): VersionVerdict {
  const policy = config?.versionPolicy ?? null;
  return { state: versionState(policy, appVersion, runtimeVersion), policy };
}

/** Pick the right string for the UI language: exact tag, then base language, then English. */
export function pickText(text: Record<string, string> | null | undefined, language: string): string | null {
  if (!text) return null;
  const lang = language.toLowerCase();
  const exact = Object.keys(text).find((k) => k.toLowerCase() === lang);
  if (exact) return text[exact] ?? null;
  const base = lang.split("-")[0]!;
  const baseKey = Object.keys(text).find((k) => k.toLowerCase() === base);
  if (baseKey) return text[baseKey] ?? null;
  return text.en ?? null;
}
