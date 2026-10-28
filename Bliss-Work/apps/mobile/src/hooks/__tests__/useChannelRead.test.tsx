import { act, create } from 'react-test-renderer';
import { notifyManager, QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { qk } from '../queryKeys';
import { useChannelRead } from '../useChannelRead';

notifyManager.setScheduler((cb) => cb());

const mockMarkRead = jest.fn();
jest.mock('@taskboard/app/lib/runtime', () => ({ useRuntime: () => ({ api: { markChannelRead: (...a: unknown[]) => mockMarkRead(...a) } }) }));

const clients: QueryClient[] = [];
function setup(channelId = 'ch-1', active = true) {
  const qc = new QueryClient({ defaultOptions: { queries: { gcTime: Infinity } } });
  clients.push(qc);
  qc.setQueryData(qk.channels, []);
  let hook!: ReturnType<typeof useChannelRead>;
  let r!: ReturnType<typeof create>;
  const Probe = ({ id, on }: { id: string; on: boolean }) => {
    hook = useChannelRead(id, on);
    return null;
  };
  const tree = (id: string, on: boolean) => (
    <QueryClientProvider client={qc}>
      <Probe id={id} on={on} />
    </QueryClientProvider>
  );
  act(() => {
    r = create(tree(channelId, active));
  });
  const view = (...items: { id: string; seq: number }[]) =>
    act(() => hook.onViewableItemsChanged({ viewableItems: items.map((item) => ({ item, key: item.id, index: 0, isViewable: true })) as never }));
  return {
    qc,
    view,
    get: () => hook,
    rerender: (id: string, on: boolean) => act(() => r.update(tree(id, on))),
    unmount: () => act(() => r.unmount()),
  };
}
const tick = async (ms: number) => {
  await act(async () => {
    jest.advanceTimersByTime(ms);
    await Promise.resolve();
    await Promise.resolve();
  });
};

beforeEach(() => {
  jest.useFakeTimers();
  mockMarkRead.mockReset();
  mockMarkRead.mockResolvedValue(undefined);
});
afterEach(() => {
  clients.splice(0).forEach((c) => c.clear());
  jest.useRealTimers();
});

describe('useChannelRead', () => {
  it('records the highest message that was actually on screen, for THIS channel, once, after a pause', async () => {
    const h = setup('ch-7');
    h.view({ id: 'a', seq: 41 }, { id: 'b', seq: 43 }, { id: 'c', seq: 42 });
    await tick(300);
    expect(mockMarkRead).not.toHaveBeenCalled();
    await tick(500);
    expect(mockMarkRead).toHaveBeenCalledTimes(1);
    expect(mockMarkRead).toHaveBeenCalledWith('ch-7', 43);
    h.unmount();
  });

  it('opening a channel records nothing until messages are viewable (loading, a notification, or a socket event is not reading)', async () => {
    const h = setup();
    await tick(60_000);
    expect(mockMarkRead).not.toHaveBeenCalled();
    h.unmount();
  });

  it('never records an optimistic unsent message (its placeholder seq would mark everything read)', async () => {
    const h = setup();
    h.view({ id: 'temp:abc', seq: Number.MAX_SAFE_INTEGER });
    await tick(2000);
    expect(mockMarkRead).not.toHaveBeenCalled();
    h.view({ id: 'm1', seq: 9 }, { id: 'temp:abc', seq: Number.MAX_SAFE_INTEGER });
    await tick(800);
    expect(mockMarkRead).toHaveBeenCalledWith('ch-1', 9);
    h.unmount();
  });

  it('records nothing while the screen is not focused or the app is backgrounded, and reports what is on screen when they return', async () => {
    const h = setup('ch-1', false);
    h.view({ id: 'm1', seq: 5 });
    await tick(5000);
    expect(mockMarkRead).not.toHaveBeenCalled();
    h.rerender('ch-1', true);
    await tick(800);
    expect(mockMarkRead).toHaveBeenCalledWith('ch-1', 5);
    h.rerender('ch-1', false);
    h.view({ id: 'm2', seq: 6 });
    await tick(5000);
    expect(mockMarkRead).toHaveBeenCalledTimes(1);
    h.unmount();
  });

  it('does not send the same position twice', async () => {
    const h = setup();
    h.view({ id: 'm1', seq: 5 });
    await tick(800);
    h.view({ id: 'm1', seq: 5 });
    await tick(5000);
    h.view({ id: 'm0', seq: 3 });
    await tick(5000);
    expect(mockMarkRead).toHaveBeenCalledTimes(1);
    h.unmount();
  });

  it('refreshes the channel list (its unread badge uses the same cursor) after a position is accepted', async () => {
    const h = setup();
    h.view({ id: 'm1', seq: 5 });
    await tick(800);
    expect(h.qc.getQueryState(qk.channels)?.isInvalidated).toBe(true);
    h.unmount();
  });

  it('a failed send is retried; offline never loses the position', async () => {
    mockMarkRead.mockRejectedValueOnce(new Error('Network request failed')).mockResolvedValue(undefined);
    const h = setup();
    h.view({ id: 'm1', seq: 8 });
    await tick(800);
    expect(mockMarkRead).toHaveBeenCalledTimes(1);
    expect(h.qc.getQueryState(qk.channels)?.isInvalidated).toBe(false); // not acknowledged: nothing refreshed
    await tick(16_000);
    expect(mockMarkRead).toHaveBeenCalledTimes(2);
    expect(mockMarkRead).toHaveBeenLastCalledWith('ch-1', 8);
    h.unmount();
  });

  it('switching channel starts clean: a position from the old channel is never sent for the new one', async () => {
    const h = setup('ch-A');
    h.view({ id: 'a1', seq: 30 });
    await tick(300);
    h.rerender('ch-B', true); // before the debounce ended
    await tick(5000);
    expect(mockMarkRead).not.toHaveBeenCalled();
    h.view({ id: 'b1', seq: 2 });
    await tick(800);
    expect(mockMarkRead).toHaveBeenCalledWith('ch-B', 2);
    h.unmount();
  });

  it('leaving the screen cancels anything pending', async () => {
    const h = setup();
    h.view({ id: 'm1', seq: 5 });
    await tick(300);
    h.unmount();
    await tick(10_000);
    expect(mockMarkRead).not.toHaveBeenCalled();
  });

  it('asks the list to count a message as viewed only after it has really been visible for a moment', () => {
    const h = setup();
    expect(h.get().viewabilityConfig).toEqual({ itemVisiblePercentThreshold: 50, minimumViewTime: 500 });
    expect(h.get().onViewableItemsChanged).toBe(h.get().onViewableItemsChanged); // stable, as FlatList requires
    h.unmount();
  });
});
