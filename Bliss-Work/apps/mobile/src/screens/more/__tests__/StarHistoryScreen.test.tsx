/**
 * The Star History screen, end to end on the client: the REAL screen with the real history and unstar hooks, against a
 * fake API. Navigation, session, directory and safe-area are the only stubs.
 */
import { Alert, FlatList, RefreshControl } from 'react-native';
import { act, create, type ReactTestInstance } from 'react-test-renderer';
import { QueryClient, QueryClientProvider, notifyManager } from '@tanstack/react-query';
import { ApiError, type StarredMessageDTO } from '@taskboard/shared';
import { encodeLocation, encodeMedia } from '@taskboard/app/chatEnvelope';
import { StarHistoryScreen } from '../StarHistoryScreen';

notifyManager.setScheduler((cb) => cb());

jest.mock('lucide-react-native', () => new Proxy({}, { get: () => () => null }));
jest.mock('../../../theme/ThemeProvider', () => {
  const colors = require('../../../theme/themes').paletteFor('dominant', 'dark');
  return { useThemeColors: () => colors };
});
let mockFocusCallback: (() => void) | undefined;
jest.mock('@react-navigation/native', () => ({ useFocusEffect: (cb: () => void) => { mockFocusCallback = cb; } }));
// The screen reads the floating bar's height (no bar in this test): the real tab package needs the real navigation core.
jest.mock('@react-navigation/bottom-tabs', () => ({ BottomTabBarHeightContext: require('react').createContext(undefined) }));
jest.mock('react-native-safe-area-context', () => ({ useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }) }));
jest.mock('@taskboard/app/store/session', () => ({ useSession: (sel: (s: unknown) => unknown) => sel({ user: { id: 'me' } }) }));
jest.mock('../../../hooks/useDirectory', () => ({ useDirectory: () => ({ all: [{ id: 'u-bob', displayName: 'Bob Rao', avatarUrl: 'data:image/png;base64,AAAA' }] }) }));
const mockApi = { starredMessages: jest.fn(), setMessageStar: jest.fn(), conversationStarredIds: jest.fn(), channelStarredIds: jest.fn(), channelStarredMessages: jest.fn() };
jest.mock('@taskboard/app/lib/runtime', () => ({ useRuntime: () => ({ api: mockApi }) }));

const U = (n: number) => `00000000-0000-4000-8000-${String(n).padStart(12, '0')}`;
const channelEntry = (n: number, over: Partial<StarredMessageDTO> = {}): StarredMessageDTO => ({
  messageId: U(n), kind: 'channel', starredAt: new Date(Date.now() - n * 60_000).toISOString(), channelId: U(900), scopeName: 'design', seq: n,
  senderId: 'u-bob', senderUsername: 'bob', senderDisplayName: 'Bob Rao', body: `channel message ${n}`, createdAt: '2026-10-10T08:00:00.000Z', ...over,
});
const dmEntry = (n: number, over: Partial<StarredMessageDTO> = {}): StarredMessageDTO =>
  channelEntry(n, { kind: 'dm', channelId: undefined, conversationId: U(800), peerId: 'u-bob', scopeName: 'Bob Rao', body: `dm message ${n}`, ...over });

const clients: QueryClient[] = [];
function render() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: Infinity }, mutations: { retry: false, gcTime: Infinity } } });
  clients.push(qc);
  const tabNavigate = jest.fn();
  const navigation = { goBack: jest.fn(), navigate: jest.fn(), getParent: () => ({ navigate: tabNavigate }) } as never;
  let r!: ReturnType<typeof create>;
  act(() => {
    r = create(<QueryClientProvider client={qc}><StarHistoryScreen route={{ params: undefined } as never} navigation={navigation} /></QueryClientProvider>);
  });
  return { r, navigation: navigation as unknown as { goBack: jest.Mock; navigate: jest.Mock }, tabNavigate, qc };
}
const nameOf = (n: ReactTestInstance): string => {
  const t = n.type as unknown as { displayName?: string; name?: string; type?: { name?: string } } | string;
  return typeof t === 'string' ? t : (t.displayName ?? t.name ?? t.type?.name ?? '');
};
const texts = (r: ReturnType<typeof create>) => r.root.findAll((n) => (n.type as unknown) === 'Text').map((t) => [t.props.children].flat().join(''));
const byLabel = (r: ReturnType<typeof create>, label: RegExp | string) =>
  r.root.findAll((n) => nameOf(n) === 'Pressable' && typeof n.props.onPress === 'function' && (typeof label === 'string' ? n.props.accessibilityLabel === label : label.test(n.props.accessibilityLabel ?? '')))[0];
const flush = () => act(async () => { for (let i = 0; i < 8; i++) await Promise.resolve(); });

beforeEach(() => {
  mockFocusCallback = undefined;
  Object.values(mockApi).forEach((f) => f.mockReset());
  mockApi.conversationStarredIds.mockResolvedValue([]);
  mockApi.channelStarredIds.mockResolvedValue([]);
  mockApi.channelStarredMessages.mockResolvedValue([]);
  mockApi.setMessageStar.mockResolvedValue(undefined);
  jest.spyOn(Alert, 'alert').mockImplementation(() => undefined);
});
afterEach(() => {
  clients.splice(0).forEach((c) => c.clear());
  jest.restoreAllMocks();
});

describe('Star History screen', () => {
  it('lists what the server returned: sender, where it lives, a preview, and when it was starred', async () => {
    mockApi.starredMessages.mockResolvedValue({ items: [channelEntry(1), dmEntry(2, { senderId: 'me', senderDisplayName: 'Me' })] });
    const { r } = render();
    await flush();
    expect(mockApi.starredMessages).toHaveBeenCalledWith({ limit: 30, cursor: undefined });
    const t = texts(r);
    expect(t).toContain('Starred messages'); // the title
    expect(t).toContain('# design'); // a channel entry names its channel
    expect(t).toContain('Bob Rao'); // a DM entry names the person (and the channel entry's sender)
    expect(t).toContain('You'); // my own message in the DM
    expect(t).toContain('channel message 1');
    expect(t).toContain('dm message 2');
    expect(t.filter((x) => /^Starred (today|yesterday|[A-Z][a-z]{2})/.test(x))).toHaveLength(2);
  });

  it('shows what kind of attachment an entry carries, and a readable preview for it', async () => {
    mockApi.starredMessages.mockResolvedValue({
      items: [
        channelEntry(1, { body: encodeMedia([{ id: 'a', name: 'photo.jpg', size: 2048, mime: 'image/jpeg' }]) }),
        channelEntry(2, { body: encodeMedia([{ id: 'b', name: 'report.pdf', size: 4096, mime: 'application/pdf' }]) }),
        channelEntry(3, { body: 'read https://example.com/post' }),
        channelEntry(4, { body: encodeLocation({ lat: 12.9, lng: 77.6, label: 'Office' }) }),
      ],
    });
    const { r } = render();
    await flush();
    const t = texts(r);
    expect(t).toContain('Photo · photo.jpg');
    expect(t).toContain('File · report.pdf');
    expect(t).toContain('read https://example.com/post');
    expect(t).toContain('Location');
    // the envelope's raw JSON never reaches the screen
    expect(t.some((x) => /kind|"v":2|\{/.test(x))).toBe(false);
  });

  it('says so when nothing is starred', async () => {
    mockApi.starredMessages.mockResolvedValue({ items: [] });
    const { r } = render();
    await flush();
    expect(texts(r)).toContain('No starred messages');
  });

  it('shows an error with Retry that loads again', async () => {
    mockApi.starredMessages.mockRejectedValueOnce(new ApiError(400, 'bad request')).mockResolvedValue({ items: [channelEntry(1)] }); // a 4xx is not retried by the hook
    const { r } = render();
    await flush();
    expect(texts(r)).toContain('Unable to load starred messages');
    act(() => r.root.findAll((n) => typeof n.props.onRetry === 'function')[0]!.props.onRetry());
    await flush();
    expect(texts(r)).toContain('channel message 1');
  });
});

describe('opening an entry', () => {
  it('a channel entry opens its channel and asks it to scroll to that message', async () => {
    mockApi.starredMessages.mockResolvedValue({ items: [channelEntry(7)] });
    const { r, navigation } = render();
    await flush();
    act(() => byLabel(r, /channel message 7/)!.props.onPress());
    expect(navigation.navigate).toHaveBeenCalledWith('ChannelConversation', { channelId: U(900), channelName: 'design', focusMessageId: U(7) });
  });

  it('a DM entry opens that chat (in the Chats tab) at the message', async () => {
    mockApi.starredMessages.mockResolvedValue({ items: [dmEntry(8)] });
    const { r, tabNavigate, navigation } = render();
    await flush();
    act(() => byLabel(r, /dm message 8/)!.props.onPress());
    expect(tabNavigate).toHaveBeenCalledWith('Chats', {
      screen: 'ChatConversation',
      initial: false,
      params: { conversationId: U(800), peerId: 'u-bob', peerName: 'Bob Rao', focusMessageId: U(8) },
    });
    expect(navigation.navigate).not.toHaveBeenCalled();
  });

  it('an entry whose conversation cannot be identified says so instead of navigating', async () => {
    mockApi.starredMessages.mockResolvedValue({ items: [channelEntry(9, { channelId: undefined })] });
    const { r, navigation, tabNavigate } = render();
    await flush();
    act(() => byLabel(r, /channel message 9/)!.props.onPress());
    expect(navigation.navigate).not.toHaveBeenCalled();
    expect(tabNavigate).not.toHaveBeenCalled();
    expect(Alert.alert).toHaveBeenCalled();
  });
});

describe('unstarring from the history', () => {
  it('removes the entry at once and asks the server to unstar exactly that message', async () => {
    mockApi.starredMessages.mockResolvedValue({ items: [channelEntry(1), dmEntry(2)] });
    const { r } = render();
    await flush();
    mockApi.starredMessages.mockResolvedValue({ items: [dmEntry(2)] });
    await act(async () => byLabel(r, /^Unstar message from Bob Rao$/)!.props.onPress());
    expect(mockApi.setMessageStar).toHaveBeenCalledTimes(1);
    expect(mockApi.setMessageStar).toHaveBeenCalledWith('channel', U(1), false);
    await flush();
    expect(texts(r)).not.toContain('channel message 1');
    expect(texts(r)).toContain('dm message 2');
  });

  it('a failed request brings the entry back and tells the person — no false removal', async () => {
    mockApi.starredMessages.mockResolvedValue({ items: [channelEntry(1)] });
    mockApi.setMessageStar.mockRejectedValue(new ApiError(500, 'boom'));
    const { r } = render();
    await flush();
    await act(async () => byLabel(r, /^Unstar message/)!.props.onPress());
    await flush();
    expect(texts(r)).toContain('channel message 1');
    expect(Alert.alert).toHaveBeenCalledWith('Star', "Couldn't update the star. Please try again.");
  });
});

describe('paging and refreshing', () => {
  it('loads the next page with the server cursor as the list is scrolled, with no repeats', async () => {
    mockApi.starredMessages
      .mockResolvedValueOnce({ items: [channelEntry(1), channelEntry(2)], nextCursor: 'cur-1' })
      .mockResolvedValueOnce({ items: [channelEntry(2), channelEntry(3)] }); // a refetch that repeated an entry
    const { r } = render();
    await flush();
    act(() => r.root.findByType(FlatList).props.onEndReached());
    await flush();
    expect(mockApi.starredMessages).toHaveBeenLastCalledWith({ limit: 30, cursor: 'cur-1' });
    const t = texts(r);
    expect(t.filter((x) => x === 'channel message 2')).toHaveLength(1);
    expect(t).toContain('channel message 3');
    // at the end there is nothing more to ask for
    act(() => r.root.findByType(FlatList).props.onEndReached());
    await flush();
    expect(mockApi.starredMessages).toHaveBeenCalledTimes(2);
  });

  it('shows the current stars again when the screen is shown a second time, not on the first', async () => {
    mockApi.starredMessages.mockResolvedValue({ items: [channelEntry(1)] });
    render();
    await flush();
    act(() => mockFocusCallback?.());
    await flush();
    expect(mockApi.starredMessages).toHaveBeenCalledTimes(1); // first focus = the initial load
    mockApi.starredMessages.mockResolvedValue({ items: [channelEntry(1), channelEntry(5)] });
    act(() => mockFocusCallback?.());
    await flush();
    expect(mockApi.starredMessages).toHaveBeenCalledTimes(2);
  });

  it('pull to refresh reloads', async () => {
    mockApi.starredMessages.mockResolvedValue({ items: [channelEntry(1)] });
    const { r } = render();
    await flush();
    act(() => r.root.findByType(RefreshControl).props.onRefresh());
    await flush();
    expect(mockApi.starredMessages).toHaveBeenCalledTimes(2);
  });
});
