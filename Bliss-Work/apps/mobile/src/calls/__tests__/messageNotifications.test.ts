const mockSchedule = jest.fn(async (..._a: unknown[]) => 'id');

jest.mock('expo-notifications', () => ({
  AndroidImportance: { HIGH: 4 },
  setNotificationChannelAsync: async () => undefined,
  setNotificationCategoryAsync: async () => undefined,
  scheduleNotificationAsync: (...a: unknown[]) => mockSchedule(...a),
  addNotificationResponseReceivedListener: () => ({ remove: () => undefined }),
  getLastNotificationResponseAsync: async () => null,
}));

jest.mock('@react-native-async-storage/async-storage', () => {
  const store = new Map<string, string>();
  return {
    __esModule: true,
    default: {
      getItem: async (k: string) => store.get(k) ?? null,
      setItem: async (k: string, v: string) => void store.set(k, v),
    },
  };
});

const mockNativePost = jest.fn(async (..._a: unknown[]): Promise<boolean | null> => null);
const mockNativeCancel = jest.fn();
jest.mock('../../chatnotif/chatNotificationNative', () => ({
  nativePostChatNotification: (...a: unknown[]) => mockNativePost(...a),
  nativeCancelChatNotification: (...a: unknown[]) => mockNativeCancel(...a),
  onNativeChatTap: () => () => undefined,
}));

const appState = { currentState: 'active' as string };
jest.mock('react-native', () => ({
  AppState: appState,
  Platform: { OS: 'android' },
}));

import { encodeMedia, type MediaItem } from '@taskboard/app/chatEnvelope';
import { __resetMutedForTests, toggleConversationMuted } from '../../lib/mutedConversations';
import {
  clearThreadFocused,
  setThreadFocused,
  showMessageNotification,
  type IncomingMessage,
} from '../messageNotifications';

const chatMsg: IncomingMessage = {
  ref: { kind: 'chat', id: 'c1' },
  senderName: 'Priya Singh',
  body: 'Can you share the Figma link?',
  nav: { kind: 'chat', conversationId: 'c1', peerId: 'u2', peerName: 'Priya Singh' },
};

beforeEach(() => {
  __resetMutedForTests();
  mockSchedule.mockClear();
  mockNativePost.mockClear();
  mockNativeCancel.mockClear();
  mockNativePost.mockResolvedValue(null);
  appState.currentState = 'active';
});

describe('showMessageNotification', () => {
  it('posts a notification with the real sender name and message text — never hardcoded', async () => {
    await showMessageNotification(chatMsg);
    expect(mockSchedule).toHaveBeenCalledTimes(1);
    const content = (mockSchedule.mock.calls[0]![0] as { content: Record<string, unknown> }).content;
    expect(content.title).toBe('BlissWork');
    expect(content.body).toBe('Priya Singh: Can you share the Figma link?');
    expect(content.data).toEqual({ type: 'message', nav: chatMsg.nav });
  });

  it('a channel message is prefixed with "#channelName"', async () => {
    await showMessageNotification({
      ref: { kind: 'channel', id: 'ch1' },
      senderName: 'Mayank Sharma',
      body: 'Build is ready.',
      channelName: 'development',
      nav: { kind: 'channel', channelId: 'ch1', channelName: 'development' },
    });
    const content = (mockSchedule.mock.calls[0]![0] as { content: Record<string, unknown> }).content;
    expect(content.subtitle).toBe('#development');
    expect(content.body).toBe('Mayank Sharma: Build is ready.');
  });

  it('an image message never shows the raw encoded body (readable prefix + JSON) — real "Image sent" preview instead', async () => {
    const image: MediaItem = { id: 'a1', name: 'sunset.jpg', size: 204_800, mime: 'image/jpeg' };
    const body = encodeMedia([image]);
    expect(body).toContain('{'); // sanity: this really is the raw encoded envelope, not plain text
    await showMessageNotification({ ...chatMsg, body });
    const content = (mockSchedule.mock.calls[0]![0] as { content: Record<string, unknown> }).content;
    expect(content.body).toBe('Priya Singh: Image sent');
    expect(content.body).not.toContain('{');
    expect(content.body).not.toContain('"mime"');
  });

  it('a file message reads "File sent", never the raw JSON', async () => {
    const file: MediaItem = { id: 'a2', name: 'report.pdf', size: 51_200, mime: 'application/pdf' };
    await showMessageNotification({ ...chatMsg, body: encodeMedia([file]) });
    const content = (mockSchedule.mock.calls[0]![0] as { content: Record<string, unknown> }).content;
    expect(content.body).toBe('Priya Singh: File sent');
  });

  it('says nothing while the user is already looking at that exact conversation', async () => {
    setThreadFocused({ kind: 'chat', id: 'c1' });
    try {
      await showMessageNotification(chatMsg);
      expect(mockSchedule).not.toHaveBeenCalled();
    } finally {
      clearThreadFocused({ kind: 'chat', id: 'c1' });
    }
  });

  it('still notifies for that conversation while the user is on a different screen', async () => {
    setThreadFocused({ kind: 'chat', id: 'SOME-OTHER-CONVERSATION' });
    try {
      await showMessageNotification(chatMsg);
      expect(mockSchedule).toHaveBeenCalledTimes(1);
    } finally {
      clearThreadFocused({ kind: 'chat', id: 'SOME-OTHER-CONVERSATION' });
    }
  });

  it('still notifies for the focused screen once the app is backgrounded', async () => {
    setThreadFocused({ kind: 'chat', id: 'c1' });
    appState.currentState = 'background';
    try {
      await showMessageNotification(chatMsg);
      expect(mockSchedule).toHaveBeenCalledTimes(1);
    } finally {
      clearThreadFocused({ kind: 'chat', id: 'c1' });
    }
  });
});

describe('server push takes over in the background (no double notification)', () => {
  const { setPushDelivering } = require('../../push/pushState') as typeof import('../../push/pushState');
  afterEach(() => setPushDelivering(false));

  it('backgrounded + push registered: the local notification stands down (the tray already has the push)', async () => {
    appState.currentState = 'background';
    setPushDelivering(true);
    await showMessageNotification(chatMsg);
    expect(mockSchedule).not.toHaveBeenCalled();
  });

  it('backgrounded but push NOT delivering (no permission / no Firebase file): the local one is still the only notice', async () => {
    appState.currentState = 'background';
    setPushDelivering(false);
    await showMessageNotification(chatMsg);
    expect(mockSchedule).toHaveBeenCalledTimes(1);
  });

  it('foreground + push registered: unchanged — the app shows its own (the push is hidden in the foreground handler)', async () => {
    appState.currentState = 'active';
    setPushDelivering(true);
    await showMessageNotification(chatMsg);
    expect(mockSchedule).toHaveBeenCalledTimes(1);
  });
});

describe('Android native chat notification (MessagingStyle, inline reply)', () => {
  it('hands the real sender, id and preview to the native module and posts nothing through expo', async () => {
    mockNativePost.mockResolvedValue(true);
    await showMessageNotification({ ...chatMsg, messageId: 'm1', seq: 7, senderId: 'u2' });
    expect(mockSchedule).not.toHaveBeenCalled();
    expect(mockNativePost).toHaveBeenCalledWith({
      kind: 'chat',
      threadId: 'c1',
      messageId: 'm1',
      seq: 7,
      senderId: 'u2',
      senderName: 'Priya Singh',
      text: 'Can you share the Figma link?',
      peerId: 'u2',
      peerName: 'Priya Singh',
    });
  });

  it('a channel message carries the channel id and name for the group title and the reply/read calls', async () => {
    mockNativePost.mockResolvedValue(true);
    await showMessageNotification({
      ref: { kind: 'channel', id: 'ch1' },
      senderName: 'Mayank Sharma',
      senderId: 'u9',
      body: 'Build is ready.',
      messageId: 'm2',
      seq: 3,
      channelName: 'development',
      nav: { kind: 'channel', channelId: 'ch1', channelName: 'development' },
    });
    expect(mockNativePost).toHaveBeenCalledWith(
      expect.objectContaining({ kind: 'channel', threadId: 'ch1', channelName: 'development', senderName: 'Mayank Sharma', text: 'Build is ready.', seq: 3, messageId: 'm2' }),
    );
  });

  it('an image message never reaches the notification as raw envelope JSON', async () => {
    mockNativePost.mockResolvedValue(true);
    const image: MediaItem = { id: 'a1', name: 'sunset.jpg', size: 204_800, mime: 'image/jpeg' };
    await showMessageNotification({ ...chatMsg, body: encodeMedia([image]) });
    const arg = mockNativePost.mock.calls[0]![0] as { text: string };
    expect(arg.text).toBe('Image sent');
  });

  it('a native "not posted" (duplicate / notifications off) does NOT fall back to a second expo notification', async () => {
    mockNativePost.mockResolvedValue(false);
    await showMessageNotification(chatMsg);
    expect(mockSchedule).not.toHaveBeenCalled();
  });

  it('still honours "already looking at it" and "server push is delivering" before touching native', async () => {
    setThreadFocused({ kind: 'chat', id: 'c1' });
    await showMessageNotification(chatMsg);
    clearThreadFocused({ kind: 'chat', id: 'c1' });
    expect(mockNativePost).not.toHaveBeenCalled();
  });

  it('opening a conversation clears its notification from the tray', () => {
    setThreadFocused({ kind: 'chat', id: 'c1' });
    clearThreadFocused({ kind: 'chat', id: 'c1' });
    expect(mockNativeCancel).toHaveBeenCalledWith('chat', 'c1');
  });
});

describe('"Mute notifications" on a chat or channel', () => {
  it('a muted conversation raises no notification at all (native or expo)', async () => {
    mockNativePost.mockResolvedValue(true);
    toggleConversationMuted('c1');
    await showMessageNotification(chatMsg);
    expect(mockNativePost).not.toHaveBeenCalled();
    expect(mockSchedule).not.toHaveBeenCalled();
  });

  it('muting one conversation does not silence another', async () => {
    mockNativePost.mockResolvedValue(true);
    toggleConversationMuted('some-other-conversation');
    await showMessageNotification(chatMsg);
    expect(mockNativePost).toHaveBeenCalledTimes(1);
  });

  it('unmuting restores notifications', async () => {
    mockNativePost.mockResolvedValue(true);
    toggleConversationMuted('c1');
    toggleConversationMuted('c1');
    await showMessageNotification(chatMsg);
    expect(mockNativePost).toHaveBeenCalledTimes(1);
  });
});
