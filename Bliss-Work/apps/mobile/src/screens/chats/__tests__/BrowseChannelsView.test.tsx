import { act, create } from 'react-test-renderer';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { BrowseChannelsView } from '../BrowseChannelsView';

jest.mock('uuid', () => ({ v4: () => 'test-uuid' }));
jest.mock('lucide-react-native', () => new Proxy({}, { get: () => () => null }));
jest.mock('../../../theme/ThemeProvider', () => {
  const colors = require('../../../theme/themes').paletteFor('dominant', 'dark');
  return { useThemeColors: () => colors, useAppTheme: () => ({ colors, isDark: true }) };
});

const mockOpen = jest.fn();
const mockJoin = jest.fn();
jest.mock('@taskboard/app/lib/runtime', () => ({
  useRuntime: () => ({ api: { openChannels: (o: unknown) => mockOpen(o), joinChannel: (id: string) => mockJoin(id) } }),
}));

const channel = (n: number, over: Record<string, unknown> = {}) => ({
  id: `ch${n}`, name: `channel-${n}`, memberCount: n, isLocked: false, createdBy: 'u1', myRole: '', ...over,
});

async function render(query = '') {
  const navigation = { navigate: jest.fn() };
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: 0 }, mutations: { retry: false, gcTime: 0 } } });
  const spy = jest.spyOn(qc, 'invalidateQueries');
  let r!: ReturnType<typeof create>;
  await act(async () => {
    r = create(
      <QueryClientProvider client={qc}>
        <BrowseChannelsView navigation={navigation} query={query} />
      </QueryClientProvider>,
    );
  });
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 10));
  });
  return { r, navigation, spy };
}
const hostText = (r: ReturnType<typeof create>) =>
  r.root.findAll((n) => (n.type as unknown) === 'Text').map((n) => [n.props.children].flat().filter((c) => typeof c === 'string' || typeof c === 'number').join(''));

beforeEach(() => {
  mockOpen.mockReset();
  mockJoin.mockReset();
});

describe('BrowseChannelsView', () => {
  it('lists the real open channels the server returned, with member counts', async () => {
    mockOpen.mockResolvedValue([channel(1), channel(2)]);
    const { r } = await render();
    expect(mockOpen).toHaveBeenCalledWith({ limit: 50, offset: 0 });
    const t = hostText(r);
    expect(t).toEqual(expect.arrayContaining(['channel-1', 'channel-2', '1 member', '2 members']));
  });

  it('says so when there is nothing to join (no fake rows)', async () => {
    mockOpen.mockResolvedValue([]);
    const { r } = await render();
    expect(hostText(r)).toEqual(expect.arrayContaining(['No open channels to join']));
  });

  it('shows an error with Retry when the directory fails, and Retry asks again', async () => {
    mockOpen.mockRejectedValueOnce(new Error('boom')).mockResolvedValueOnce([channel(7)]);
    const { r } = await render();
    expect(hostText(r)).toEqual(expect.arrayContaining(["Couldn't load open channels", 'Retry']));
    const retry = r.root.find((n) => n.props.accessibilityRole === 'button' && hostTextOf(n).includes('Retry'));
    await act(async () => {
      retry.props.onPress();
      await new Promise((resolve) => setTimeout(resolve, 10));
    });
    expect(mockOpen).toHaveBeenCalledTimes(2);
    expect(hostText(r)).toContain('channel-7');
  });

  it('filters the loaded rows by the search text', async () => {
    mockOpen.mockResolvedValue([channel(1, { name: 'design' }), channel(2, { name: 'ops' })]);
    const { r } = await render('des');
    const t = hostText(r);
    expect(t).toContain('design');
    expect(t).not.toContain('ops');
  });

  it('Join calls the join API, opens the channel, and refreshes the directory', async () => {
    mockOpen.mockResolvedValue([channel(1, { name: 'design' })]);
    mockJoin.mockResolvedValue(undefined);
    const { r, navigation, spy } = await render();
    const join = r.root.find((n) => typeof n.props.onPress === 'function' && hostTextOf(n).includes('Join'));
    await act(async () => {
      join.props.onPress();
      await new Promise((resolve) => setTimeout(resolve, 10));
    });
    expect(mockJoin).toHaveBeenCalledWith('ch1');
    expect(navigation.navigate).toHaveBeenCalledWith('ChannelConversation', { channelId: 'ch1', channelName: 'design' });
    expect(spy).toHaveBeenCalledWith({ queryKey: ['openChannels'] });
    expect(spy).toHaveBeenCalledWith({ queryKey: ['channels'] });
  });

  it('a refused Join stays on the list and shows the reason', async () => {
    const alert = jest.spyOn(require('react-native').Alert, 'alert').mockImplementation(() => undefined);
    mockOpen.mockResolvedValue([channel(1, { name: 'design' })]);
    mockJoin.mockRejectedValue(new Error('forbidden'));
    const { r, navigation } = await render();
    const join = r.root.find((n) => typeof n.props.onPress === 'function' && hostTextOf(n).includes('Join'));
    await act(async () => {
      join.props.onPress();
      await new Promise((resolve) => setTimeout(resolve, 10));
    });
    expect(navigation.navigate).not.toHaveBeenCalled();
    expect(alert).toHaveBeenCalledWith("Couldn't join #design", expect.stringContaining('orbidden'));
    alert.mockRestore();
  });
});

function hostTextOf(node: { findAll: (p: (n: any) => boolean) => any[] }): string {
  return node
    .findAll((n) => (n.type as unknown) === 'Text')
    .map((n) => [n.props.children].flat().filter((c: unknown) => typeof c === 'string').join(''))
    .join('|');
}
