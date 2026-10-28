import type { ApiClient } from '@taskboard/shared';
import { useSession } from '@taskboard/app/store/session';
import AsyncStorage from '@react-native-async-storage/async-storage';
import * as Notifications from 'expo-notifications';
import { unregisterPush } from '../push/pushRegistration';
import { setPushDelivering } from '../push/pushState';
import { clearRefreshTokenEverywhere, getRefreshToken } from './authCookie';

/**
 * Full sign-out: revoke the refresh token family server-side, then clear
 * every local trace of it, then clear the in-memory session.
 *
 * `getRefreshToken()` is the same mirror-first accessor the /auth/refresh
 * body-token path uses (see AppProviders.tsx) — /auth/logout accepts that
 * same body token now, so the raw value goes straight into the request
 * instead of round-tripping through the native cookie jar first.
 */
export async function signOut(api: ApiClient): Promise<void> {
  // Stop the backend pushing to this phone BEFORE the session goes: the call needs the access
  // token, and a signed-out phone must not keep receiving the previous user's notifications.
  // Best-effort and bounded — a slow network must never hold the sign-out hostage.
  setPushDelivering(false);
  await Promise.race([
    unregisterPush({
      storage: { get: (k) => AsyncStorage.getItem(k), set: (k, v) => AsyncStorage.setItem(k, v) },
      unregister: (input) => api.unregisterDevice(input),
      log: (m) => console.log('[push]', m),
    }),
    new Promise<void>((resolve) => setTimeout(resolve, 4000)),
  ]);
  // Drop the FCM token itself: even if the backend row were somehow left behind, this phone's old
  // token can no longer receive anything, and the next sign-in is issued a fresh one.
  void Notifications.unregisterForNotificationsAsync().catch(() => undefined);

  const token = await getRefreshToken();
  try {
    await api.logout(token ?? undefined);
  } catch {
    // Best-effort: a network failure here must not strand the user in a
    // signed-in-looking UI. The local session is cleared regardless below.
  }
  await clearRefreshTokenEverywhere();
  useSession.getState().clear();
}
