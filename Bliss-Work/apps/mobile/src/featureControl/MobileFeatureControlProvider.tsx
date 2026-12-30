/**
 * Wires the framework-free remote-configuration controller (packages/app lib/featureControl) into the React Native app.
 *
 * Differences from the desktop provider, deliberately:
 *   - platform comes from `Platform.OS` (android | ios) and the request carries the NATIVE app version and the Expo RUNTIME
 *     version (three different things: store build, binary's JS-compat key, and the OTA update id — only the first two are sent);
 *   - the cache sits in AsyncStorage behind a hydrated in-memory adapter (see hydratedStore.ts);
 *   - resume is AppState "active";
 *   - the identity (`userId:orgId`) is exactly the desktop's, so sign-out, user switch and organisation switch drop and
 *     reload the cache the same way and one tenant's configuration is never shown to another.
 *
 * Without this provider (tests, the launcher quick-action root) every hook returns `DEFAULT_FEATURES` (catalogue fallbacks).
 * Failure mode everywhere is "behave like the app did before remote config": catalogue fallbacks (every module ON, deferred
 * `feature.mail.external` OFF — see `effective.ts`).
 */
import { useEffect, useMemo, useState, useSyncExternalStore, type ReactNode } from 'react';
import { AppState } from 'react-native';
import { useRuntime } from '@taskboard/app/lib/runtime';
import { useSession } from '@taskboard/app/store/session';
import { logger } from '@taskboard/shared';
import { ConfigCache } from '@taskboard/app/lib/featureControl/cache';
import { FeatureControlController } from '@taskboard/app/lib/featureControl/controller';
import { resolveFeatures, resolveNotice, resolveVersion } from '@taskboard/app/lib/featureControl/effective';
import { SCHEMA_VERSION, type ClientPlatform } from '@taskboard/app/lib/featureControl/schema';
import { createUpdatesAdapter, type UpdatesAdapter } from '../updates/updatesAdapter';
import { HydratedKeyValueStore } from './hydratedStore';
import { Ctx, currentPlatform, type MobileFeatureControlValue } from './context';

export { StaticMobileFeatureControl, useMobileFeature, useMobileFeatureControl, type MobileFeatureControlValue } from './context';

export function MobileFeatureControlProvider({
  children,
  adapter,
  store,
}: {
  children: ReactNode;
  /** Injection points for tests. */
  adapter?: UpdatesAdapter;
  store?: HydratedKeyValueStore;
}) {
  const { api } = useRuntime();
  const identity = useSession((s) => (s.status === 'authed' && s.user ? `${s.user.id}:${s.user.orgId}` : null));
  const platform: ClientPlatform = currentPlatform();
  const native = useMemo(() => adapter ?? createUpdatesAdapter(), [adapter]);
  const appVersion = native.nativeAppVersion();
  const runtimeVersion = native.runtimeVersion();
  const hydratedStore = useMemo(() => store ?? new HydratedKeyValueStore(), [store]);
  const [hydrated, setHydrated] = useState(false);

  useEffect(() => {
    let live = true;
    void hydratedStore.hydrate().then(() => live && setHydrated(true));
    return () => {
      live = false;
    };
  }, [hydratedStore]);

  const controller = useMemo(
    () =>
      new FeatureControlController({
        platform,
        cache: new ConfigCache(hydratedStore, platform),
        fetchConfig: ({ etag }) => api.clientConfig({ platform, version: appVersion, runtime: runtimeVersion, schema: SCHEMA_VERSION, etag }),
        // Event names and counts only — never a payload, token or identity.
        log: (event, data) => logger.warn(`featureControl:${event}`, data),
      }),
    [api, platform, hydratedStore, appVersion, runtimeVersion],
  );

  useEffect(() => {
    const sub = AppState.addEventListener('change', (s) => {
      if (s === 'active') controller.notifyResume();
    });
    return () => {
      sub.remove();
      controller.dispose();
    };
  }, [controller]);

  // Sign-in, sign-out, user switch and org switch are all just "the identity changed". Not before the cache is loaded.
  useEffect(() => {
    if (hydrated) controller.setIdentity(identity);
  }, [controller, identity, hydrated]);

  const state = useSyncExternalStore(controller.subscribe, controller.getState);

  const value = useMemo<MobileFeatureControlValue>(
    () => ({
      active: true,
      platform: currentPlatform(),
      features: resolveFeatures(state.config),
      notice: resolveNotice(state.config, Date.now()),
      version: resolveVersion(state.config, appVersion, runtimeVersion),
      appVersion,
      runtimeVersion,
      state: { source: state.source, loading: state.loading, lastCheckedAt: state.lastCheckedAt, lastError: state.lastError, failures: state.failures },
      refresh: () => controller.refresh(),
    }),
    // state.tick is part of `state`'s identity: it changes when only time changed the answer (expiry).
    [controller, state, appVersion, runtimeVersion],
  );

  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

