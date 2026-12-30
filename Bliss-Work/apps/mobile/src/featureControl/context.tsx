/**
 * The remote-configuration CONTEXT and its hooks, with no dependency on the runtime, the session store or AsyncStorage.
 * Screens, gates and navigators import from here so they stay cheap to load and easy to test; only the provider
 * (MobileFeatureControlProvider.tsx) talks to the network and the cache.
 */
import { createContext, useContext, useMemo, type ReactNode } from 'react';
import { Platform } from 'react-native';
import type { FeatureId } from '@taskboard/app/lib/featureControl/catalogue';
import { DEFAULT_FEATURES, type FeatureMap, type VersionVerdict } from '@taskboard/app/lib/featureControl/effective';
import type { ControllerState } from '@taskboard/app/lib/featureControl/controller';
import type { ClientConfigNotice } from '@taskboard/app/lib/featureControl/schema';

export interface MobileFeatureControlValue {
  /** False without a provider: nothing fetched, every feature at its catalogue fallback (`DEFAULT_FEATURES`). */
  active: boolean;
  platform: 'android' | 'ios';
  features: FeatureMap;
  notice: ClientConfigNotice | null;
  version: VersionVerdict;
  /** Native store version of this binary (versionName / CFBundleShortVersionString), when known. */
  appVersion: string | null;
  /** Expo runtime version of this binary, when known. Never an update id. */
  runtimeVersion: string | null;
  state: Pick<ControllerState, 'source' | 'loading' | 'lastCheckedAt' | 'lastError' | 'failures'>;
  refresh: () => Promise<void>;
}

export const currentPlatform = (): 'android' | 'ios' => (Platform.OS === 'ios' ? 'ios' : 'android');

export const INERT: MobileFeatureControlValue = {
  active: false,
  platform: 'android',
  features: DEFAULT_FEATURES,
  notice: null,
  version: { state: 'unknown', policy: null },
  appVersion: null,
  runtimeVersion: null,
  state: { source: 'none', loading: false, lastCheckedAt: null, lastError: null, failures: 0 },
  refresh: () => Promise.resolve(),
};

export const Ctx = createContext<MobileFeatureControlValue>(INERT);

/** Fixed value for tests and hosts that already know the answer: no fetching, no cache, no timers. */
export function StaticMobileFeatureControl({
  overrides = {},
  children,
}: {
  overrides?: Partial<Omit<MobileFeatureControlValue, 'features'>> & { features?: Partial<Record<FeatureId, boolean>> };
  children: ReactNode;
}) {
  const value = useMemo<MobileFeatureControlValue>(() => ({ ...INERT, active: true, ...overrides, features: { ...DEFAULT_FEATURES, ...overrides.features } }), [overrides]);
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export function useMobileFeatureControl(): MobileFeatureControlValue {
  return useContext(Ctx);
}

/** Is this registered capability on? Safe anywhere; without a provider it returns the catalogue fallback. */
export function useMobileFeature(id: FeatureId): boolean {
  return useContext(Ctx).features[id];
}
