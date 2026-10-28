import { useEffect } from 'react';
import { Alert, AppState, Linking, Platform } from 'react-native';
import * as Notifications from 'expo-notifications';
import Constants from 'expo-constants';
import AsyncStorage from '@react-native-async-storage/async-storage';
import { useRuntime } from '@taskboard/app/lib/runtime';
import { useSession } from '@taskboard/app/store/session';
import { ensurePushChannels } from '../push/pushChannels';
import { setPushDelivering } from '../push/pushState';
import { syncPushRegistration, type PushDeps, type PushResult } from '../push/pushRegistration';

/** Gaps between retries after a failed registration (offline at launch, backend restarting, ...). */
const RETRY_MS = [5_000, 20_000, 60_000];

const DENIED_NOTICE_KEY = 'push-denied-notice-shown';

/** Without the Android 13+ permission the phone shows no BlissWork notification at all, and the
 *  system dialog cannot be re-opened after a refusal. Say so once per install, with a way to the
 *  settings page; later launches stay quiet (the foreground re-check still picks up a grant). */
async function explainDeniedOnce(): Promise<void> {
  try {
    if ((await AsyncStorage.getItem(DENIED_NOTICE_KEY)) === '1') return;
    await AsyncStorage.setItem(DENIED_NOTICE_KEY, '1');
  } catch {
    return;
  }
  Alert.alert(
    'Notifications are turned off',
    'Turn on notifications for BlissWork to get message, task and meeting alerts as pop-ups on your phone.',
    [{ text: 'Not now', style: 'cancel' }, { text: 'Open Settings', onPress: () => void Linking.openSettings() }],
  );
}

const log: PushDeps['log'] = (message, extra) => {
  // Logcat: `adb logcat -s ReactNativeJS:V | grep "\[push\]"`. Never carries a full token.
  console.log('[push]', message, extra ? JSON.stringify(extra) : '');
};

/**
 * Real server push for the signed-in user (Android, via FCM):
 *  - creates the notification channels pushes target,
 *  - asks for notification permission once (Android 13+),
 *  - gets this install's FCM token and registers it with the backend (re-registering whenever
 *    FCM rotates it, and when the app returns to the foreground after a failure or a permission
 *    change),
 *  - tells the local-notification code that push is delivering, so a message is not announced
 *    twice (see push/pushState.ts).
 * Signing out unregisters (services/auth.ts). Tap routing lives in useWsBridge.
 */
export function usePushRegistration() {
  const { api } = useRuntime();
  const authed = useSession((s) => s.status === 'authed');

  useEffect(() => {
    if (!authed || Platform.OS !== 'android') return;

    let alive = true;
    let attempt = 0;
    let retryTimer: ReturnType<typeof setTimeout> | undefined;
    let registered = false;
    let delivering = false;

    const deps: PushDeps = {
      getPermissions: async () => {
        const p = await Notifications.getPermissionsAsync();
        return { granted: p.granted, canAskAgain: p.canAskAgain };
      },
      requestPermissions: async () => ({ granted: (await Notifications.requestPermissionsAsync()).granted }),
      getDeviceToken: async () => String((await Notifications.getDevicePushTokenAsync()).data),
      storage: { get: (k) => AsyncStorage.getItem(k), set: (k, v) => AsyncStorage.setItem(k, v) },
      register: (input) => api.registerDevice({ ...input, platform: 'android' }),
      appVersion: Constants.expoConfig?.version,
      log,
    };

    const apply = (result: PushResult) => {
      if (!alive) return;
      registered = result.status === 'registered';
      // A registered token is not a delivering push: the server must also be able to send one (FCM key
      // configured). Otherwise the app keeps announcing messages itself while backgrounded — standing
      // down for a push that never comes would mean no notification at all.
      delivering = result.status === 'registered' && result.serverPush;
      if (registered && !delivering) log('server cannot send pushes; local notifications stay on');
      setPushDelivering(delivering);
      if (result.status === 'failed' && attempt < RETRY_MS.length) {
        retryTimer = setTimeout(() => void run(), RETRY_MS[attempt++]);
      }
      if (registered) attempt = 0;
      if (result.status === 'denied') void explainDeniedOnce();
    };

    const run = async (token?: string) => {
      try {
        await ensurePushChannels();
      } catch (e) {
        log('channel setup failed', { error: e instanceof Error ? e.message : String(e) });
      }
      apply(await syncPushRegistration(deps, { token }));
    };

    void run();

    // FCM rotates a token now and then (reinstall, restore, cleared data); the backend must follow.
    const tokenSub = Notifications.addPushTokenListener(({ data }) => void run(String(data)));
    // Back from the foreground: pick up a permission granted in system settings, or retry a failure.
    const appSub = AppState.addEventListener('change', (state) => {
      if (state === 'active' && !delivering) {
        attempt = 0;
        void run();
      }
    });

    return () => {
      alive = false;
      if (retryTimer) clearTimeout(retryTimer);
      tokenSub.remove();
      appSub.remove();
      setPushDelivering(false);
    };
  }, [authed, api]);
}
