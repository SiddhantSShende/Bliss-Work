import * as fs from 'fs';
import * as path from 'path';

const mockSetChannel = jest.fn(async (..._a: unknown[]) => undefined);
const mockDeleteChannel = jest.fn(async (..._a: unknown[]) => undefined);

jest.mock('expo-notifications', () => ({
  AndroidImportance: { MIN: 1, LOW: 2, DEFAULT: 3, HIGH: 4, MAX: 5 },
  setNotificationChannelAsync: (...a: unknown[]) => mockSetChannel(...a),
  deleteNotificationChannelAsync: (...a: unknown[]) => mockDeleteChannel(...a),
}));
jest.mock('react-native', () => ({ Platform: { OS: 'android' } }));

import { ensurePushChannels, LEGACY_GENERAL_CHANNEL, LEGACY_TASKS_CHANNEL, PUSH_CHANNELS } from '../pushChannels';

const HIGH = 4;
const importanceOf = (id: string) => (mockSetChannel.mock.calls.find((c) => c[0] === id)![1] as { importance: number }).importance;

describe('push notification channels — heads-up popups', () => {
  beforeAll(async () => {
    await ensurePushChannels();
  });

  it('every push channel is HIGH, the importance Android needs for a heads-up popup', () => {
    expect(importanceOf(PUSH_CHANNELS.messages)).toBe(HIGH);
    expect(importanceOf(PUSH_CHANNELS.tasks)).toBe(HIGH);
    expect(importanceOf(PUSH_CHANNELS.meetings)).toBe(HIGH);
    expect(importanceOf(PUSH_CHANNELS.general)).toBe(HIGH);
  });

  it('no popup-worthy channel is ever LOW or MIN', () => {
    for (const id of Object.values(PUSH_CHANNELS)) {
      expect(importanceOf(id)).toBeGreaterThanOrEqual(HIGH);
    }
  });

  it('tasks moved to a NEW channel id: Android never changes an existing channel, and recreating the same id restores its old settings', () => {
    expect(PUSH_CHANNELS.tasks).not.toBe(LEGACY_TASKS_CHANNEL);
    expect(PUSH_CHANNELS.tasks).toBe('tasks-v2');
  });

  it('removes the legacy DEFAULT tasks channel so it does not linger in the system settings', () => {
    expect(mockDeleteChannel).toHaveBeenCalledWith(LEGACY_TASKS_CHANNEL);
  });

  it('uses a new general channel id so existing DEFAULT channel settings cannot suppress popups', () => {
    expect(PUSH_CHANNELS.general).not.toBe(LEGACY_GENERAL_CHANNEL);
    expect(PUSH_CHANNELS.general).toBe('general-v2');
    expect(mockDeleteChannel).toHaveBeenCalledWith(LEGACY_GENERAL_CHANNEL);
  });

  it('every channel has sound and vibration enabled', () => {
    for (const id of Object.values(PUSH_CHANNELS)) {
      const channel = mockSetChannel.mock.calls.find((c) => c[0] === id)![1] as { sound: string; vibrationPattern: number[] };
      expect(channel.sound).toBe('default');
      expect(channel.vibrationPattern).toEqual([0, 250]);
    }
  });
});

describe('FCM channel compatibility', () => {
  // The backend names the same channel ids the app creates. The manifest default stays as the
  // fallback for a push that names an id this install has not created.
  const goFile = path.resolve(__dirname, '../../../../../services/notification-svc/internal/push/message.go');
  const maybe = fs.existsSync(goFile) ? it : it.skip;

  maybe('backend channel IDs match the app channels and the manifest fallback is the HIGH general channel', () => {
    const src = fs.readFileSync(goFile, 'utf8');
    const backend = Object.fromEntries([...src.matchAll(/(Channel\w+)\s*=\s*"([^"]+)"/g)].map((m) => [m[1], m[2]]));
    expect(backend).toMatchObject({
      ChannelMessages: PUSH_CHANNELS.messages,
      ChannelTasks: PUSH_CHANNELS.tasks,
      ChannelMeetings: PUSH_CHANNELS.meetings,
      ChannelGeneral: PUSH_CHANNELS.general,
    });
    const manifestPath = path.resolve(__dirname, '../../../android/app/src/main/AndroidManifest.xml');
    const manifest = fs.readFileSync(manifestPath, 'utf8');
    expect(manifest).toMatch(/default_notification_channel_id" android:value="general-v2"/);
  });
});
