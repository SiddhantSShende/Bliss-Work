/**
 * The ONLY file that touches the `expo-updates` / `expo-application` native modules.
 *
 * Everything else (the UpdateManager, the config provider, the gates) depends on the small `UpdatesAdapter` interface
 * below, so it is testable without a device and keeps working — as "updates unavailable" — in any build where the
 * native module is absent or disabled:
 *   - Metro dev client / `__DEV__` (expo-updates is disabled by the library itself),
 *   - a binary built before expo-updates was linked in,
 *   - unit tests (no native runtime).
 * Loading is lazy and wrapped in try/catch, so a missing module can never crash start-up.
 */

export interface UpdateCheck {
  /** A different update (or a rollback to the embedded bundle) is waiting on the server. */
  actionable: boolean;
  isRollBackToEmbedded: boolean;
}

export interface UpdateFetch {
  /** A new bundle was downloaded and will run after a reload / next cold start. */
  downloaded: boolean;
  isRollBackToEmbedded: boolean;
}

export interface UpdatesAdapter {
  /** expo-updates is linked, enabled, and this is not a development build: check/fetch/reload can work. */
  readonly canUpdate: boolean;
  /** Expo runtime version compiled into this binary (NOT the app version, NOT an update id). null when unknown. */
  runtimeVersion(): string | null;
  /** Native store version (versionName / CFBundleShortVersionString). null when unknown. */
  nativeAppVersion(): string | null;
  /** For diagnostics only. */
  describe(): { updateId: string | null; channel: string | null; isEmbeddedLaunch: boolean | null };
  check(): Promise<UpdateCheck>;
  fetch(): Promise<UpdateFetch>;
  reload(): Promise<void>;
}

type UpdatesModule = {
  isEnabled?: boolean;
  runtimeVersion?: string | null;
  channel?: string | null;
  updateId?: string | null;
  isEmbeddedLaunch?: boolean;
  checkForUpdateAsync(): Promise<{ isAvailable: boolean; isRollBackToEmbedded?: boolean }>;
  fetchUpdateAsync(): Promise<{ isNew: boolean; isRollBackToEmbedded?: boolean }>;
  reloadAsync(): Promise<void>;
};
type ApplicationModule = { nativeApplicationVersion?: string | null };

export interface NativeLoaders {
  updates(): UpdatesModule | null;
  application(): ApplicationModule | null;
  isDev: boolean;
}

function tryLoad<T>(load: () => T): T | null {
  try {
    return load() ?? null;
  } catch {
    return null;
  }
}

/** Metro needs static `require('literal')` calls; they are only EXECUTED inside the try/catch above. */
export const defaultLoaders: NativeLoaders = {
  updates: () => tryLoad(() => require('expo-updates') as UpdatesModule),
  application: () => tryLoad(() => require('expo-application') as ApplicationModule),
  isDev: typeof __DEV__ !== 'undefined' && __DEV__,
};

const str = (v: unknown): string | null => (typeof v === 'string' && v.trim() ? v.trim() : null);

export function createUpdatesAdapter(loaders: NativeLoaders = defaultLoaders): UpdatesAdapter {
  const mod = loaders.updates();
  const app = loaders.application();
  const canUpdate = !!mod && mod.isEnabled === true && !loaders.isDev;
  return {
    canUpdate,
    runtimeVersion: () => str(mod?.runtimeVersion),
    nativeAppVersion: () => str(app?.nativeApplicationVersion),
    describe: () => ({
      updateId: str(mod?.updateId),
      channel: str(mod?.channel),
      isEmbeddedLaunch: typeof mod?.isEmbeddedLaunch === 'boolean' ? mod.isEmbeddedLaunch : null,
    }),
    async check() {
      if (!canUpdate || !mod) return { actionable: false, isRollBackToEmbedded: false };
      const r = await mod.checkForUpdateAsync();
      const rollback = r.isRollBackToEmbedded === true;
      return { actionable: r.isAvailable === true || rollback, isRollBackToEmbedded: rollback };
    },
    async fetch() {
      if (!canUpdate || !mod) return { downloaded: false, isRollBackToEmbedded: false };
      const r = await mod.fetchUpdateAsync();
      const rollback = r.isRollBackToEmbedded === true;
      return { downloaded: r.isNew === true || rollback, isRollBackToEmbedded: rollback };
    },
    async reload() {
      if (!canUpdate || !mod) return;
      await mod.reloadAsync();
    },
  };
}
