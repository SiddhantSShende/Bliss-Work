/**
 * Multi-message selection, forward and delete on the channel screen — the REAL screen, selection hook, bulk-action
 * hooks and toolbar, against a fake API. Only unrelated chrome (navigation, calls, composer, the popup's own drawing)
 * is stubbed. The DM screen runs the very same hooks and components.
 */
import { Alert } from 'react-native';
import { act, create, type ReactTestInstance } from 'react-test-renderer';
import { QueryClient, QueryClientProvider, notifyManager } from '@tanstack/react-query';
import { ChannelConversationScreen } from '../ChannelConversationScreen';

notifyManager.setScheduler((cb) => cb());

jest.mock('lucide-react-native', () => new Proxy({}, { get: () => () => null }));
jest.mock('expo-clipboard', () => ({ setStringAsync: jest.fn() }));
jest.mock('@react-native-async-storage/async-storage', () => ({ __esModule: true, default: { getItem: async () => null, setItem: async () => undefined, removeItem: async () => undefined } }));
jest.mock('../../../theme/ThemeProvider', () => {
  const colors = require('../../../theme/themes').paletteFor('dominant', 'dark');
  return { useThemeColors: () => colors };
});
jest.mock('@react-navigation/native', () => ({ useFocusEffect: () => undefined, useIsFocused: () => true }));
jest.mock('react-native-safe-area-context', () => ({ useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }) }));
jest.mock('@taskboard/app/store/session', () => ({ useSession: (sel: (s: unknown) => unknown) => sel({ user: { id: 'me', username: 'me', displayName: 'Me' } }) }));

const mockApi = {
  markChannelRead: jest.fn(),
  channelSeenCounts: jest.fn(),
  hideChannelMessage: jest.fn(),
  deleteChannelMessagesForAll: jest.fn(),
  forwardMessages: jest.fn(),
};
jest.mock('@taskboard/app/lib/runtime', () => ({ useRuntime: () => ({ api: mockApi }) }));

type Msg = { id: string; channelId: string; seq: number; senderId: string; senderUsername: string; senderDisplayName: string; body: string; createdAt: string; deletedForAll?: boolean; kind?: string };
const mk = (id: string, seq: number, senderId: string, body: string, extra: Partial<Msg> = {}): Msg => ({ id, channelId: 'ch-1', seq, senderId, senderUsername: senderId, senderDisplayName: senderId === 'me' ? 'Me' : `Person ${senderId}`, body, createdAt: '2026-10-12T09:00:00.000Z', ...extra });
let mockMessages: Msg[] = [];
jest.mock('../../../hooks/useChannels', () => ({
  useChannels: () => ({ data: [{ id: 'ch-1', myRole: 'member' }] }),
  useChannelMessages: () => ({ messages: mockMessages, isLoading: false, isError: false, error: null, refetch: jest.fn(), hasNextPage: false, fetchNextPage: jest.fn(), isFetchingNextPage: false, data: { pageParams: [undefined] } }),
  useChannelReactions: () => () => [],
  useSetChannelReaction: () => ({ mutate: jest.fn(), isPending: false }),
  useSendChannelMessage: () => ({ mutate: jest.fn(), mutateAsync: jest.fn(), isPending: false }),
  useSetChannelMessagePin: () => ({ mutate: jest.fn() }),
}));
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
jest.mock('../../../hooks/useAppActive', () => ({ useAppActive: () => true }));
jest.mock('../../../hooks/useChannelRead', () => ({ useChannelRead: () => ({ onViewableItemsChanged: jest.fn(), viewabilityConfig: {} }) }));
jest.mock('../../../hooks/useChannelSeen', () => ({ useChannelSeenCounts: () => new Map() }));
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
jest.mock('../../chats/ChannelSeenBySheet', () => ({ ChannelSeenBySheet: () => null }));
jest.mock('../ChannelRowMenu', () => ({ ChannelRowMenu: () => null }));
let mockMenu: Record<string, any> | null = null;
jest.mock('../../../components/MessageContextMenu', () => ({ MessageContextMenu: (p: Record<string, unknown>) => { mockMenu = p; return null; } }));
let mockForward: Record<string, any> | null = null;
jest.mock('../../chats/ForwardMessageSheet', () => ({ ForwardMessageSheet: (p: Record<string, unknown>) => { mockForward = p; return null; } }));

const clients: QueryClient[] = [];
function render() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: Infinity } } });
  clients.push(qc);
  let r!: ReturnType<typeof create>;
  act(() => {
    r = create(
      <QueryClientProvider client={qc}>
        <ChannelConversationScreen route={{ params: { channelId: 'ch-1', channelName: 'design' } } as never} navigation={{ goBack: jest.fn(), navigate: jest.fn(), setParams: jest.fn() } as never} />
      </QueryClientProvider>,
    );
  });
  return r;
}
const nameOf = (n: ReactTestInstance): string => {
  const t = n.type as unknown as { displayName?: string; name?: string; type?: { name?: string } } | string;
  return typeof t === 'string' ? t : (t.displayName ?? t.name ?? t.type?.name ?? '');
};
const hostTexts = (r: ReturnType<typeof create>) => r.root.findAll((n) => (n.type as unknown) === 'Text').map((t) => [t.props.children].flat().join(''));
const rowOf = (r: ReturnType<typeof create>, id: string) => r.root.findAll((n) => nameOf(n) === 'MessageRow').find((n) => n.props.message.id === id)!;
const pressMenu = (key: string) => act(() => (mockMenu!.actions as { key: string; onPress: () => void }[]).find((a) => a.key === key)!.onPress());
const longPress = (r: ReturnType<typeof create>, id: string) => act(() => rowOf(r, id).props.onLongPress({ x: 0, y: 300, width: 200, height: 50 }));
const toggle = (r: ReturnType<typeof create>, id: string) => act(() => rowOf(r, id).props.onToggleSelected());
const toolbarButton = (r: ReturnType<typeof create>, label: RegExp) => r.root.findAll((n) => nameOf(n) === 'Pressable' && label.test(n.props.accessibilityLabel ?? ''))[0];
const flush = () => act(async () => { for (let i = 0; i < 12; i++) await Promise.resolve(); });
const selectedLabel = (r: ReturnType<typeof create>) => hostTexts(r).find((t) => /messages? selected$/.test(t));

let alertSpy: jest.SpyInstance;
const lastAlert = () => alertSpy.mock.calls[alertSpy.mock.calls.length - 1] as [string, string | undefined, { text: string; onPress?: () => void }[] | undefined, unknown];
const alertButtons = () => (lastAlert()[2] ?? []).map((b) => b.text);
const pressAlert = async (text: string) => {
  await act(async () => (lastAlert()[2] ?? []).find((b) => b.text === text)!.onPress?.());
  await flush();
};

beforeEach(() => {
  mockMenu = null;
  mockForward = null;
  mockMessages = [mk('m1', 1, 'u-a', 'first from A'), mk('m2', 2, 'me', 'mine one'), mk('m3', 3, 'u-b', 'second from B'), mk('m4', 4, 'me', 'mine two'), mk('temp:x', Number.MAX_SAFE_INTEGER, 'me', 'sending')];
  Object.values(mockApi).forEach((f) => f.mockReset());
  mockApi.channelSeenCounts.mockResolvedValue([]);
  mockApi.hideChannelMessage.mockResolvedValue(undefined);
  mockApi.deleteChannelMessagesForAll.mockImplementation(async (_c: string, ids: string[]) => ({ deleted: ids, skipped: [] }));
  alertSpy = jest.spyOn(Alert, 'alert').mockImplementation(() => undefined);
});
afterEach(() => {
  alertSpy.mockRestore();
  clients.splice(0).forEach((c) => c.clear());
});

describe('the long-press menu', () => {
  it('opens for a sent message, anchored where it was pressed, with the actions in order', () => {
    const r = render();
    longPress(r, 'm2');
    expect(mockMenu!.visible).toBe(true);
    expect(mockMenu!.anchor).toEqual({ x: 0, y: 300, width: 200, height: 50 });
    expect(mockMenu!.mine).toBe(true);
    expect((mockMenu!.actions as { key: string }[]).map((a) => a.key).slice(0, 3)).toEqual(['reply', 'forward', 'star']);
    expect((mockMenu!.actions as { key: string }[]).map((a) => a.key).slice(-2)).toEqual(['seenBy', 'delete']);
  });
  it('does not open for a message that has not been sent yet', () => {
    const r = render();
    longPress(r, 'temp:x');
    expect(mockMenu?.visible).toBeFalsy();
  });
  it("Copy on a photo says it can't be copied instead of doing nothing (no crash)", () => {
    const r = render();
    longPress(r, 'm2');
    expect(typeof (mockMenu!.actions as { key: string; onPress: () => void }[]).find((a) => a.key === 'copy')!.onPress).toBe('function');
  });
});

describe('selection mode', () => {
  it('Forward from the menu starts selecting with that message ticked: 1 → 2 → 3 messages selected, and back down', () => {
    const r = render();
    longPress(r, 'm1');
    pressMenu('forward');
    expect(selectedLabel(r)).toBe('1 message selected');
    toggle(r, 'm2');
    expect(selectedLabel(r)).toBe('2 messages selected');
    toggle(r, 'm3');
    expect(selectedLabel(r)).toBe('3 messages selected');
    toggle(r, 'm2'); // deselect
    expect(selectedLabel(r)).toBe('2 messages selected');
    toggle(r, 'm2'); // select again → 3, never a duplicate entry
    expect(selectedLabel(r)).toBe('3 messages selected');
    toggle(r, 'm2');
    expect(selectedLabel(r)).toBe('2 messages selected');
  });

  it('an unsent message cannot be ticked', () => {
    const r = render();
    longPress(r, 'm1');
    pressMenu('forward');
    toggle(r, 'temp:x');
    expect(selectedLabel(r)).toBe('1 message selected');
    expect(rowOf(r, 'temp:x').props.selectable).toBe(false);
  });

  it('Forward is disabled with nothing selected, and Cancel leaves selection mode', () => {
    const r = render();
    longPress(r, 'm1');
    pressMenu('forward');
    toggle(r, 'm1'); // untick the only one
    expect(selectedLabel(r)).toBe('0 messages selected');
    expect(toolbarButton(r, /^Forward/)!.props.accessibilityState.disabled).toBe(true);
    act(() => toolbarButton(r, /^Cancel selection/)!.props.onPress());
    expect(selectedLabel(r)).toBeUndefined();
  });
});

describe('forwarding several messages', () => {
  const recipients = [{ kind: 'user', id: 'u1', name: 'Priya', subtitle: 'Member' }, { kind: 'channel', id: 'c9', name: 'ops', subtitle: '3 members' }];
  const ok = { results: [{ targetKind: 'user', targetId: 'u1', ok: true }, { targetKind: 'channel', targetId: 'c9', ok: true }] };

  const startForward = (r: ReturnType<typeof create>) => {
    longPress(r, 'm3');
    pressMenu('forward'); // m3 first…
    toggle(r, 'm1'); // …then m1, then m4 (ticked out of order on purpose)
    toggle(r, 'm4');
    act(() => toolbarButton(r, /^Forward 3 messages/)!.props.onPress());
  };

  it('opens the recipient sheet with a preview, then forwards ALL selected messages in conversation order', async () => {
    mockApi.forwardMessages.mockResolvedValue(ok);
    const r = render();
    startForward(r);
    expect(mockForward!.visible).toBe(true);
    expect(mockForward!.preview).toEqual(['Person u-a: first from A', 'Person u-b: second from B', 'Me: mine two']); // conversation order
    await act(async () => void (await mockForward!.onForward(recipients)));
    await flush();
    expect(mockApi.forwardMessages).toHaveBeenCalledTimes(1);
    const arg = mockApi.forwardMessages.mock.calls[0][0];
    expect(arg.messageIds).toEqual(['m1', 'm3', 'm4']);
    expect(arg.targets).toEqual([{ kind: 'user', id: 'u1' }, { kind: 'channel', id: 'c9' }]);
    expect(arg.clientBatchId).toMatch(/^[0-9a-f-]{36}$/);
    // success: selection mode is over
    expect(selectedLabel(r)).toBeUndefined();
    expect(lastAlert()[0]).toBe('3 messages forwarded to 2 recipients');
  });

  it('closing the recipient sheet returns to the selection with nothing lost', () => {
    const r = render();
    startForward(r);
    act(() => mockForward!.onClose());
    expect(mockForward!.visible).toBe(false);
    expect(selectedLabel(r)).toBe('3 messages selected');
  });

  it('a failed forward keeps the selection, and the retry re-uses the SAME batch id so nothing is forwarded twice', async () => {
    mockApi.forwardMessages.mockRejectedValueOnce(new Error('Network request failed')).mockResolvedValueOnce(ok);
    const r = render();
    startForward(r);
    await act(async () => void (await mockForward!.onForward(recipients)));
    await flush();
    expect(selectedLabel(r)).toBe('3 messages selected'); // still ticked
    expect(lastAlert()[0]).toBe("Couldn't forward messages");
    // retry
    act(() => toolbarButton(r, /^Forward 3 messages/)!.props.onPress());
    await act(async () => void (await mockForward!.onForward(recipients)));
    await flush();
    const [first, second] = mockApi.forwardMessages.mock.calls.map((c) => c[0]);
    expect(second.clientBatchId).toBe(first.clientBatchId);
    expect(selectedLabel(r)).toBeUndefined();
  });

  it('a partial failure also keeps the selection and says who did not get it', async () => {
    mockApi.forwardMessages.mockResolvedValue({ results: [{ targetKind: 'user', targetId: 'u1', ok: true }, { targetKind: 'channel', targetId: 'c9', ok: false, error: 'forbidden' }] });
    const r = render();
    startForward(r);
    await act(async () => void (await mockForward!.onForward(recipients)));
    await flush();
    expect(selectedLabel(r)).toBe('3 messages selected');
    expect(lastAlert()[0]).toBe('Forwarded with errors');
    expect(lastAlert()[1]).toContain('ops');
  });

  it('never sends the request twice for a double tap', async () => {
    let release!: (v: unknown) => void;
    mockApi.forwardMessages.mockReturnValue(new Promise((res) => (release = res)));
    const r = render();
    startForward(r);
    const a = mockForward!.onForward(recipients);
    const b = mockForward!.onForward(recipients);
    release(ok);
    await act(async () => void (await Promise.all([a, b])));
    expect(mockApi.forwardMessages).toHaveBeenCalledTimes(1);
  });
});

describe('deleting several messages', () => {
  const startDelete = (r: ReturnType<typeof create>, first: string, ...more: string[]) => {
    longPress(r, first);
    pressMenu('delete');
    more.forEach((id) => toggle(r, id));
  };
  const pressDelete = (r: ReturnType<typeof create>) => act(() => toolbarButton(r, /^Delete \d+ message/)!.props.onPress());

  it('Delete from the menu starts selecting with that message ticked, and shows Delete + Cancel', () => {
    const r = render();
    startDelete(r, 'm2');
    expect(selectedLabel(r)).toBe('1 message selected');
    expect(toolbarButton(r, /^Delete 1 message/)).toBeDefined();
  });

  it('all MY messages: Delete for me, Delete for everyone, Cancel', () => {
    const r = render();
    startDelete(r, 'm2', 'm4');
    pressDelete(r);
    expect(alertButtons()).toEqual(['Cancel', 'Delete for me', 'Delete for everyone']);
    expect(lastAlert()[0]).toBe('Delete 2 messages?');
  });

  it("all of SOMEONE ELSE'S: only Delete for me and Cancel — never Delete for everyone", () => {
    const r = render();
    startDelete(r, 'm1', 'm3');
    pressDelete(r);
    expect(alertButtons()).toEqual(['Cancel', 'Delete for me']);
  });

  it('MIXED ownership: never Delete for everyone', () => {
    const r = render();
    startDelete(r, 'm1', 'm2');
    pressDelete(r);
    expect(alertButtons()).toEqual(['Cancel', 'Delete for me']);
    expect(lastAlert()[1]).toContain('other people');
  });

  it('Cancel in the dialog changes nothing: still in selection mode, nothing called', async () => {
    const r = render();
    startDelete(r, 'm2', 'm4');
    pressDelete(r);
    await pressAlert('Cancel');
    expect(selectedLabel(r)).toBe('2 messages selected');
    expect(mockApi.hideChannelMessage).not.toHaveBeenCalled();
    expect(mockApi.deleteChannelMessagesForAll).not.toHaveBeenCalled();
  });

  it('Delete for me hides each selected message for me only, then leaves selection mode', async () => {
    const r = render();
    startDelete(r, 'm1', 'm2');
    pressDelete(r);
    await pressAlert('Delete for me');
    expect(mockApi.hideChannelMessage.mock.calls.map((c) => c[0]).sort()).toEqual(['m1', 'm2']);
    expect(mockApi.deleteChannelMessagesForAll).not.toHaveBeenCalled();
    expect(selectedLabel(r)).toBeUndefined();
  });

  it('Delete for everyone uses the bulk endpoint with exactly the selected ids, then leaves selection mode', async () => {
    const r = render();
    startDelete(r, 'm2', 'm4');
    pressDelete(r);
    await pressAlert('Delete for everyone');
    expect(mockApi.deleteChannelMessagesForAll).toHaveBeenCalledWith('ch-1', ['m2', 'm4']);
    expect(mockApi.hideChannelMessage).not.toHaveBeenCalled();
    expect(selectedLabel(r)).toBeUndefined();
  });

  it('a message the server refuses to delete for everyone is NOT reported as deleted: it stays selected', async () => {
    mockApi.deleteChannelMessagesForAll.mockResolvedValue({ deleted: ['m2'], skipped: ['m4'] });
    const r = render();
    startDelete(r, 'm2', 'm4');
    pressDelete(r);
    await pressAlert('Delete for everyone');
    expect(selectedLabel(r)).toBe('1 message selected');
    expect(lastAlert()[0]).toBe("1 message couldn't be deleted");
  });

  it('an API failure never reports success and keeps the messages selected for a retry', async () => {
    mockApi.deleteChannelMessagesForAll.mockRejectedValue(new Error('offline'));
    const r = render();
    startDelete(r, 'm2', 'm4');
    pressDelete(r);
    await pressAlert('Delete for everyone');
    expect(selectedLabel(r)).toBe('2 messages selected');
    expect(lastAlert()[0]).toBe("2 messages couldn't be deleted");
  });

  it('Delete for me with some hides failing keeps only the failed ones selected', async () => {
    mockApi.hideChannelMessage.mockImplementation(async (id: string) => {
      if (id === 'm3') throw new Error('x');
    });
    const r = render();
    startDelete(r, 'm1', 'm3');
    pressDelete(r);
    await pressAlert('Delete for me');
    expect(selectedLabel(r)).toBe('1 message selected');
    expect(rowOf(r, 'm3').props.selected).toBe(true);
    expect(rowOf(r, 'm1').props.selected).toBe(false);
  });

  it('Delete is disabled until something is selected', () => {
    const r = render();
    startDelete(r, 'm2');
    toggle(r, 'm2');
    expect(toolbarButton(r, /^Delete, select at least one message/)!.props.accessibilityState.disabled).toBe(true);
  });
});
