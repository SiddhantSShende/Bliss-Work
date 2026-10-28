import { act, create, type ReactTestInstance } from 'react-test-renderer';
import { Bell, Mail, MessageCircle, CheckSquare, Video } from 'lucide-react-native';
import { HomeHeader, OrgCard, OverviewCard, QuickActionsCard, RecentActivityCard, type OverviewRow, type QuickAction } from '../HomeSections';
import type { ActivityItem } from '../../../lib/recentActivity';

// Icons are tagged Views so a test can tell which one was drawn.
jest.mock('lucide-react-native', () => {
  const { View } = require('react-native');
  return new Proxy({}, { get: (_t, name: string) => (p: { color?: string }) => <View testID={`icon:${name}`} color={p.color} /> });
});
jest.mock('../../../theme/ThemeProvider', () => ({
  useAppTheme: () => ({ isDark: true }),
  useThemeColors: () => require('../../../theme/themes').paletteFor('mossVelvet', 'dark'),
}));
// Blur is native; the structure is what is under test.
jest.mock('../../../components/glass/GlassSurface', () => {
  const { View } = require('react-native');
  return { GlassSurface: ({ children, style }: { children?: unknown; style?: unknown }) => <View style={style as never}>{children as never}</View> };
});
jest.mock('../../../components/Logo', () => {
  const { View } = require('react-native');
  return { Logo: () => <View testID="logo" /> };
});
jest.mock('../../../components/Avatar', () => {
  const { View } = require('react-native');
  return { Avatar: ({ name, src }: { name: string; src?: string | null }) => <View testID="avatar" name={name} src={src ?? null} /> };
});

let r!: ReturnType<typeof create>;
const show = (el: React.ReactElement) => act(() => void (r = create(el)));
afterEach(() => act(() => r?.unmount()));

const flat = (n: ReactTestInstance) => Object.assign({}, ...[n.props.style].flat(3).filter(Boolean)) as Record<string, any>;
const texts = () => r.root.findAll((n) => (n.type as unknown) === 'Text').map((n) => [n.props.children].flat(5).filter((c) => typeof c === 'string' || typeof c === 'number').join(''));
const byLabel = (label: string | RegExp) =>
  r.root.findAll((n) => typeof n.props.onPress === 'function' && (typeof label === 'string' ? n.props.accessibilityLabel === label : label.test(n.props.accessibilityLabel ?? '')));
const press = (n: ReactTestInstance) => act(() => n.props.onPress());
const icons = () => r.root.findAll((n) => typeof n.type === 'string' && typeof n.props.testID === 'string' && n.props.testID.startsWith('icon:')).map((n) => n.props.testID);

describe('HomeHeader', () => {
  it('shows the app icon and the two-tone wordmark: "Bliss" in the text colour, "Work" in the accent', () => {
    const colors = require('../../../theme/themes').paletteFor('mossVelvet', 'dark');
    show(<HomeHeader unread={0} onBell={jest.fn()} />);
    expect(r.root.findAll((n) => typeof n.type === 'string' && n.props.testID === 'logo')).toHaveLength(1);
    const word = r.root.findAll((n) => (n.type as unknown) === 'Text' && n.props.children?.[0] === 'Bliss')[0]!;
    expect(flat(word).color).toBe(colors.fg);
    const work = word.findAll((n) => (n.type as unknown) === 'Text' && n.props.children === 'Work')[0]!;
    expect(flat(work).color).toBe(colors.accent);
    expect(colors.accent).toBe('#A3E635');
  });

  it('has a bell that opens notifications and tells the screen reader how many are unread', () => {
    const onBell = jest.fn();
    show(<HomeHeader unread={3} onBell={onBell} />);
    expect(icons()).toContain('icon:Bell');
    const [bell] = byLabel('Notifications, 3 unread');
    press(bell!);
    expect(onBell).toHaveBeenCalledTimes(1);
  });

  it('draws the count badge only when something is unread, capped at 99+', () => {
    show(<HomeHeader unread={0} onBell={jest.fn()} />);
    expect(texts()).not.toContain('0');
    expect(byLabel('Notifications')).toHaveLength(1);
    act(() => r.update(<HomeHeader unread={7} onBell={jest.fn()} />));
    expect(texts()).toContain('7');
    act(() => r.update(<HomeHeader unread={250} onBell={jest.fn()} />));
    expect(texts()).toContain('99+');
  });
});

describe('OrgCard', () => {
  it('shows the real organization name and subtitle, and calls back on press', () => {
    const onPress = jest.fn();
    show(<OrgCard name="Acme Robotics" subtitle="3 organizations" canSwitch onPress={onPress} />);
    expect(texts()).toEqual(expect.arrayContaining(['Acme Robotics', '3 organizations']));
    press(byLabel('Switch organization. Current: Acme Robotics')[0]!);
    expect(onPress).toHaveBeenCalledTimes(1);
  });

  it('has the dropdown cue and the arrow only when there is more than one organization to switch between', () => {
    show(<OrgCard name="Solo" subtitle="1 organization" canSwitch={false} onPress={jest.fn()} />);
    expect(icons()).not.toContain('icon:ChevronDown');
    expect(icons()).toContain('icon:ChevronRight');
    expect(byLabel('Workspace Solo')).toHaveLength(1);
    act(() => r.update(<OrgCard name="Solo" subtitle="2 organizations" canSwitch onPress={jest.fn()} />));
    expect(icons()).toContain('icon:ChevronDown');
  });
});

describe('OverviewCard', () => {
  const rows = (): OverviewRow[] =>
    [
      ['unread', MessageCircle, 'Unread Messages', 'Chats and channels', '03', '3'],
      ['tasks', CheckSquare, 'Pending Tasks', 'Assigned to you', '12', '12'],
      ['meetings', Video, 'Meetings Today', 'Scheduled', '–', 'loading'],
      ['mail', Mail, 'New Mail', 'In your inbox', '99+', 'more than 99'],
    ].map(([key, icon, title, subtitle, count, spoken]) => ({ key, icon, title, subtitle, count, spoken, onPress: jest.fn() }) as OverviewRow);

  it('is one card with the title, the date chip and four rows in order, each with its figure', () => {
    show(<OverviewCard date="Oct 15, Wed" rows={rows()} />);
    const t = texts();
    expect(t).toContain("Today's Overview");
    expect(t).toContain('Oct 15, Wed');
    const order = ['Unread Messages', 'Pending Tasks', 'Meetings Today', 'New Mail'].map((s) => t.indexOf(s));
    expect(order.every((i) => i >= 0)).toBe(true);
    expect(order).toEqual([...order].sort((a, b) => a - b));
    expect(t).toEqual(expect.arrayContaining(['03', '12', '–', '99+']));
    expect(icons().filter((i) => i === 'icon:ChevronRight')).toHaveLength(4);
  });

  it('each row opens its own destination — not a neighbour\'s', () => {
    const rs = rows();
    show(<OverviewCard date="d" rows={rs} />);
    rs.forEach((row, i) => {
      press(byLabel(`${row.title}: ${row.spoken}`)[0]!);
      rs.forEach((other, j) => expect(other.onPress).toHaveBeenCalledTimes(j <= i ? 1 : 0));
    });
  });

  it('tells a screen reader the figure in words', () => {
    show(<OverviewCard date="d" rows={rows()} />);
    expect(byLabel('Meetings Today: loading')).toHaveLength(1);
    expect(byLabel('New Mail: more than 99')).toHaveLength(1);
  });
});

describe('QuickActionsCard', () => {
  const actions = (): QuickAction[] => [
    { key: 'mail', icon: Mail, label: 'Mail', onPress: jest.fn() },
    { key: 'meeting', icon: Video, label: 'Meeting', onPress: jest.fn() },
    { key: 'chat', icon: MessageCircle, label: 'Chat', onPress: jest.fn() },
    { key: 'task', icon: CheckSquare, label: 'Task', onPress: jest.fn() },
  ];

  it('shows the four actions in order, with their icons and a divider between neighbours only', () => {
    show(<QuickActionsCard actions={actions()} />);
    const t = texts();
    expect(t.filter((s) => ['Mail', 'Meeting', 'Chat', 'Task'].includes(s))).toEqual(['Mail', 'Meeting', 'Chat', 'Task']);
    expect(t).toContain('Quick Actions');
    expect(icons().filter((i) => ['icon:Mail', 'icon:Video', 'icon:MessageCircle', 'icon:CheckSquare'].includes(i))).toEqual([
      'icon:Mail', 'icon:Video', 'icon:MessageCircle', 'icon:CheckSquare',
    ]);
    const dividers = r.root.findAll((n) => (n.type as unknown) === 'View' && flat(n).width != null && flat(n).height === 64 && flat(n).width < 2);
    expect(dividers).toHaveLength(3);
  });

  it('each action runs its own handler', () => {
    const as = actions();
    show(<QuickActionsCard actions={as} />);
    press(byLabel('Chat')[0]!);
    expect(as.map((a) => (a.onPress as jest.Mock).mock.calls.length)).toEqual([0, 0, 1, 0]);
    press(byLabel('Mail')[0]!);
    expect(as.map((a) => (a.onPress as jest.Mock).mock.calls.length)).toEqual([1, 0, 1, 0]);
  });
});

describe('RecentActivityCard', () => {
  const item = (over: Partial<ActivityItem> = {}): ActivityItem => ({
    key: 'k1', actorId: 'u1', actorName: 'Asha Rao', description: 'lunch?', at: new Date(Date.now() - 2 * 3_600_000).toISOString(), atMs: Date.now() - 2 * 3_600_000,
    fresh: false, target: { kind: 'chat', conversationId: 'c1', peerId: 'u1', peerName: 'Asha Rao' }, ...over,
  });
  const base = { loading: false, failed: false, onRetry: jest.fn(), avatarOf: () => null, onOpen: jest.fn() };
  const dots = () => r.root.findAll((n) => (n.type as unknown) === 'View' && flat(n).width === 8 && flat(n).height === 8 && flat(n).borderRadius === 4);

  it('shows who, what and when for each row, with the person\'s avatar', () => {
    show(<RecentActivityCard {...base} items={[item(), item({ key: 'k2', actorId: 'u2', actorName: 'Ravi', description: '#ops: deploy done' })]} avatarOf={(id) => (id === 'u1' ? 'https://x/a.png' : undefined)} />);
    const t = texts();
    expect(t).toEqual(expect.arrayContaining(['Recent Activity', 'Asha Rao', 'lunch?', 'Ravi', '#ops: deploy done', '2h ago']));
    const avatars = r.root.findAllByProps({ testID: 'avatar' }).filter((n) => typeof n.type === 'string');
    expect(avatars.map((a) => [a.props.name, a.props.src])).toEqual([['Asha Rao', 'https://x/a.png'], ['Ravi', null]]);
  });

  it('puts the time in a column of its own so a long description cannot run under it', () => {
    show(<RecentActivityCard {...base} items={[item({ description: 'x '.repeat(200) })]} />);
    const time = r.root.findAll((n) => (n.type as unknown) === 'Text' && n.props.children === '2h ago')[0]!;
    const desc = r.root.findAll((n) => (n.type as unknown) === 'Text' && typeof n.props.children === 'string' && n.props.children.startsWith('x x'))[0]!;
    expect(desc.parent).not.toBe(time.parent);
    expect(desc.props.numberOfLines).toBe(2);
  });

  it('marks only new items with the indicator dot, and separates rows with dividers', () => {
    show(<RecentActivityCard {...base} items={[item({ actorName: 'A', fresh: true }), item({ key: 'k2', actorName: 'B', fresh: false }), item({ key: 'k3', actorName: 'C', fresh: true })]} />);
    expect(dots()).toHaveLength(2);
    // Pressable styles are functions of the pressed state.
    const rowStyle = (n: ReactTestInstance) => Object.assign({}, ...[typeof n.props.style === 'function' ? n.props.style({ pressed: false }) : n.props.style].flat(3).filter(Boolean)) as Record<string, any>;
    const rows = r.root.findAll((n) => typeof n.type === 'string' && typeof n.props.onPress === 'function' || (typeof n.props.onPress === 'function' && typeof n.props.style === 'function'));
    const uniqueRows = rows.filter((n, i, all) => all.findIndex((m) => m.props.accessibilityLabel === n.props.accessibilityLabel) === i);
    expect(uniqueRows).toHaveLength(3);
    expect(uniqueRows.map((n) => (rowStyle(n).borderTopWidth ?? 0) > 0)).toEqual([false, true, true]);
    expect(byLabel(/, new$/)).toHaveLength(2);
  });

  it('opens the item that was tapped', () => {
    const onOpen = jest.fn();
    const a = item({ key: 'a', actorName: 'Asha Rao' });
    const b = item({ key: 'b', actorName: 'Ravi' });
    show(<RecentActivityCard {...base} items={[a, b]} onOpen={onOpen} />);
    press(byLabel(/^Ravi,/)[0]!);
    expect(onOpen).toHaveBeenCalledWith(b);
    expect(onOpen).toHaveBeenCalledTimes(1);
  });

  it('shows a loading state while nothing has arrived yet', () => {
    show(<RecentActivityCard {...base} items={[]} loading />);
    expect(texts()).toContain('Loading activity...');
  });

  it('shows the rows instead of the spinner once any have arrived, even if a refetch is running', () => {
    show(<RecentActivityCard {...base} items={[item()]} loading />);
    expect(texts()).not.toContain('Loading activity...');
    expect(texts()).toContain('Asha Rao');
  });

  it('shows an error with a working Retry when every source failed', () => {
    const onRetry = jest.fn();
    show(<RecentActivityCard {...base} items={[]} failed error={new Error('boom')} onRetry={onRetry} />);
    expect(texts()).toContain('Unable to load activity');
    const retry = r.root.findAll((n) => typeof n.props.onPress === 'function' && n.props.accessibilityRole === 'button')[0]!;
    press(retry);
    expect(onRetry).toHaveBeenCalledTimes(1);
  });

  it('shows an honest empty state when there is simply nothing', () => {
    show(<RecentActivityCard {...base} items={[]} />);
    expect(texts()).toContain('No recent activity');
    expect(texts()).not.toContain('Unable to load activity');
  });

  it('prefers the rows over an error when only some sources failed', () => {
    show(<RecentActivityCard {...base} items={[item()]} failed />);
    expect(texts()).not.toContain('Unable to load activity');
    expect(texts()).toContain('Asha Rao');
  });
});
