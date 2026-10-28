import { act, create } from 'react-test-renderer';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { MembersScreen } from '../MembersScreen';

jest.mock('uuid', () => ({ v4: () => 'test-uuid' }));
jest.mock('expo-blur', () => ({ BlurView: () => null }));
jest.mock('expo-linear-gradient', () => ({ LinearGradient: () => null }));
jest.mock('lucide-react-native', () => new Proxy({}, { get: () => () => null }));
jest.mock('react-native-safe-area-context', () => ({ useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }) }));
jest.mock('../../../theme/ThemeProvider', () => {
  const colors = require('../../../theme/themes').paletteFor('dominant', 'dark');
  return { useThemeColors: () => colors, useAppTheme: () => ({ colors, isDark: true }) };
});

const mockDirectory = jest.fn();
jest.mock('@taskboard/app/lib/runtime', () => ({ useRuntime: () => ({ api: { directory: () => mockDirectory() } }) }));
jest.mock('@taskboard/app/store/session', () => ({
  useSession: (select: (s: { user: { id: string } }) => unknown) => select({ user: { id: 'me' } }),
}));
jest.mock('../../../hooks/useIsOrgAdmin', () => ({ useIsOrgAdmin: () => false }));
jest.mock('../../../hooks/useMemberRoster', () => ({ useMemberRoster: () => ({ members: {}, activityById: new Map() }) }));
jest.mock('../../../hooks/usePresence', () => ({ usePresence: () => new Set<string>() }));
const mockOpenDm = jest.fn();
jest.mock('../../../hooks/useOpenDirectMessage', () => ({ useOpenDirectMessage: () => ({ open: mockOpenDm }) }));

const user = (id: string, over: Record<string, unknown> = {}) => ({
  id, username: id, email: `${id}@x.io`, displayName: id.toUpperCase(), roles: ['member'], ...over,
});

async function render() {
  const navigation = { goBack: jest.fn(), navigate: jest.fn(), getParent: () => undefined };
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: 0 } } });
  let r!: ReturnType<typeof create>;
  await act(async () => {
    r = create(
      <QueryClientProvider client={qc}>
        <MembersScreen {...(({ navigation } as unknown) as React.ComponentProps<typeof MembersScreen>)} />
      </QueryClientProvider>,
    );
  });
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 10));
  });
  return { r, navigation };
}
const texts = (r: ReturnType<typeof create>) =>
  r.root.findAll((n) => (n.type as unknown) === 'Text').map((n) => [n.props.children].flat().filter((c) => typeof c === 'string').join(''));
const rowTexts = (n: { findAll: (p: (x: any) => boolean) => any[] }) =>
  n.findAll((x) => (x.type as unknown) === 'Text').map((x) => [x.props.children].flat().filter((c: unknown) => typeof c === 'string').join(''));
const typeInSearch = async (r: ReturnType<typeof create>, value: string) => {
  const input = r.root.find((n) => (n.type as unknown) === 'TextInput');
  await act(async () => {
    input.props.onChangeText(value);
  });
};

beforeEach(() => {
  mockDirectory.mockReset();
  mockOpenDm.mockReset();
});

describe('Members (non-admin directory list)', () => {
  it('lists the signed-in user — once, first, tagged (You) — together with the other members', async () => {
    mockDirectory.mockResolvedValue([user('rahul'), user('me', { displayName: 'Mayank Sharma' }), user('asha')]);
    const { r } = await render();
    const t = texts(r);
    expect(t.filter((x) => x.startsWith('Mayank Sharma'))).toEqual(['Mayank Sharma (You)']);
    expect(t.indexOf('Mayank Sharma (You)')).toBeLessThan(t.indexOf('RAHUL'));
    expect(t).toEqual(expect.arrayContaining(['RAHUL', 'ASHA']));
  });

  it('opening your own row goes to My Profile, and offers no message button for yourself', async () => {
    mockDirectory.mockResolvedValue([user('me', { displayName: 'Mayank Sharma' }), user('rahul')]);
    const { r, navigation } = await render();
    const mine = r.root.find((n) => n.props.accessibilityLabel === 'Open my profile');
    expect(rowTexts(mine)).toEqual(expect.arrayContaining(['Mayank Sharma (You)']));
    act(() => mine.props.onPress());
    expect(navigation.navigate).toHaveBeenCalledWith('Profile');
    // exactly one tappable message shortcut — Rahul's, not mine
    const labels = new Set(r.root.findAll((n) => typeof n.props.accessibilityLabel === 'string' && n.props.accessibilityLabel.startsWith('Message ')).map((n) => n.props.accessibilityLabel));
    expect([...labels]).toEqual(['Message RAHUL']);
    act(() => r.root.find((n) => n.props.accessibilityLabel === 'Message RAHUL' && typeof n.props.onPress === 'function').props.onPress());
    expect(mockOpenDm).toHaveBeenCalledWith('rahul');
  });

  it('search still finds other members, and finds you by your own name', async () => {
    mockDirectory.mockResolvedValue([user('me', { displayName: 'Mayank Sharma' }), user('rahul'), user('asha')]);
    const { r } = await render();
    await typeInSearch(r, 'rah');
    expect(texts(r)).toContain('RAHUL');
    expect(texts(r).some((x) => x.startsWith('Mayank'))).toBe(false);
    await typeInSearch(r, 'mayank');
    expect(texts(r)).toContain('Mayank Sharma (You)');
    expect(texts(r)).not.toContain('RAHUL');
  });

  it('copes with a member that has no display name and no avatar', async () => {
    mockDirectory.mockResolvedValue([user('me', { displayName: '', username: 'mayank', avatarUrl: undefined })]);
    const { r } = await render();
    expect(texts(r).some((x) => x.includes('(You)'))).toBe(true);
  });

  it('shows a load error with Retry instead of an empty list', async () => {
    mockDirectory.mockRejectedValueOnce(new Error('offline')).mockResolvedValueOnce([user('me')]);
    const { r } = await render();
    expect(texts(r)).toEqual(expect.arrayContaining(["Couldn't load members", 'Retry']));
    const retry = r.root.find((n) => n.props.accessibilityRole === 'button' && rowTexts(n).includes('Retry'));
    await act(async () => {
      retry.props.onPress();
      await new Promise((resolve) => setTimeout(resolve, 10));
    });
    expect(mockDirectory).toHaveBeenCalledTimes(2);
    expect(texts(r).some((x) => x.includes('(You)'))).toBe(true);
  });
});
