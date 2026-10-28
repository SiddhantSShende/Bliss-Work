const mockSetChannel = jest.fn((..._a: unknown[]): Promise<unknown> | undefined => undefined);
const mockSetCategory = jest.fn((..._a: unknown[]) => undefined);
const mockSetHandler = jest.fn((..._a: unknown[]) => undefined);
const mockSchedule = jest.fn(async (..._a: unknown[]) => 'id');

jest.mock('expo-notifications', () => ({
  AndroidImportance: { MAX: 5, DEFAULT: 3 },
  AndroidNotificationVisibility: { PUBLIC: 1 },
  AndroidAudioUsage: { NOTIFICATION_COMMUNICATION_REQUEST: 7 },
  AndroidAudioContentType: { SONIFICATION: 4 },
  setNotificationHandler: (...a: unknown[]) => mockSetHandler(...a),
  setNotificationChannelAsync: (...a: unknown[]) => mockSetChannel(...a),
  setNotificationCategoryAsync: (...a: unknown[]) => mockSetCategory(...a),
  scheduleNotificationAsync: (...a: unknown[]) => mockSchedule(...a),
  getPermissionsAsync: async () => ({ granted: true, canAskAgain: true }),
  dismissNotificationAsync: async () => undefined,
}));

jest.mock('react-native', () => ({
  AppState: { currentState: 'background' },
  Platform: { OS: 'android' },
}));

(globalThis as { __DEV__?: boolean }).__DEV__ = false;

const mockMuted = new Set<string>();
jest.mock('../../lib/mutedConversations', () => ({
  whenMutedReady: () => Promise.resolve(),
  isConversationMuted: (id: string) => mockMuted.has(id),
}));

import { initCallNotifications, showIncomingCallNotification } from '../notifications';

describe('incoming-call notifications', () => {
  it('waits for the channel before posting (no fallback to a silent default channel)', async () => {
    let release!: () => void;
    mockSetChannel.mockImplementationOnce(() => new Promise<void>((r) => (release = r)));
    const posted = showIncomingCallNotification({ callId: 'c1', name: 'Priya', media: 'audio', kind: 'direct' });
    await new Promise((r) => setImmediate(r));
    expect(mockSchedule).not.toHaveBeenCalled();
    release();
    await posted;
    expect(mockSchedule).toHaveBeenCalledTimes(1);
    const arg = mockSchedule.mock.calls[0]![0] as { trigger: { channelId: string }; content: { categoryIdentifier: string } };
    expect(arg.trigger).toEqual({ channelId: 'incoming-calls' });
    expect(arg.content.categoryIdentifier).toBe('incoming_call');
    expect(mockSetChannel.mock.calls.find((c) => c[0] === 'incoming-calls')![1]).toMatchObject({ importance: 5 });
  });

  it('sets up once for any number of callers', async () => {
    await Promise.all([initCallNotifications(), initCallNotifications()]);
    expect(mockSetHandler).toHaveBeenCalledTimes(1);
    expect(mockSetCategory).toHaveBeenCalledTimes(1);
  });
});

describe('a failed setup is retried, not remembered', () => {
  it('re-runs after a rejection', async () => {
    jest.resetModules();
    mockSetChannel.mockReset();
    mockSetChannel.mockRejectedValueOnce(new Error('boom')).mockResolvedValue(undefined);
    const mod = require('../notifications') as typeof import('../notifications');
    await expect(mod.initCallNotifications()).rejects.toThrow('boom');
    await expect(mod.initCallNotifications()).resolves.toBeUndefined();
  });
});

describe('foreground handler — server push while the app is open', () => {
  type Behavior = { shouldShowBanner: boolean; shouldShowList: boolean; shouldPlaySound: boolean };
  let handle: (n: unknown) => Promise<Behavior>;
  const asPush = (kind: string) => ({ request: { content: { data: { type: 'push', kind } } } });

  beforeAll(async () => {
    await initCallNotifications();
    handle = (mockSetHandler.mock.calls.at(-1)![0] as { handleNotification: typeof handle }).handleNotification;
  });
  const rn = require('react-native') as { AppState: { currentState: string } };
  beforeEach(() => {
    rn.AppState.currentState = 'active';
  });

  it('a chat/channel message push is NOT shown (the websocket path already announced it — no duplicate)', async () => {
    for (const kind of ['DM_MESSAGE', 'CHANNEL_MESSAGE']) {
      expect(await handle(asPush(kind))).toMatchObject({ shouldShowBanner: false, shouldShowList: false, shouldPlaySound: false });
    }
  });

  it('task, meeting and channel-add pushes ARE shown while the app is open (nothing else announces them)', async () => {
    for (const kind of ['TASK_ASSIGNED', 'TASK_COMPLETED', 'MEETING_INVITATION', 'MEETING_SCHEDULED', 'CHANNEL_ADDED']) {
      expect(await handle(asPush(kind))).toMatchObject({ shouldShowBanner: true, shouldShowList: true, shouldPlaySound: true });
    }
  });

  it('a channel rename push is shown while the app is open, unless that channel is muted on this device', async () => {
    const rename = (channelId: string) => ({ request: { content: { data: { type: 'push', kind: 'CHANNEL_RENAMED', channelId } } } });
    expect(await handle(rename('ch-1'))).toMatchObject({ shouldShowBanner: true, shouldShowList: true, shouldPlaySound: true });
    mockMuted.add('ch-2');
    expect(await handle(rename('ch-2'))).toMatchObject({ shouldShowBanner: false, shouldShowList: false, shouldPlaySound: false });
    mockMuted.clear();
  });

  it('the app\'s own local message/task notifications keep their existing behaviour', async () => {
    expect(await handle({ request: { content: { data: { type: 'message' } } } })).toMatchObject({ shouldShowBanner: true });
    expect(await handle({ request: { content: { data: { type: 'task' } } } })).toMatchObject({ shouldShowBanner: true });
  });
});
