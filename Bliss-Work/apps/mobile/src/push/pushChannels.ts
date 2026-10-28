import { Platform } from 'react-native';
import * as Notifications from 'expo-notifications';

/**
 * Android notification channels a server push can target. FCM only NAMES a channel; it never
 * creates one, and a push for an id the device has not created lands on a silent default
 * channel. Creating them here, at sign-in rather than lazily on the first local notification,
 * is what makes the very first push after install ring correctly — including one that arrives
 * while the app is closed.
 *
 * `messages` and `tasks-v2` use exactly the settings their own modules use (messageNotifications.ts,
 * taskNotifications.ts): re-declaring a channel with the same id is a no-op for importance, so
 * the two definitions must not disagree. Backend IDs are covered by a test; legacy `general`
 * pushes deliberately fall through to the new HIGH default channel declared in the manifest.
 *
 * Heads-up popups: Android shows one only for importance HIGH or above, and only per CHANNEL.
 * Every server push is HIGH so Android can show its heads-up popup.
 *
 * `tasks-v2`: the original `tasks` channel was created DEFAULT, and Android never changes the
 * importance of an existing channel — nor does deleting and re-creating the same id (the system
 * restores the deleted channel's old settings). A new id is the only way to get a HIGH tasks
 * channel onto phones that already have the old one; the legacy channel is removed below so it
 * does not linger as a dead entry in the app's notification settings.
 */
export const LEGACY_TASKS_CHANNEL = 'tasks';
export const LEGACY_GENERAL_CHANNEL = 'general';

export const PUSH_CHANNELS = {
  messages: 'messages',
  tasks: 'tasks-v2',
  meetings: 'meetings',
  general: 'general-v2',
} as const;

let ready: Promise<void> | null = null;

/** Idempotent: one run per process, retried if it failed. */
export function ensurePushChannels(): Promise<void> {
  if (Platform.OS !== 'android') return Promise.resolve();
  if (!ready) {
    ready = create().catch((e) => {
      ready = null;
      throw e;
    });
  }
  return ready;
}

async function create(): Promise<void> {
  const { AndroidImportance } = Notifications;
  await Notifications.setNotificationChannelAsync(PUSH_CHANNELS.messages, {
    name: 'Messages',
    description: 'New chat and channel messages in BlissWork',
    importance: AndroidImportance.HIGH,
    sound: 'default',
    vibrationPattern: [0, 250],
  });
  await Notifications.setNotificationChannelAsync(PUSH_CHANNELS.tasks, {
    name: 'Tasks',
    description: 'Tasks assigned to you in BlissWork',
    importance: AndroidImportance.HIGH,
    sound: 'default',
    vibrationPattern: [0, 250],
  });
  await Notifications.deleteNotificationChannelAsync(LEGACY_TASKS_CHANNEL).catch(() => undefined);
  await Notifications.deleteNotificationChannelAsync(LEGACY_GENERAL_CHANNEL).catch(() => undefined);
  await Notifications.setNotificationChannelAsync(PUSH_CHANNELS.meetings, {
    name: 'Meetings',
    description: 'Meeting invitations and schedule changes',
    importance: AndroidImportance.HIGH,
    sound: 'default',
    vibrationPattern: [0, 250],
  });
  await Notifications.setNotificationChannelAsync(PUSH_CHANNELS.general, {
    name: 'BlissWork notifications',
    description: 'Other notifications in BlissWork',
    importance: AndroidImportance.HIGH,
    sound: 'default',
    vibrationPattern: [0, 250],
  });
}
