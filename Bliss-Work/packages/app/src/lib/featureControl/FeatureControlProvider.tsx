/**
 * Wires the framework-free controller into React and exposes the effective configuration through hooks.
 *
 * ACTIVE only for the Electron build (`config.kind === "electron"`). On web and mobile the provider is inert: every
 * feature takes its fallback (enabled), no request is made, nothing is cached — the website behaves exactly as before
 * and stays independently deployable. Remote configuration for those platforms is out of scope for v1.
 *
 * Rendered OUTSIDE any component that calls a hook below? Then the hooks return the inert defaults. That is deliberate:
 * every existing component test, and every surface mounted before the provider (the Electron sticky windows have their
 * own entry points and never mount it), keeps working with all features on.
 */
import { createContext, useContext, useEffect, useMemo, useState, useSyncExternalStore, type ReactNode } from "react";
import { ConfigCache } from "./cache";
import { FeatureControlController, type ControllerState } from "./controller";
import type { FeatureId } from "./catalogue";
import {
  DEFAULT_FEATURES,
  resolveDashboard,
  resolveFeatures,
  resolveNotice,
  resolveVersion,
  type DashboardLayout,
  type FeatureMap,
  type VersionVerdict,
} from "./effective";
import type { ClientConfigNotice } from "./schema";
import { SCHEMA_VERSION } from "./schema";
import { useRuntime } from "../runtime";
import { useSession } from "../../store/session";
import { logger } from "@taskboard/shared";

export interface FeatureControlValue {
  /** False on web/mobile: nothing is fetched and everything is at its fallback. */
  active: boolean;
  features: FeatureMap;
  dashboard: DashboardLayout;
  notice: ClientConfigNotice | null;
  version: VersionVerdict;
  /** This build's version, when the host reports one. */
  appVersion: string | null;
  state: Pick<ControllerState, "source" | "loading" | "lastCheckedAt" | "lastError" | "failures">;
  /** Ask for a fresh answer now (the "I've updated, check again" button). Resolves when the attempt finishes. */
  refresh: () => Promise<void>;
}

const INERT: FeatureControlValue = {
  active: false,
  features: DEFAULT_FEATURES,
  dashboard: resolveDashboard(null),
  notice: null,
  version: { state: "unknown", policy: null },
  appVersion: null,
  state: { source: "none", loading: false, lastCheckedAt: null, lastError: null, failures: 0 },
  refresh: () => Promise.resolve(),
};

const Ctx = createContext<FeatureControlValue>(INERT);

const NO_STATE: ControllerState = {
  identity: null, config: null, source: "none", loading: false, lastCheckedAt: null, lastError: null, failures: 0, tick: 0,
};
const noopSubscribe = () => () => {};

export function FeatureControlProvider({ children }: { children: ReactNode }) {
  const { api, config } = useRuntime();
  const active = config.kind === "electron";
  const identity = useSession((s) => (s.status === "authed" && s.user ? `${s.user.id}:${s.user.orgId}` : null));
  const [appVersion, setAppVersion] = useState<string | null>(null);

  // The version is read once and shared by every request, so the first fetch never goes out before it is known.
  const versionPromise = useMemo(
    () => (active ? (config.appVersion?.() ?? Promise.resolve(null)).catch(() => null) : Promise.resolve(null)),
    [active, config],
  );
  useEffect(() => {
    let live = true;
    void versionPromise.then((v) => live && setAppVersion(typeof v === "string" ? v : null));
    return () => {
      live = false;
    };
  }, [versionPromise]);

  const controller = useMemo(
    () =>
      active
        ? new FeatureControlController({
            cache: new ConfigCache(),
            fetchConfig: async ({ etag }) =>
              api.clientConfig({ platform: "desktop", version: await versionPromise, schema: SCHEMA_VERSION, etag }),
            // Event names and counts only — never a payload, a token or an identity.
            log: (event, data) => logger.warn(`featureControl:${event}`, data),
          })
        : null,
    [active, api, versionPromise],
  );

  useEffect(() => {
    if (!controller) return;
    const resume = () => {
      if (document.visibilityState !== "hidden") controller.notifyResume();
    };
    document.addEventListener("visibilitychange", resume);
    window.addEventListener("online", resume);
    window.addEventListener("focus", resume);
    return () => {
      document.removeEventListener("visibilitychange", resume);
      window.removeEventListener("online", resume);
      window.removeEventListener("focus", resume);
      controller.dispose();
    };
  }, [controller]);

  // Sign-in, sign-out, user switch and organisation switch are all just "the identity changed".
  useEffect(() => {
    controller?.setIdentity(identity);
  }, [controller, identity]);

  const state = useSyncExternalStore(controller?.subscribe ?? noopSubscribe, controller?.getState ?? (() => NO_STATE));

  const value = useMemo<FeatureControlValue>(() => {
    if (!controller) return INERT;
    return {
      active: true,
      features: resolveFeatures(state.config),
      dashboard: resolveDashboard(state.config),
      notice: resolveNotice(state.config, Date.now()),
      version: resolveVersion(state.config, appVersion),
      appVersion,
      state: {
        source: state.source,
        loading: state.loading,
        lastCheckedAt: state.lastCheckedAt,
        lastError: state.lastError,
        failures: state.failures,
      },
      refresh: () => controller.refresh(),
    };
    // state.tick is part of `state`'s identity: it changes when only time changed the answer (expiry).
  }, [controller, state, appVersion]);

  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

/**
 * Supply a fixed value. For tests and for any host that already knows the answer; no fetching, no cache, no timers.
 * `overrides.features` is merged over the all-enabled defaults.
 */
export function StaticFeatureControl({
  overrides = {},
  children,
}: {
  overrides?: Partial<Omit<FeatureControlValue, "features">> & { features?: Partial<Record<FeatureId, boolean>> };
  children: ReactNode;
}) {
  const value = useMemo<FeatureControlValue>(
    () => ({ ...INERT, active: true, ...overrides, features: { ...DEFAULT_FEATURES, ...overrides.features } }),
    [overrides],
  );
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export function useFeatureControl(): FeatureControlValue {
  return useContext(Ctx);
}

/** Is this registered capability on? Safe anywhere; without a provider it is on. */
export function useFeature(id: FeatureId): boolean {
  return useContext(Ctx).features[id];
}

export function useDashboardLayout(): DashboardLayout {
  return useContext(Ctx).dashboard;
}
