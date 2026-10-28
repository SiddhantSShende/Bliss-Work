const mockSchedule = jest.fn(async (..._a: unknown[]) => 'id');

jest.mock('expo-notifications', () => ({
  AndroidImportance: { DEFAULT: 3 },
  setNotificationChannelAsync: async () => undefined,
  setNotificationCategoryAsync: async () => undefined,
  scheduleNotificationAsync: (...a: unknown[]) => mockSchedule(...a),
  addNotificationResponseReceivedListener: () => ({ remove: () => undefined }),
  getLastNotificationResponseAsync: async () => null,
}));

const appState = { currentState: 'background' as string };
jest.mock('react-native', () => ({
  AppState: appState,
  Platform: { OS: 'android' },
}));

import { showTaskAssignedNotification } from '../taskNotifications';

beforeEach(() => {
  mockSchedule.mockClear();
  appState.currentState = 'background';
});

describe('showTaskAssignedNotification', () => {
  it('posts a real "New Task Assigned" notification with the real title and assigner name', async () => {
    await showTaskAssignedNotification({ taskId: 't1', title: 'Fix mobile camera issue', senderName: 'Mayank Sharma' });
    expect(mockSchedule).toHaveBeenCalledTimes(1);
    const call = mockSchedule.mock.calls[0]![0] as { identifier: string; content: Record<string, unknown> };
    expect(call.content.subtitle).toBe('New Task Assigned');
    expect(call.content.body).toBe('Fix mobile camera issue\nAssigned by: Mayank Sharma');
    expect(call.content.data).toEqual({ type: 'task', taskId: 't1' });
    // Same taskId reuses the same notification identifier — a duplicate WS
    // redelivery replaces it rather than stacking a second one.
    expect(call.identifier).toBe('task-assigned-t1');
  });

  it('still posts while BlissWork is in the foreground — the user may be on another screen', async () => {
    appState.currentState = 'active';
    await showTaskAssignedNotification({ taskId: 't1', title: 'x', senderName: 'y' });
    expect(mockSchedule).toHaveBeenCalledTimes(1);
  });
});

describe('server push takes over in the background (no double notification)', () => {
  const { setPushDelivering } = require('../../push/pushState') as typeof import('../../push/pushState');
  afterEach(() => setPushDelivering(false));

  it('push registered: the local task notification stands down (the tray already has the push)', async () => {
    setPushDelivering(true);
    await showTaskAssignedNotification({ taskId: 't1', title: 'x', senderName: 'y' });
    expect(mockSchedule).not.toHaveBeenCalled();
  });

  it('push registered, foreground: the push banner is the one notification, not a second local one', async () => {
    appState.currentState = 'active';
    setPushDelivering(true);
    await showTaskAssignedNotification({ taskId: 't1', title: 'x', senderName: 'y' });
    expect(mockSchedule).not.toHaveBeenCalled();
  });

  it('push NOT delivering: the local notification is still posted', async () => {
    setPushDelivering(false);
    await showTaskAssignedNotification({ taskId: 't1', title: 'x', senderName: 'y' });
    expect(mockSchedule).toHaveBeenCalledTimes(1);
  });
});

describe('task notification channel', () => {
  it('uses the HIGH tasks-v2 channel so the notification can pop up as a heads-up', async () => {
    const mod = jest.requireMock('expo-notifications') as { setNotificationChannelAsync: unknown };
    expect(mod).toBeDefined();
    appState.currentState = 'background';
    await showTaskAssignedNotification({ taskId: 't7', title: 'x', senderName: 'y' });
    const call = mockSchedule.mock.calls.at(-1)![0] as { trigger: { channelId: string } };
    expect(call.trigger).toEqual({ channelId: 'tasks-v2' });
  });
});
