import { Alert } from 'react-native';
import { act, create } from 'react-test-renderer';
import { HIGHLIGHT_MS, MAX_JUMP_PAGES, useJumpToMessage } from '../useJumpToMessage';

type Row = { id: string };
const rows = (...ids: string[]): Row[] => ids.map((id) => ({ id }));

interface Props {
  focus?: string;
  list: Row[];
  hasNextPage?: boolean;
  fetching?: boolean;
  loading?: boolean;
  searchOpen?: boolean;
}

function setup(initial: Props) {
  const scrollToIndex = jest.fn();
  const scrollToOffset = jest.fn();
  const listRef = { current: { scrollToIndex, scrollToOffset } } as never;
  const fetchNextPage = jest.fn();
  const clearFocus = jest.fn();
  const closeSearch = jest.fn();
  let out!: ReturnType<typeof useJumpToMessage<Row>>;
  const Probe = (p: Props) => {
    out = useJumpToMessage<Row>({
      focusMessageId: p.focus, listData: p.list, listRef, isLoading: p.loading ?? false, hasNextPage: p.hasNextPage ?? false,
      isFetchingNextPage: p.fetching ?? false, fetchNextPage, clearFocus, searchOpen: p.searchOpen, closeSearch, notFoundMessage: 'That message is no longer in this channel.',
    });
    return null;
  };
  let r!: ReturnType<typeof create>;
  act(() => {
    r = create(<Probe {...initial} />);
  });
  return {
    update: (p: Props) => act(() => r.update(<Probe {...p} />)),
    get: () => out,
    scrollToIndex, scrollToOffset, fetchNextPage, clearFocus, closeSearch,
    unmount: () => act(() => r.unmount()),
  };
}
const tick = (ms: number) => act(async () => { jest.advanceTimersByTime(ms); });

beforeEach(() => {
  jest.useFakeTimers();
  jest.spyOn(Alert, 'alert').mockImplementation(() => undefined);
});
afterEach(() => {
  jest.useRealTimers();
  jest.restoreAllMocks();
});

describe('useJumpToMessage', () => {
  it('scrolls to the message when it is already loaded, tints it, then lets the tint go', async () => {
    const h = setup({ focus: 'm3', list: rows('m5', 'm4', 'm3', 'm2') });
    await tick(200);
    expect(h.scrollToIndex).toHaveBeenCalledWith({ index: 2, animated: true, viewPosition: 0.5 });
    expect(h.get().highlightId).toBe('m3');
    expect(h.clearFocus).toHaveBeenCalledTimes(1);
    await tick(HIGHLIGHT_MS + 50);
    expect(h.get().highlightId).toBeNull();
    h.unmount();
  });

  it('does nothing when there is no target, or while the list is still loading', async () => {
    const a = setup({ list: rows('m1') });
    await tick(1000);
    expect(a.scrollToIndex).not.toHaveBeenCalled();
    a.unmount();
    const b = setup({ focus: 'm1', list: rows('m1'), loading: true });
    await tick(1000);
    expect(b.scrollToIndex).not.toHaveBeenCalled();
    b.unmount();
  });

  it('loads older pages until the message appears, then goes to it', async () => {
    const h = setup({ focus: 'old', list: rows('m5', 'm4'), hasNextPage: true });
    expect(h.fetchNextPage).toHaveBeenCalledTimes(1);
    h.update({ focus: 'old', list: rows('m5', 'm4'), hasNextPage: true, fetching: true });
    expect(h.fetchNextPage).toHaveBeenCalledTimes(1); // still fetching: not asked again
    h.update({ focus: 'old', list: rows('m5', 'm4', 'm3'), hasNextPage: true });
    expect(h.fetchNextPage).toHaveBeenCalledTimes(2);
    h.update({ focus: 'old', list: rows('m5', 'm4', 'm3', 'old'), hasNextPage: true });
    await tick(200);
    expect(h.scrollToIndex).toHaveBeenCalledWith(expect.objectContaining({ index: 3 }));
    expect(Alert.alert).not.toHaveBeenCalled();
    h.unmount();
  });

  it('when the history runs out without it, says so, clears the target, and does not crash', async () => {
    const h = setup({ focus: 'gone', list: rows('m2', 'm1'), hasNextPage: false });
    expect(Alert.alert).toHaveBeenCalledWith('Message not found', 'That message is no longer in this channel.');
    expect(h.clearFocus).toHaveBeenCalledTimes(1);
    expect(h.scrollToIndex).not.toHaveBeenCalled();
    h.unmount();
  });

  it('gives up after the page limit instead of paging forever', async () => {
    let list = rows('m0');
    const h = setup({ focus: 'never', list, hasNextPage: true });
    for (let i = 1; i <= MAX_JUMP_PAGES + 3; i++) {
      list = [...list, ...rows(`m${i}`)];
      h.update({ focus: 'never', list, hasNextPage: true });
    }
    expect(h.fetchNextPage).toHaveBeenCalledTimes(MAX_JUMP_PAGES);
    expect(Alert.alert).toHaveBeenCalledTimes(1);
    h.unmount();
  });

  it('a new target starts counting pages afresh', async () => {
    const h = setup({ focus: 'a', list: rows('m1'), hasNextPage: true });
    h.update({ focus: undefined, list: rows('m1'), hasNextPage: true });
    h.update({ focus: 'b', list: rows('m1', 'm2'), hasNextPage: true });
    expect(h.fetchNextPage).toHaveBeenCalledTimes(2);
    h.unmount();
  });

  it('closes an open search first (its filter would hide the target) and waits', async () => {
    const h = setup({ focus: 'm1', list: rows('m1'), searchOpen: true });
    expect(h.closeSearch).toHaveBeenCalledTimes(1);
    await tick(500);
    expect(h.scrollToIndex).not.toHaveBeenCalled();
    h.update({ focus: 'm1', list: rows('m1'), searchOpen: false });
    await tick(200);
    expect(h.scrollToIndex).toHaveBeenCalled();
    h.unmount();
  });

  it('leaving the screen before the scroll cancels it', async () => {
    const h = setup({ focus: 'm1', list: rows('m1') });
    h.unmount();
    await tick(1000);
    expect(h.scrollToIndex).not.toHaveBeenCalled();
  });

  it('a row that is not measured yet: jumps near it and retries', async () => {
    const h = setup({ focus: 'x', list: rows('m1') });
    h.get().onScrollToIndexFailed({ index: 40, averageItemLength: 80 });
    expect(h.scrollToOffset).toHaveBeenCalledWith({ offset: 3200, animated: false });
    await tick(250);
    expect(h.scrollToIndex).toHaveBeenCalledWith({ index: 40, animated: true, viewPosition: 0.5 });
    h.unmount();
  });
});
