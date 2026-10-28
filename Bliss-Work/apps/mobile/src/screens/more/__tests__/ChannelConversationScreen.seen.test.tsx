/**
 * The channel screen's read receipts, end to end on the client: the REAL screen with the real read tracker, seen
 * counts and Seen By sheet, against a fake API. Only things unrelated to receipts (navigation, calls, composer,
 * the other menus) are stubbed.
 */
import { AppState, FlatList } from 'react-native';
import { act, create, type ReactTestInstance } from 'react-test-renderer';
import { QueryClient, QueryClientProvider, notifyManager } from '@tanstack/react-query';
import { ChannelConversationScreen } from '../ChannelConversationScreen';

notifyManager.setScheduler((cb) => cb());

jest.mock('lucide-react-native', () => new Proxy({}, { get: () => () => null }));
// ESM-only native modules the screen pulls in indirectly; their behaviour is not under test.
jest.mock('expo-clipboard', () => ({ setStringAsync: jest.fn() }));
jest.mock('@react-native-async-storage/async-storage', () => ({ __esModule: true, default: { getItem: async () => null, setItem: async () => undefined, removeItem: async () => undefined } }));
jest.mock('../../../theme/ThemeProvider', () => {
  const colors = require('../../../theme/themes').paletteFor('dominant', 'dark');
  return { useThemeColors: () => colors };
});
let mockFocused = true;
jest.mock('@react-navigation/native', () => ({ useFocusEffect: () => undefined, useIsFocused: () => mockFocused }));
jest.mock('react-native-safe-area-context', () => ({ useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }) }));
jest.mock('@taskboard/app/store/session', () => ({ useSession: (sel: (s: unknown) => unknown) => sel({ user: { id: 'me', username: 'me', displayName: 'Me' } }) }));

const mockApi = {
  markChannelRead: jest.fn(),
  channelSeenCounts: jest.fn(),
  channelMessageSeenBy: jest.fn(),
  channelReadReceipts: jest.fn(),
};
jest.mock('@taskboard/app/lib/runtime', () => ({ useRuntime: () => ({ api: mockApi }) }));

type Msg = { id: string; channelId: string; seq: number; senderId: string; senderUsername: string; senderDisplayName: string; body: string; createdAt: string; deletedForAll?: boolean };
const mk = (id: string, seq: number, senderId: string, body: string, extra: Partial<Msg> = {}): Msg => ({ id, channelId: 'ch-1', seq, senderId, senderUsername: senderId, senderDisplayName: senderId === 'me' ? 'Me' : `Person ${senderId}`, body, createdAt: '2026-10-12T09:00:00.000Z', ...extra });
const U = (n: number) => `00000000-0000-4000-8000-${String(n).padStart(12, '0')}`;
let mockMessages: Msg[] = [];
jest.mock('../../../hooks/useChannels', () => ({
  useChannels: () => ({ data: [{ id: 'ch-1', myRole: 'member' }] }),
  useChannelMessages: () => ({ messages: mockMessages, isLoading: false, isError: false, error: null, refetch: jest.fn(), hasNextPage: false, fetchNextPage: jest.fn(), isFetchingNextPage: false, data: { pageParams: [undefined] } }),
  useChannelReactions: () => () => [],
  useSetChannelReaction: () => ({ mutate: jest.fn(), isPending: false }),
  useSendChannelMessage: () => ({ mutate: jest.fn(), mutateAsync: jest.fn(), isPending: false }),
  useDeleteChannelMessages: () => ({ mutate: jest.fn() }),
  useHideChannelMessage: () => ({ mutate: jest.fn() }),
  useSetChannelMessagePin: () => ({ mutate: jest.fn() }),
}));
jest.mock('../../../hooks/useMessages', () => ({ useForwardMessage: () => ({ mutateAsync: jest.fn() }) }));
jest.mock('../../../hooks/useMutedConversations', () => ({ useMutedConversations: () => ({ isMuted: () => false, toggle: jest.fn() }) }));
jest.mock('../../../hooks/useStarredMessages', () => ({
  isUnsentMessageId: (id: string) => id.startsWith('temp:'),
  useStarredIds: () => ({ isStarred: () => false }),
  useToggleStar: () => ({ toggle: jest.fn() }),
}));
jest.mock('@taskboard/app/lib/useAttachmentLinks', () => ({ useAttachmentLinks: () => ({ urlFor: () => undefined, isResolved: true }) }));
jest.mock('../../../hooks/useChatAttachments', () => ({
  useChatAttachments: () => ({ pending: [], phase: 'idle', submitting: false, hasPending: false, error: null, pickFiles: jest.fn(), pickMedia: jest.fn(), submit: jest.fn(), remove: jest.fn(), cancelUploads: jest.fn() }),
}));
jest.mock('../../../hooks/useAttachmentDownload', () => ({ useAttachmentDownload: () => jest.fn() }));
let mockAppActive = true;
jest.mock('../../../hooks/useAppActive', () => ({ useAppActive: () => mockAppActive }));
jest.mock('../../../hooks/useDirectory', () => ({ useDirectory: () => ({ all: [{ id: U(10), displayName: 'Priya Kapoor', avatarUrl: null }, { id: U(11), displayName: 'Rahul Mehta', avatarUrl: null }] }) }));
jest.mock('../../../calls/CallProvider', () => ({ useCalls: () => ({ startChannelCall: jest.fn(), openCallLink: () => false }) }));
jest.mock('../../../calls/messageNotifications', () => ({ setThreadFocused: jest.fn(), clearThreadFocused: jest.fn() }));
jest.mock('../../../security/screenSecurity', () => ({ protectThread: () => () => undefined }));
jest.mock('expo-linear-gradient', () => {
  const { View } = require('react-native');
  return { LinearGradient: ({ children }: { children: unknown }) => <View>{children}</View> };
});
jest.mock('../../../components/Modal', () => ({ Modal: ({ visible, children }: { visible: boolean; children: unknown }) => (visible ? <>{children}</> : null) }));
jest.mock('../../../components/ChatKeyboardAvoider', () => ({ ChatKeyboardAvoider: ({ children }: { children: unknown }) => <>{children}</> }));
jest.mock('../../../components/Composer', () => ({ Composer: () => null }));
jest.mock('../../../components/PendingAttachmentTray', () => ({ PendingAttachmentTray: () => null }));
jest.mock('../../../components/SearchInput', () => ({ SearchInput: () => null }));
jest.mock('../../../components/EmojiPickerModal', () => ({ EmojiPickerModal: () => null }));
jest.mock('../../chats/ChatHeaderMenu', () => ({ ChatHeaderMenu: () => null }));
jest.mock('../../chats/ChatMediaLinksModal', () => ({ ChatMediaLinksModal: () => null }));
jest.mock('../../chats/ForwardMessageSheet', () => ({ ForwardMessageSheet: () => null }));
jest.mock('../ChannelRowMenu', () => ({ ChannelRowMenu: () => null }));
let mockMenuProps: Record<string, unknown> | null = null;
jest.mock('../../../components/MessageContextMenu', () => ({ MessageContextMenu: (p: Record<string, unknown>) => { mockMenuProps = p; return null; } }));
const menuKeys = () => ((mockMenuProps?.actions as { key: string }[] | undefined) ?? []).map((a) => a.key);

const clients: QueryClient[] = [];
function render() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: Infinity } } });
  clients.push(qc);
  const route = { params: { channelId: 'ch-1', channelName: 'design' } } as never;
  const navigation = { goBack: jest.fn(), navigate: jest.fn() } as never;
  let r!: ReturnType<typeof create>;
  act(() => {
    r = create(
      <QueryClientProvider client={qc}>
        <ChannelConversationScreen route={route} navigation={navigation} />
      </QueryClientProvider>,
    );
  });
  return r;
}
const nameOf = (n: ReactTestInstance): string => {
  const t = n.type as unknown as { displayName?: string; name?: string; type?: { name?: string } } | string;
  return typeof t === 'string' ? t : (t.displayName ?? t.name ?? t.type?.name ?? '');
};
const texts = (r: ReturnType<typeof create>) => r.root.findAll((n) => (n.type as unknown) === 'Text').map((t) => [t.props.children].flat().join(''));
const indicators = (r: ReturnType<typeof create>) => r.root.findAll((n) => nameOf(n) === 'Pressable' && /^(Seen by|Sent\.|Sending)/.test(n.props.accessibilityLabel ?? ''));
const flush = () => act(async () => { for (let i = 0; i < 8; i++) await Promise.resolve(); });
const tick = (ms: number) => act(async () => { jest.advanceTimersByTime(ms); for (let i = 0; i < 8; i++) await Promise.resolve(); });
const viewable = (r: ReturnType<typeof create>, ...items: Msg[]) => {
  const list = r.root.findByType(FlatList);
  act(() => list.props.onViewableItemsChanged({ viewableItems: items.map((item) => ({ item, key: item.id, index: 0, isViewable: true })) }));
};

const M1 = U(1), M2 = U(2), M3 = U(3);
beforeEach(() => {
  jest.useFakeTimers();
  mockFocused = true;
  mockAppActive = true;
  mockMenuProps = null;
  mockMessages = [mk(M1, 1, 'u-other', 'hello team'), mk(M2, 2, 'me', 'my first message'), mk(M3, 3, 'me', 'my second message'), mk('temp:x', Number.MAX_SAFE_INTEGER, 'me', 'sending now')];
  Object.values(mockApi).forEach((f) => f.mockReset());
  mockApi.markChannelRead.mockResolvedValue(undefined);
  mockApi.channelSeenCounts.mockResolvedValue([{ messageId: M2, seenCount: 2, eligibleCount: 5 }, { messageId: M3, seenCount: 0, eligibleCount: 5 }]);
  mockApi.channelMessageSeenBy.mockImplementation(async (_c: string, _m: string, o: { status: 'seen' | 'unseen' }) =>
    o.status === 'seen'
      ? { messageId: M2, status: 'seen', seenCount: 2, eligibleCount: 5, hasMore: false, members: [{ userId: U(10), name: 'priya', readAt: '2026-10-12T09:05:00.000Z' }, { userId: U(11), name: 'rahul', readAt: '2026-10-12T09:06:00.000Z' }] }
      : { messageId: M2, status: 'unseen', seenCount: 2, eligibleCount: 5, hasMore: false, members: [{ userId: U(12), name: 'Sana Ali' }, { userId: U(13), name: 'Dev Patel' }, { userId: U(14), name: 'Mia Chen' }] },
  );
});
afterEach(() => {
  clients.splice(0).forEach((c) => c.clear());
  jest.useRealTimers();
});

describe('Seen by on my channel messages', () => {
  it('shows "Seen by N" from the server on my own messages — one batched request, none for other people\'s or unsent ones', async () => {
    const r = render();
    await flush();
    expect(mockApi.channelSeenCounts).toHaveBeenCalledTimes(1);
    expect(mockApi.channelSeenCounts).toHaveBeenCalledWith('ch-1', [M2, M3]); // mine and on the server; not M1, not temp:x
    expect(texts(r)).toContain('Seen by 2');
    const labels = indicators(r).map((n) => n.props.accessibilityLabel);
    expect(labels).toHaveLength(2); // M2 and M3 are tappable; the unsent message is a plain "Sending", M1 has none
    expect(labels.some((l) => /^Seen by 2/.test(l))).toBe(true);
    expect(labels.some((l) => /^Sent\./.test(l))).toBe(true); // M3: nobody has read it yet
    expect(texts(r).filter((t) => /Seen by/.test(t))).toEqual(['Seen by 2']);
  });

  it('hands the read indicator to my own messages only — never to another member\'s message', async () => {
    const r = render();
    await flush();
    const rows = r.root.findAll((n) => nameOf(n) === 'MessageRow');
    const rowOf = (id: string) => rows.find((n) => n.props.message.id === id)!;
    expect(rowOf(M1).props.receipt).toBeUndefined();
    expect(rowOf(M1).props.onOpenSeenBy).toBeUndefined();
    expect(rowOf(M2).props.receipt).toMatchObject({ state: 'seen', label: 'Seen by 2' });
    expect(typeof rowOf(M2).props.onOpenSeenBy).toBe('function');
    expect(rowOf('temp:x').props.receipt).toMatchObject({ state: 'sending' });
    expect(rowOf('temp:x').props.onOpenSeenBy).toBeUndefined();
  });

  it('never claims "seen" before the server has said so', async () => {
    mockApi.channelSeenCounts.mockReturnValue(new Promise(() => undefined)); // still loading
    const r = render();
    await flush();
    expect(texts(r).some((t) => /Seen by/.test(t))).toBe(false);
  });

  it('a failed count request shows no claim either', async () => {
    mockApi.channelSeenCounts.mockRejectedValue(new Error('Network request failed'));
    const r = render();
    await flush();
    expect(texts(r).some((t) => /Seen by/.test(t))).toBe(false);
  });

  it('refreshes while I am looking, so a new reader appears without reopening the channel', async () => {
    const r = render();
    await flush();
    expect(texts(r)).toContain('Seen by 2');
    mockApi.channelSeenCounts.mockResolvedValue([{ messageId: M2, seenCount: 4, eligibleCount: 5 }, { messageId: M3, seenCount: 0, eligibleCount: 5 }]);
    await tick(21_000);
    expect(mockApi.channelSeenCounts).toHaveBeenCalledTimes(2);
    expect(texts(r)).toContain('Seen by 4');
  });

  it('does not poll while the app is backgrounded or the screen is not focused', async () => {
    mockAppActive = false;
    render();
    await flush();
    const first = mockApi.channelSeenCounts.mock.calls.length;
    await tick(120_000);
    expect(mockApi.channelSeenCounts.mock.calls.length).toBe(first);
  });

  it('tapping the indicator opens the list with the real readers, and who has not seen it yet', async () => {
    const r = render();
    await flush();
    const seen = indicators(r).find((n) => /^Seen by 2/.test(n.props.accessibilityLabel))!;
    act(() => seen.props.onPress());
    await flush();
    expect(mockApi.channelMessageSeenBy).toHaveBeenCalledWith('ch-1', M2, expect.objectContaining({ status: 'seen' }));
    expect(mockApi.channelMessageSeenBy).toHaveBeenCalledWith('ch-1', M2, expect.objectContaining({ status: 'unseen' }));
    const t = texts(r);
    expect(t).toContain('Priya Kapoor');
    expect(t).toContain('Rahul Mehta');
    expect(t).toContain('Sana Ali');
    expect(t).toContain('Dev Patel');
    expect(t).toContain('Mia Chen');
    expect(t).toContain('Seen (2)');
    expect(t).toContain('Not Seen Yet (3)');
    expect(t).toContain('my first message'); // the message preview
    expect(t).toContain('design'); // the channel
    expect(t).not.toContain('Me'); // the sender is in neither list
  });

  it('offers "Seen by" in the message menu for my own sent message only', async () => {
    const r = render();
    await flush();
    const rows = r.root.findAll((n) => nameOf(n) === 'MessageRow');
    const rowOf = (id: string) => rows.find((n) => n.props.message.id === id)!;
    // The menu opens on a long press of a row; read what it would offer.
    act(() => rowOf(M2).props.onLongPress());
    expect(menuKeys()).toContain('seenBy');
    act(() => rowOf(M1).props.onLongPress());
    expect(menuKeys()).not.toContain('seenBy');
    // An unsent message opens no menu at all.
    act(() => (mockMenuProps?.onClose as () => void)());
    act(() => rowOf('temp:x').props.onLongPress());
    expect(mockMenuProps?.visible).toBe(false);
  });
});

describe('a message becomes read only when it is actually viewed', () => {
  it('opening the channel (or a notification landing here) records nothing by itself', async () => {
    render();
    await tick(60_000);
    expect(mockApi.markChannelRead).not.toHaveBeenCalled();
  });

  it('viewing messages records the highest real one, once, after the dwell — never the unsent message', async () => {
    const r = render();
    await flush();
    viewable(r, mockMessages[0]!, mockMessages[1]!, mockMessages[3]!);
    await tick(300);
    expect(mockApi.markChannelRead).not.toHaveBeenCalled();
    await tick(700);
    expect(mockApi.markChannelRead).toHaveBeenCalledTimes(1);
    expect(mockApi.markChannelRead).toHaveBeenCalledWith('ch-1', 2);
    await tick(30_000);
    expect(mockApi.markChannelRead).toHaveBeenCalledTimes(1); // no repeats
  });

  it('scrolling on records the new position only', async () => {
    const r = render();
    await flush();
    viewable(r, mockMessages[1]!);
    await tick(1000);
    viewable(r, mockMessages[2]!);
    await tick(1000);
    expect(mockApi.markChannelRead.mock.calls.map((c) => c[1])).toEqual([2, 3]);
  });

  it('records nothing while the app is in the background, then what is on screen when they return', async () => {
    mockAppActive = false;
    const r = render();
    await flush();
    viewable(r, mockMessages[2]!);
    await tick(10_000);
    expect(mockApi.markChannelRead).not.toHaveBeenCalled();
    mockAppActive = true;
    act(() => r.update(<QueryClientProvider client={clients[0]!}><ChannelConversationScreen route={{ params: { channelId: 'ch-1', channelName: 'design' } } as never} navigation={{ goBack: jest.fn(), navigate: jest.fn() } as never} /></QueryClientProvider>));
    await tick(1000);
    expect(mockApi.markChannelRead).toHaveBeenCalledWith('ch-1', 3);
  });

  it('records nothing when the screen is not the focused one', async () => {
    mockFocused = false;
    const r = render();
    await flush();
    viewable(r, mockMessages[2]!);
    await tick(10_000);
    expect(mockApi.markChannelRead).not.toHaveBeenCalled();
  });

  it('offline: a failed record is retried and the same position is never lost or duplicated', async () => {
    mockApi.markChannelRead.mockRejectedValueOnce(new Error('Network request failed')).mockResolvedValue(undefined);
    const r = render();
    await flush();
    viewable(r, mockMessages[2]!);
    await tick(1000);
    expect(mockApi.markChannelRead).toHaveBeenCalledTimes(1);
    await tick(16_000);
    expect(mockApi.markChannelRead).toHaveBeenCalledTimes(2);
    expect(mockApi.markChannelRead.mock.calls.map((c) => c[1])).toEqual([3, 3]);
    await tick(60_000);
    expect(mockApi.markChannelRead).toHaveBeenCalledTimes(2);
  });
});

void AppState;
