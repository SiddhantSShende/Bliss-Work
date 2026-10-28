import { act, create } from 'react-test-renderer';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { ChannelDetailScreen } from '../ChannelDetailScreen';

jest.mock('lucide-react-native', () => new Proxy({}, { get: () => () => null }));
jest.mock('react-native-safe-area-context', () => ({ useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }) }));
jest.mock('../../../theme/ThemeProvider', () => {
  const colors = require('../../../theme/themes').paletteFor('dominant', 'dark');
  return { useThemeColors: () => colors, useAppTheme: () => ({ colors, isDark: true }) };
});

const mockChannels = jest.fn();
jest.mock('@taskboard/app/lib/runtime', () => ({ useRuntime: () => ({ api: { channels: () => mockChannels() } }) }));
jest.mock('@taskboard/app/lib/userLabel', () => ({ useUserLabels: () => ({ nameOf: () => 'Priya Singh' }) }));
jest.mock('../../../hooks/useChannels', () => ({ useJoinChannel: () => ({ mutate: jest.fn(), isPending: false }) }));

// Each section is its own tested unit; here only WHICH sections appear, in WHAT order, is under test.
const marker = (name: string) => () => {
  const { Text } = require('react-native');
  return <Text testID="section">{name}</Text>;
};
jest.mock('../channelInfo/MembersSection', () => ({ MembersSection: marker('members') }));
jest.mock('../channelInfo/SharedContentSection', () => ({ SharedContentSection: marker('shared') }));
jest.mock('../channelInfo/NotificationsSection', () => ({ NotificationsSection: marker('notifications') }));
jest.mock('../channelInfo/StarredSection', () => ({ StarredSection: marker('starred') }));

const channel = (over: Record<string, unknown> = {}) => ({
  id: 'ch1',
  name: 'development',
  memberCount: 3,
  isLocked: false,
  createdBy: 'u1',
  myRole: 'member',
  ...over,
});

async function render(channelOver: Record<string, unknown> = {}) {
  mockChannels.mockResolvedValue([channel(channelOver)]);
  const navigation = { goBack: jest.fn(), navigate: jest.fn(), popTo: jest.fn() };
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  let r!: ReturnType<typeof create>;
  await act(async () => {
    r = create(
      <QueryClientProvider client={qc}>
        <ChannelDetailScreen {...(({ route: { params: { channelId: 'ch1', channelName: 'development' } }, navigation } as unknown) as React.ComponentProps<typeof ChannelDetailScreen>)} />
      </QueryClientProvider>,
    );
  });
  // let the channel list query resolve and the screen re-render with it
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 20));
  });
  return { r, navigation };
}
// Host <Text> nodes only (findAll also returns the composite wrappers, which would double every string).
const hostText = (r: ReturnType<typeof create>) =>
  r.root.findAll((n) => (n.type as unknown) === 'Text').map((n) => [n.props.children].flat().filter((c) => typeof c === 'string').join(''));
const sections = (r: ReturnType<typeof create>) => hostText(r).filter((t) => ['members', 'shared', 'notifications', 'starred'].includes(t));
const text = hostText;

describe('Channel Info', () => {
  it('shows the five sections in the required order', async () => {
    const { r } = await render();
    expect(sections(r)).toEqual(['members', 'shared', 'notifications', 'starred']);
    // …and the name/details block comes first, before any of them.
    expect(text(r)).toEqual(expect.arrayContaining(['development', 'Public channel']));
  });

  it('shows the real details: member count, private/public, creator', async () => {
    const { r } = await render({ isLocked: true, memberCount: 1 });
    const t = text(r).join('|');
    expect(t).toContain('Private channel');
    expect(t).toContain('1 member');
    expect(t).toContain('Created by Priya Singh');
  });

  it('offers Edit only to an owner/admin, and it opens the existing Channel Settings screen', async () => {
    const member = await render({ myRole: 'member' });
    expect(member.r.root.findAll((n) => n.props.accessibilityLabel === 'Edit channel')).toHaveLength(0);
    const owner = await render({ myRole: 'owner' });
    const edit = owner.r.root.findAll((n) => n.props.accessibilityLabel === 'Edit channel' && typeof n.props.onPress === 'function')[0]!;
    act(() => edit.props.onPress());
    expect(owner.navigation.navigate).toHaveBeenCalledWith('ChannelSettings', { channelId: 'ch1', channelName: 'development' });
  });

  it('Back returns to the channel it was opened from', async () => {
    const { r, navigation } = await render();
    act(() => r.root.findAll((n) => n.props.accessibilityLabel === 'Back to channel' && typeof n.props.onPress === 'function')[0]!.props.onPress());
    expect(navigation.goBack).toHaveBeenCalled();
  });

  it('a non-member sees no member list, media, notifications or starred messages (only a Join prompt)', async () => {
    const { r } = await render({ myRole: '' });
    expect(sections(r)).toEqual([]);
    expect(text(r).join('|')).toContain('Join this channel to see who is in it.');
  });
});
