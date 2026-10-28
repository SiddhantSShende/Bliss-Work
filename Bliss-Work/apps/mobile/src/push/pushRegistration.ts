/**
 * Registers this install's FCM token with the backend (POST /api/notifications/api/v1/devices).
 * Pure of React and of Expo: everything it touches is injected, so the permission, token and
 * registration rules are unit-tested without a device. The hook that wires it up is
 * hooks/usePushRegistration.ts.
 */

export const DEVICE_ID_KEY = 'push-device-id';
const PROMPTED_KEY = 'push-permission-prompted';

export interface PushStorage {
  get(key: string): Promise<string | null>;
  set(key: string, value: string): Promise<void>;
}

export interface PushDeps {
  getPermissions(): Promise<{ granted: boolean; canAskAgain: boolean }>;
  requestPermissions(): Promise<{ granted: boolean }>;
  /** The raw FCM registration token (not an Expo token — the backend talks to FCM directly). */
  getDeviceToken(): Promise<string>;
  storage: PushStorage;
  /** Resolves to the server's answer. `pushEnabled` is true only when the server can really send a push. */
  register(input: { deviceId: string; token: string; appVersion?: string }): Promise<{ pushEnabled?: boolean } | void>;
  appVersion?: string;
  log(message: string, extra?: Record<string, unknown>): void;
}

export type PushResult =
  /** `serverPush`: the server said it can send pushes. False when it said it cannot, or did not say (an older server). */
  | { status: 'registered'; deviceId: string; serverPush: boolean }
  | { status: 'denied'; canAskAgain: boolean }
  | { status: 'no-token'; reason: string }
  | { status: 'failed'; error: string };

/** A token is a credential; logs only ever carry its length and last few characters. */
export function maskToken(token: string): string {
  return `…${token.slice(-6)} (${token.length} chars)`;
}

function randomId(): string {
  const rand = () => Math.floor(Math.random() * 0x100000000).toString(16).padStart(8, '0');
  return `bw-${Date.now().toString(36)}-${rand()}${rand()}`;
}

/** One stable id per install: lets a rotated FCM token REPLACE this device's row server-side. */
export async function getOrCreateDeviceId(storage: PushStorage): Promise<string> {
  const existing = await storage.get(DEVICE_ID_KEY);
  if (existing && existing.length >= 8) return existing;
  const id = randomId();
  await storage.set(DEVICE_ID_KEY, id);
  return id;
}

/**
 * Permission → token → backend, in that order, stopping at the first thing that cannot work.
 * Never throws: a push problem must not be able to break sign-in or crash the app.
 *
 * Asking: the Android 13+ system dialog is requested at most once per install by us. If the user
 * dismissed it, we do not nag on every launch — they can enable notifications in system settings,
 * and the next foreground re-check picks that up.
 */
export async function syncPushRegistration(deps: PushDeps, opts: { token?: string } = {}): Promise<PushResult> {
  const { log } = deps;
  try {
    let perm = await deps.getPermissions();
    log('permission', { granted: perm.granted, canAskAgain: perm.canAskAgain });
    if (!perm.granted) {
      const alreadyPrompted = (await deps.storage.get(PROMPTED_KEY)) === '1';
      if (perm.canAskAgain && !alreadyPrompted) {
        await deps.storage.set(PROMPTED_KEY, '1');
        const asked = await deps.requestPermissions();
        log('permission requested', { granted: asked.granted });
        perm = { granted: asked.granted, canAskAgain: false };
      }
      if (!perm.granted) return { status: 'denied', canAskAgain: perm.canAskAgain };
    }

    let token = opts.token;
    if (!token) {
      try {
        token = await deps.getDeviceToken();
      } catch (e) {
        // Typically: the build has no google-services.json, so Firebase never initialised.
        const reason = e instanceof Error ? e.message : String(e);
        log('token unavailable', { reason });
        return { status: 'no-token', reason };
      }
    }
    if (!token) return { status: 'no-token', reason: 'empty token' };
    log('token obtained', { token: maskToken(token) });

    const deviceId = await getOrCreateDeviceId(deps.storage);
    const answer = await deps.register({ deviceId, token, appVersion: deps.appVersion });
    const serverPush = !!answer && answer.pushEnabled === true;
    log('registered with backend', { token: maskToken(token), serverPush });
    return { status: 'registered', deviceId, serverPush };
  } catch (e) {
    const error = e instanceof Error ? e.message : String(e);
    log('registration failed', { error });
    return { status: 'failed', error };
  }
}

/** Sign-out: stop the backend pushing to this install. Best-effort and bounded. */
export async function unregisterPush(
  deps: Pick<PushDeps, 'storage' | 'log'> & { unregister(input: { deviceId: string }): Promise<void> },
): Promise<void> {
  try {
    const deviceId = await deps.storage.get(DEVICE_ID_KEY);
    if (!deviceId) return;
    await deps.unregister({ deviceId });
    deps.log('unregistered from backend');
  } catch (e) {
    deps.log('unregister failed', { error: e instanceof Error ? e.message : String(e) });
  }
}
