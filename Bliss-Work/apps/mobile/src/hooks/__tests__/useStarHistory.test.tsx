import { Alert } from 'react-native';
import { act, create } from 'react-test-renderer';
import { notifyManager, QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { ApiError, type StarredMessageDTO } from '@taskboard/shared';
import { flattenHistory } from '../../lib/starHistory';
import { qk } from '../queryKeys';
import { useStarHistory, useToggleStar, useUnstarFromHistory } from '../useStarredMessages';

notifyManager.setScheduler((cb) => cb());

const mockStarred = jest.fn();
const mockSetStar = jest.fn();
jest.mock('@taskboard/app/lib/runtime', () => ({
  useRuntime: () => ({ api: { starredMessages: (...a: unknown[]) => mockStarred(...a), setMessageStar: (...a: unknown[]) => mockSetStar(...a), conversationStarredIds: jest.fn(async () => []), channelStarredIds: jest.fn(async () => []), channelStarredMessages: jest.fn(async () => []) } }),
}));

const U = (n: number) => `00000000-0000-4000-8000-${String(n).padStart(12, '0')}`;
const entry = (n: number, over: Partial<StarredMessageDTO> = {}): StarredMessageDTO => ({
  messageId: U(n), kind: 'channel', starredAt: `2026-10-12T09:${String(60 - n).padStart(2, '0')}:00.000Z`, channelId: U(900), scopeName: 'design', seq: n,
  senderId: U(2), senderUsername: 'bob', senderDisplayName: 'Bob Rao', body: `message ${n}`, createdAt: '2026-10-10T08:00:00.000Z', ...over,
});
const dm = (n: number) => entry(n, { kind: 'dm', channelId: undefined, conversationId: U(800), peerId: U(2), scopeName: 'Bob Rao' });

const clients: QueryClient[] = [];
const newClient = () => {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: Infinity }, mutations: { retry: false, gcTime: Infinity } } });
  clients.push(qc);
  return qc;
};
const settle = () => act(async () => { for (let i = 0; i < 8; i++) await Promise.resolve(); });

beforeEach(() => {
  mockStarred.mockReset();
  mockSetStar.mockReset();
  jest.spyOn(Alert, 'alert').mockImplementation(() => undefined);
});
afterEach(() => {
  clients.splice(0).forEach((c) => c.clear());
  jest.restoreAllMocks();
});

function mount<T>(useHook: () => T, qc = newClient()) {
  let out!: T;
  const Probe = () => {
    out = useHook();
    return null;
  };
  let r!: ReturnType<typeof create>;
  act(() => {
    r = create(<QueryClientProvider client={qc}><Probe /></QueryClientProvider>);
  });
  return { get: () => out, qc, unmount: () => act(() => r.unmount()) };
}

describe('useStarHistory', () => {
  it('loads the first page from the server and pages with the server cursor, never repeating an entry', async () => {
    mockStarred
      .mockResolvedValueOnce({ items: [entry(1), dm(2)], nextCursor: 'c1' })
      .mockResolvedValueOnce({ items: [entry(3)], nextCursor: undefined });
    const h = mount(useStarHistory);
    await settle();
    expect(mockStarred).toHaveBeenCalledWith({ limit: 30, cursor: undefined });
    expect(h.get().hasNextPage).toBe(true);
    await act(async () => void h.get().fetchNextPage());
    await settle();
    expect(mockStarred).toHaveBeenLastCalledWith({ limit: 30, cursor: 'c1' });
    expect(flattenHistory(h.get().data).map((i) => i.messageId)).toEqual([U(1), U(2), U(3)]);
    expect(h.get().hasNextPage).toBe(false);
    h.unmount();
  });

  it('an empty history is an empty list, not an error', async () => {
    mockStarred.mockResolvedValue({ items: [] });
    const h = mount(useStarHistory);
    await settle();
    expect(h.get().isError).toBe(false);
    expect(flattenHistory(h.get().data)).toEqual([]);
    h.unmount();
  });

  it('does not retry a client error (an older server without the endpoint), and surfaces it', async () => {
    mockStarred.mockRejectedValue(new ApiError(404, 'not found'));
    const h = mount(useStarHistory);
    await settle();
    expect(h.get().isError).toBe(true);
    expect(mockStarred).toHaveBeenCalledTimes(1);
    h.unmount();
  });
});

describe('useUnstarFromHistory', () => {
  async function loaded() {
    mockStarred.mockResolvedValue({ items: [entry(1), dm(2), entry(3)] });
    const qc = newClient();
    const h = mount(() => ({ history: useStarHistory(), un: useUnstarFromHistory() }), qc);
    await settle();
    // the conversation screens' own "ids I starred" caches
    qc.setQueryData(qk.starredIds('channel', U(900)), [U(1), U(3)]);
    qc.setQueryData(qk.starredIds('chat', U(800)), [U(2)]);
    return { h, qc };
  }
  const ids = (h: { get: () => { history: { data?: Parameters<typeof flattenHistory>[0] } } }) => flattenHistory(h.get().history.data).map((i) => i.messageId);

  it('removes the entry at once, sends exactly one request for that message, and keeps the other entries', async () => {
    mockSetStar.mockResolvedValue(undefined);
    const { h, qc } = await loaded();
    mockStarred.mockResolvedValue({ items: [entry(1), dm(2)] }); // what the server holds after
    await act(async () => h.get().un.unstar(entry(3)));
    expect(mockSetStar).toHaveBeenCalledTimes(1);
    expect(mockSetStar).toHaveBeenCalledWith('channel', U(3), false);
    await settle();
    expect(ids(h as never)).toEqual([U(1), U(2)]); // the other entries are untouched
    // and the message's own star flag in its conversation follows
    expect(qc.getQueryData<string[]>(qk.starredIds('channel', U(900)))).toEqual([U(1)]);
    h.unmount();
  });

  it('unstarring a DM entry asks for the DM route and updates the chat\'s own list', async () => {
    mockSetStar.mockResolvedValue(undefined);
    const { h, qc } = await loaded();
    mockStarred.mockResolvedValue({ items: [entry(1), entry(3)] });
    await act(async () => h.get().un.unstar(dm(2)));
    expect(mockSetStar).toHaveBeenCalledWith('dm', U(2), false);
    expect(qc.getQueryData<string[]>(qk.starredIds('chat', U(800)))).toEqual([]);
    h.unmount();
  });

  it('a refusal puts the list and the message flag back exactly as they were, and says why — no false removal', async () => {
    mockSetStar.mockRejectedValue(new ApiError(500, 'boom'));
    const { h, qc } = await loaded();
    // The refetch that follows is held back: only the ROLLBACK itself can restore the list here.
    mockStarred.mockReturnValue(new Promise(() => undefined));
    await act(async () => h.get().un.unstar(entry(1)));
    await settle();
    expect(ids(h as never)).toEqual([U(1), U(2), U(3)]);
    expect(qc.getQueryData<string[]>(qk.starredIds('channel', U(900)))).toEqual([U(1), U(3)]);
    expect(Alert.alert).toHaveBeenCalledWith('Star', "Couldn't update the star. Please try again.");
    h.unmount();
  });

  it('while the optimistic removal is pending, the entry is gone from the list', async () => {
    let release!: () => void;
    mockSetStar.mockReturnValue(new Promise<void>((r) => (release = r)));
    const { h } = await loaded();
    mockStarred.mockReturnValue(new Promise(() => undefined)); // no refetch result can explain the removal
    await act(async () => h.get().un.unstar(entry(3)));
    expect(ids(h as never)).toEqual([U(1), U(2)]);
    mockStarred.mockResolvedValue({ items: [entry(1), dm(2)] });
    await act(async () => release());
    await settle();
    h.unmount();
  });

  it('a double tap while the request is out sends one request', async () => {
    let release!: () => void;
    mockSetStar.mockReturnValue(new Promise<void>((r) => (release = r)));
    const { h } = await loaded();
    await act(async () => {
      h.get().un.unstar(entry(1));
      h.get().un.unstar(entry(1));
    });
    expect(mockSetStar).toHaveBeenCalledTimes(1);
    await act(async () => release());
    h.unmount();
  });

  it('refreshes the history from the server afterwards, so what stays is what the server holds', async () => {
    mockSetStar.mockResolvedValue(undefined);
    const { h, qc } = await loaded();
    await act(async () => h.get().un.unstar(entry(1)));
    await settle();
    expect(mockStarred.mock.calls.length).toBeGreaterThanOrEqual(2);
    expect(qc.getQueryState(qk.starHistory)).toBeDefined();
    h.unmount();
  });
});

describe('a star set or removed in a conversation shows in Star History', () => {
  it('unstarring from the message menu takes the entry out of the history list at once', async () => {
    mockStarred.mockResolvedValue({ items: [entry(1), entry(3)] });
    mockSetStar.mockResolvedValue(undefined);
    const qc = newClient();
    const h = mount(() => ({ history: useStarHistory(), toggle: useToggleStar({ kind: 'channel', id: U(900) }) }), qc);
    await settle();
    mockStarred.mockReturnValue(new Promise(() => undefined)); // the refetch cannot be what removes it
    await act(async () => h.get().toggle.toggle(U(1), true)); // currently starred -> unstar
    expect(mockSetStar).toHaveBeenCalledWith('channel', U(1), false);
    await settle();
    expect(flattenHistory(h.get().history.data).map((i) => i.messageId)).toEqual([U(3)]);
    h.unmount();
  });

  it('starring from the message menu refreshes the history so the new entry appears', async () => {
    mockStarred.mockResolvedValueOnce({ items: [entry(3)] });
    mockSetStar.mockResolvedValue(undefined);
    const qc = newClient();
    const h = mount(() => ({ history: useStarHistory(), toggle: useToggleStar({ kind: 'channel', id: U(900) }) }), qc);
    await settle();
    mockStarred.mockResolvedValue({ items: [entry(1), entry(3)] });
    await act(async () => h.get().toggle.toggle(U(1), false)); // currently not starred -> star
    await settle();
    expect(flattenHistory(h.get().history.data).map((i) => i.messageId)).toEqual([U(1), U(3)]);
    h.unmount();
  });

  it('a failed unstar from the menu leaves the history entry in place', async () => {
    mockStarred.mockResolvedValue({ items: [entry(1)] });
    mockSetStar.mockRejectedValue(new ApiError(500, 'boom'));
    const qc = newClient();
    const h = mount(() => ({ history: useStarHistory(), toggle: useToggleStar({ kind: 'channel', id: U(900) }) }), qc);
    await settle();
    mockStarred.mockReturnValue(new Promise(() => undefined)); // only the rollback can bring it back
    await act(async () => h.get().toggle.toggle(U(1), true));
    await settle();
    expect(flattenHistory(h.get().history.data).map((i) => i.messageId)).toEqual([U(1)]);
    expect(Alert.alert).toHaveBeenCalled();
    h.unmount();
  });
});

describe('a refused star is not left on screen', () => {
  const idsKey = qk.starredIds('channel', U(900));

  it('starring a message the server rejects leaves it unstarred even when the ids list had never loaded', async () => {
    mockSetStar.mockRejectedValue(new ApiError(404, 'not found'));
    const qc = newClient();
    const h = mount(() => useToggleStar({ kind: 'channel', id: U(900) }), qc); // no useStarredIds: nothing cached
    expect(qc.getQueryData(idsKey)).toBeUndefined();
    await act(async () => h.get().toggle(U(5), false));
    await settle();
    expect(qc.getQueryData<string[]>(idsKey) ?? []).not.toContain(U(5));
    expect(Alert.alert).toHaveBeenCalledWith('Star', "Starring isn't available on this server yet.");
    h.unmount();
  });

  it('a rejected star keeps the stars that were already there', async () => {
    mockSetStar.mockRejectedValue(new ApiError(500, 'boom'));
    const qc = newClient();
    qc.setQueryData(idsKey, [U(1), U(2)]);
    const h = mount(() => useToggleStar({ kind: 'channel', id: U(900) }), qc);
    await act(async () => h.get().toggle(U(5), false));
    await settle();
    expect(qc.getQueryData<string[]>(idsKey)).toEqual([U(1), U(2)]);
    h.unmount();
  });

  it('a rejected unstar puts the star back', async () => {
    mockSetStar.mockRejectedValue(new ApiError(500, 'boom'));
    const qc = newClient();
    qc.setQueryData(idsKey, [U(1), U(2)]);
    const h = mount(() => useToggleStar({ kind: 'channel', id: U(900) }), qc);
    await act(async () => h.get().toggle(U(2), true));
    await settle();
    expect(qc.getQueryData<string[]>(idsKey)).toContain(U(2));
    h.unmount();
  });

  it('a rejected unstar from Star History restores the flag even when the conversation list had not loaded', async () => {
    mockStarred.mockResolvedValue({ items: [entry(1)] });
    mockSetStar.mockRejectedValue(new ApiError(500, 'boom'));
    const qc = newClient();
    const h = mount(() => ({ history: useStarHistory(), un: useUnstarFromHistory() }), qc);
    await settle();
    expect(qc.getQueryData(idsKey)).toBeUndefined();
    mockStarred.mockReturnValue(new Promise(() => undefined));
    await act(async () => h.get().un.unstar(entry(1)));
    await settle();
    expect(qc.getQueryData<string[]>(idsKey)).toContain(U(1));
    expect(flattenHistory(h.get().history.data).map((i) => i.messageId)).toEqual([U(1)]);
    h.unmount();
  });
});
