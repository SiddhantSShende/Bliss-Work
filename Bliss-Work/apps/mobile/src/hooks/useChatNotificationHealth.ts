import { useEffect } from 'react';
import { Alert, AppState, Platform } from 'react-native';
import AsyncStorage from '@react-native-async-storage/async-storage';
import { useSession } from '@taskboard/app/store/session';
import { getChatNotificationStatus, openChatNotificationSettings } from '../chatnotif/chatNotificationNative';

const NOTICE_KEY = 'chat-headsup-notice-shown';

/**
 * Android lets the user turn a channel's pop-up banner off (or the whole channel), and nothing the
 * app does can override that. When the chat channel is switched off or demoted below "pop on
 * screen", say so ONCE per install with a way to the right system page — instead of leaving the
 * user wondering why messages arrive silently. (A fully denied notification permission is already
 * explained by usePushRegistration, so that case is left to it.)
 */
export function useChatNotificationHealth(): void {
  const authed = useSession((s) => s.status === 'authed');

  useEffect(() => {
    if (!authed || Platform.OS !== 'android') return;
    let alive = true;
    let asked = false;

    const check = async () => {
      if (asked) return;
      const status = await getChatNotificationStatus();
      if (!alive || !status || !status.notificationsEnabled || status.headsUp) return;
      try {
        if ((await AsyncStorage.getItem(NOTICE_KEY)) === '1') return;
        await AsyncStorage.setItem(NOTICE_KEY, '1');
      } catch {
        return;
      }
      asked = true;
      Alert.alert(
        'Message pop-ups are turned off',
        'Android is set not to show BlissWork chat messages as pop-up banners. You can change this in the notification settings for chat messages.',
        [{ text: 'Not now', style: 'cancel' }, { text: 'Open settings', onPress: openChatNotificationSettings }],
      );
    };

    void check();
    const sub = AppState.addEventListener('change', (state) => {
      if (state === 'active') void check();
    });
    return () => {
      alive = false;
      sub.remove();
    };
  }, [authed]);
}
