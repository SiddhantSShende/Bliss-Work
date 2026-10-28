import { act, create } from 'react-test-renderer';
import { notifyManager, QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { ApiError } from '@taskboard/shared';
import { useChannelSeenBy, useChannelSeenCounts } from '../useChannelSeen';

notifyManager.setScheduler((cb) => cb());

const mockCounts = jest.fn();
const mockSeenBy = jest.fn();
const mockLegacy = jest.fn();
jest.mock('@taskboard/app/lib/runtime', () => ({
  useRuntime: () => ({ api: { channelSeenCounts: (...a: unknown[]) => mockCounts(...a), channelMessageSeenBy: (...a: unknown[]) => mockSeenBy(...a), channelReadReceipts: (...a: unknown[]) => mockLegacy(...a) } }),
}));

const clients: QueryClient[] = [];
const wrap = (qc: QueryClient, child: React.ReactNode) => <QueryClientProvider client={qc}>{child}</QueryClientProvider>;
const newClient = () => {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: Infinity } } });
  clients.push(qc);
  return qc;
};
const settle = () => act(async () => { for (let i = 0; i < 6; i++) await Promise.resolve(); });
const uuid = (n: number) => `00000000-0000-4000-8000-${String(n).padStart(12, '0')}`;
const notFound = () => new ApiError(404, 'not found');

beforeEach(() => {
  mockCounts.mockReset();
  mockSeenBy.mockReset();
  mockLegacy.mockReset();
});
afterEach(() => {
  clients.splice(0).forEach((c) => c.clear());
});

function counts(ids: string[], active = true, qc = newClient()) {
  let out: ReturnType<typeof useChannelSeenCounts>;
  const Probe = ({ ids: i, on }: { ids: string[]; on: boolean }) => {
    out = useChannelSeenCounts('ch-1', i, on);
    return null;
  };
  let r!: ReturnType<typeof create>;
  act(() => {
    r = create(wrap(qc, <Probe ids={ids} on={active} />));
  });
  return { get: () => out, update: (i: string[]) => act(() => r.update(wrap(qc, <Probe ids={i} on={active} />))), unmount: () => act(() => r.unmount()), qc };
}

describe('useChannelSeenCounts', () => {
  it('asks ONCE for all of my messages together — not once per message', async () => {
    mockCounts.mockResolvedValue([{ messageId: uuid(1), seenCount: 2, eligibleCount: 9 }, { messageId: uuid(2), seenCount: 0, eligibleCount: 9 }]);
    const h = counts([uuid(1), uuid(2), uuid(3)]);
    await settle();
    expect(mockCounts).toHaveBeenCalledTimes(1);
    expect(mockCounts).toHaveBeenCalledWith('ch-1', [uuid(1), uuid(2), uuid(3)]);
    expect(h.get()?.get(uuid(1))).toEqual({ seen: 2, eligible: 9 });
    expect(h.get()?.get(uuid(2))).toEqual({ seen: 0, eligible: 9 });
    expect(h.get()?.has(uuid(3))).toBe(false);
    h.unmount();
  });

  it('does nothing when I have no sent messages', async () => {
    const h = counts([]);
    await settle();
    expect(mockCounts).not.toHaveBeenCalled();
    expect(h.get()).toBeUndefined();
    h.unmount();
  });

  it('keeps the old counts on screen while a new message widens the request (no flicker)', async () => {
    mockCounts.mockResolvedValueOnce([{ messageId: uuid(1), seenCount: 2, eligibleCount: 9 }]);
    const h = counts([uuid(1)]);
    await settle();
    let release!: (v: unknown) => void;
    mockCounts.mockReturnValueOnce(new Promise((res) => (release = res)));
    await h.update([uuid(1), uuid(2)]);
    expect(h.get()?.get(uuid(1))).toEqual({ seen: 2, eligible: 9 }); // still there while loading
    await act(async () => release([{ messageId: uuid(1), seenCount: 3, eligibleCount: 9 }, { messageId: uuid(2), seenCount: 0, eligibleCount: 9 }]));
    await settle();
    expect(h.get()?.get(uuid(1))?.seen).toBe(3);
    h.unmount();
  });

  it('on an older server (404) falls back to the per-reader receipts, once, and remembers; eligible stays unknown', async () => {
    mockCounts.mockRejectedValue(notFound());
    mockLegacy.mockResolvedValue([
      { messageId: uuid(1), readerId: uuid(10), readerName: 'A', readAt: '2026-10-12T09:00:00.000Z' },
      { messageId: uuid(1), readerId: uuid(11), readerName: 'B', readAt: '2026-10-12T09:01:00.000Z' },
    ]);
    const h = counts([uuid(1)]);
    await settle();
    expect(h.get()?.get(uuid(1))).toEqual({ seen: 2, eligible: null });
    await h.update([uuid(1), uuid(2)]); // a later request goes straight to the older endpoint
    await settle();
    expect(mockCounts).toHaveBeenCalledTimes(1);
    expect(mockLegacy).toHaveBeenCalledTimes(2);
    h.unmount();
  });

  it('a failure shows nothing rather than something false', async () => {
    mockCounts.mockRejectedValue(new ApiError(500, 'boom'));
    const h = counts([uuid(1)]);
    await settle();
    expect(h.get()).toBeUndefined();
    expect(mockLegacy).not.toHaveBeenCalled(); // a server error is not "endpoint missing"
    h.unmount();
  });
});

function seenBy(status: 'seen' | 'unseen', enabled = true) {
  let out!: ReturnType<typeof useChannelSeenBy>;
  const Probe = () => {
    out = useChannelSeenBy('ch-1', uuid(1), status, enabled);
    return null;
  };
  const qc = newClient();
  let r!: ReturnType<typeof create>;
  act(() => {
    r = create(wrap(qc, <Probe />));
  });
  return { get: () => out, unmount: () => act(() => r.unmount()) };
}
const member = (n: number) => ({ userId: uuid(100 + n), name: `Member ${n}`, readAt: '2026-10-12T09:00:00.000Z' });

describe('useChannelSeenBy', () => {
  it('loads the first page of the requested list with the totals', async () => {
    mockSeenBy.mockResolvedValue({ messageId: uuid(1), status: 'seen', seenCount: 2, eligibleCount: 10, members: [member(1), member(2)], hasMore: false });
    const h = seenBy('seen');
    await settle();
    expect(mockSeenBy).toHaveBeenCalledWith('ch-1', uuid(1), { status: 'seen', limit: 50, offset: 0 });
    expect(h.get().members.map((m) => m.name)).toEqual(['Member 1', 'Member 2']);
    expect([h.get().seenCount, h.get().eligibleCount, h.get().hasNextPage]).toEqual([2, 10, false]);
    h.unmount();
  });

  it('pages: "load more" asks for the next offset and appends, without repeating', async () => {
    mockSeenBy
      .mockResolvedValueOnce({ messageId: uuid(1), status: 'unseen', seenCount: 1, eligibleCount: 3, members: [member(1), member(2)], hasMore: true })
      .mockResolvedValueOnce({ messageId: uuid(1), status: 'unseen', seenCount: 1, eligibleCount: 3, members: [member(3)], hasMore: false });
    const h = seenBy('unseen');
    await settle();
    expect(h.get().hasNextPage).toBe(true);
    await act(async () => void h.get().fetchNextPage());
    await settle();
    expect(mockSeenBy).toHaveBeenLastCalledWith('ch-1', uuid(1), { status: 'unseen', limit: 50, offset: 2 });
    expect(h.get().members.map((m) => m.name)).toEqual(['Member 1', 'Member 2', 'Member 3']);
    expect(h.get().hasNextPage).toBe(false);
    h.unmount();
  });

  it('asks nothing while the sheet is closed', async () => {
    const h = seenBy('seen', false);
    await settle();
    expect(mockSeenBy).not.toHaveBeenCalled();
    h.unmount();
  });

  it('a refusal (not the sender) is an error that is not retried', async () => {
    mockSeenBy.mockRejectedValue(new ApiError(403, 'forbidden'));
    const h = seenBy('seen');
    await settle();
    expect(h.get().isError).toBe(true);
    expect(mockSeenBy).toHaveBeenCalledTimes(1);
    h.unmount();
  });

  it('an older server: the Seen list comes from per-reader receipts, the Not Seen list is reported unavailable (never guessed)', async () => {
    mockSeenBy.mockRejectedValue(notFound());
    mockLegacy.mockResolvedValue([{ messageId: uuid(1), readerId: uuid(110), readerName: 'Priya', readAt: '2026-10-12T09:00:00.000Z' }, { messageId: uuid(2), readerId: uuid(111), readerName: 'Other msg', readAt: '' }]);
    const seen = seenBy('seen');
    const unseen = seenBy('unseen');
    await settle();
    expect(seen.get().members.map((m) => m.name)).toEqual(['Priya']);
    expect(seen.get().legacy).toBe(true);
    expect(unseen.get().members).toEqual([]);
    expect(unseen.get().legacy).toBe(true);
    seen.unmount();
    unseen.unmount();
  });
});
