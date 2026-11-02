import { act, create, type ReactTestInstance } from 'react-test-renderer';
import { Text } from 'react-native';
import { HomeDashboardScreen } from '../HomeDashboardScreen';

/**
 * Home's layout: header and greeting, the overview, Quick Actions, then Recent Tasks straight below it — and no Recent
 * Activity. The real screen runs over mocked data hooks; the sections that have their own tests are stand-ins that
 * only mark where they sit.
 */
jest.mock('lucide-react-native', () => new Proxy({}, { get: () => () => null }));
jest.mock('react-native-safe-area-context', () => ({ useSafeAreaInsets: () => ({ top: 24, bottom: 16, left: 0, right: 0 }) }));
jest.mock('../../../theme/ThemeProvider', () => ({
  useAppTheme: () => ({ isDark: true }),
  useThemeColors: () => require('../../../theme/themes').paletteFor('mossVelvet', 'dark'),
}));
jest.mock('@taskboard/app/store/session', () => ({ useSession: (sel: (s: { user: unknown }) => unknown) => sel({ user: { id: 'me', displayName: 'Mina Das', orgName: 'Acme' } }) }));
jest.mock('@taskboard/app/lib/userLabel', () => ({ displayNameOf: () => 'x' }));
jest.mock('@taskboard/app/lib/mailView', () => ({ isOutgoing: () => false }), { virtual: true });
jest.mock('../../../components/glass/GlassSurface', () => {
  const { View } = require('react-native');
  return { GlassSurface: ({ children }: { children?: React.ReactNode }) => <View>{children}</View> };
});
jest.mock('../../../components/QueryState', () => {
  const { Text: MockText } = require('react-native');
  return {
    ErrorState: ({ title }: { title: string }) => <MockText>{title}</MockText>,
    LoadingState: ({ label }: { label: string }) => <MockText>{label}</MockText>,
  };
});
jest.mock('../../../components/EmptyState', () => {
  const { Text: MockText } = require('react-native');
  return { EmptyState: ({ title }: { title: string }) => <MockText>{title}</MockText> };
});
jest.mock('../../../components/Avatar', () => ({ Avatar: () => null }));
jest.mock('../../../components/OrgSwitcherSheet', () => ({ OrgSwitcherSheet: () => null }));
jest.mock('../../chats/NotificationsSheet', () => ({ NotificationsSheet: () => null }));
jest.mock('../MemberPreviewSheet', () => ({ MemberPreviewSheet: () => null }));
jest.mock('../../../navigation/barInset', () => ({ useBarInset: () => 0, padForBar: (s: unknown) => s }));
jest.mock('../../../calls/CallProvider', () => ({ useCalls: () => ({ startDirectCall: jest.fn() }) }));
jest.mock('../../../hooks/useResetOnTabLeave', () => ({ useResetOnTabLeave: () => undefined }));
jest.mock('../../../hooks/useOpenDirectMessage', () => ({ useOpenDirectMessage: () => ({ open: jest.fn(async () => undefined) }) }));
jest.mock('../../../hooks/usePresence', () => ({ usePresence: () => new Set<string>() }));

const mockQ = (data: unknown, over: Record<string, unknown> = {}) => ({ data, isLoading: false, isError: false, isRefetching: false, error: null, refetch: jest.fn(), ...over });
jest.mock('../../../hooks/useMyOrgs', () => ({ useMyOrgs: () => mockQ([{ orgName: 'Acme', active: true }]) }));
jest.mock('../../../hooks/useConversations', () => ({ useConversations: () => mockQ([]) }));
jest.mock('../../../hooks/useChannels', () => ({ useChannels: () => mockQ([]) }));
jest.mock('../../../hooks/useNotifications', () => ({ useNotifications: () => mockQ([]) }));
jest.mock('../../../hooks/useMailInbox', () => ({ useMailInbox: () => mockQ({ pages: [{ items: [] }] }) }));
jest.mock('../../../hooks/useMeetings', () => ({ useMeetings: () => ({ upcoming: mockQ([]) }) }));
jest.mock('../../../hooks/useDirectory', () => ({ useDirectory: () => ({ all: [], isLoading: false, isError: false, error: null, refetch: jest.fn() }) }));
let mockAssigned: ReturnType<typeof mockQ>;
jest.mock('../../../hooks/useTasks', () => ({ useTasks: () => ({ assigned: mockAssigned }) }));

// Stand-ins that only mark their place; Recent Tasks and Members are the screen's own.
jest.mock('../HomeSections', () => {
  const { Text: MockText } = require('react-native');
  return {
    HomeHeader: () => <MockText>SECTION:header</MockText>,
    OrgCard: () => <MockText>SECTION:org</MockText>,
    OverviewCard: () => <MockText>SECTION:overview</MockText>,
    QuickActionsCard: () => <MockText>SECTION:quick-actions</MockText>,
    RecentActivityCard: () => <MockText>SECTION:recent-activity</MockText>,
  };
});
jest.mock('../RecentTaskCard', () => {
  const { Pressable, Text: MockText } = require('react-native');
  return {
    RECENT_TASK_CARD_HEIGHT: 92,
    RecentTaskCard: ({ task, onPress }: { task: { taskId: string; title: string }; onPress: (id: string) => void }) => (
      <Pressable accessibilityLabel={`task:${task.taskId}`} onPress={() => onPress(task.taskId)}>
        <MockText>{task.title}</MockText>
      </Pressable>
    ),
  };
});

const task = (id: string, title: string, assignedAt: string) => ({ taskId: id, title, assignedAt, myStatus: 'SENT', senderId: 'u2' });
const navigate = jest.fn();
const navigation = { getParent: () => ({ navigate }) };

let r!: ReturnType<typeof create>;
const show = () => act(() => void (r = create(<HomeDashboardScreen navigation={navigation} />)));
const texts = () => r.root.findAllByType(Text).map((t) => [t.props.children].flat(5).join(''));
const byLabel = (l: string): ReactTestInstance => r.root.findAll((n) => n.props.accessibilityLabel === l && typeof n.props.onPress === 'function')[0]!;

beforeEach(() => {
  jest.clearAllMocks();
  mockAssigned = mockQ([task('t-old', 'Old task', '2026-10-01T09:00:00Z'), task('t-new', 'Ship the release', '2026-10-15T09:00:00Z')]);
});
afterEach(() => act(() => r?.unmount()));

describe('Home layout', () => {
  it('has no Recent Activity section at all', () => {
    show();
    const all = texts().join('|');
    expect(all).not.toContain('Recent Activity');
    expect(all).not.toContain('recent-activity');
    expect(all).not.toContain('Loading activity');
    expect(all).not.toContain('No recent activity');
  });

  it('runs header, org, overview, Quick Actions, then Recent Tasks with nothing between, then Members', () => {
    show();
    const t = texts();
    const order = ['SECTION:header', 'SECTION:org', 'SECTION:overview', 'SECTION:quick-actions', 'Recent Tasks', 'Members'];
    const at = order.map((o) => t.indexOf(o));
    expect(at.every((i) => i >= 0)).toBe(true);
    expect([...at].sort((a, b) => a - b)).toEqual(at); // already in order
    expect(t.indexOf('Recent Tasks')).toBe(t.indexOf('SECTION:quick-actions') + 1); // directly below Quick Actions
  });

  it('shows the real tasks, newest first, and a "View all" link', () => {
    show();
    const t = texts();
    expect(t.indexOf('Ship the release')).toBeGreaterThan(t.indexOf('Recent Tasks'));
    expect(t.indexOf('Ship the release')).toBeLessThan(t.indexOf('Old task'));
    expect(t).toContain('View all');
  });

  it('a task card opens that task, in the Tasks tab', () => {
    show();
    act(() => byLabel('task:t-new').props.onPress());
    expect(navigate).toHaveBeenCalledWith('Tasks', { screen: 'TaskDetail', params: { taskId: 't-new' } });
  });

  it('keeps the loading state while tasks load', () => {
    mockAssigned = mockQ(undefined, { isLoading: true });
    show();
    expect(texts()).toContain('Loading tasks...');
    expect(texts()).not.toContain('No recent tasks');
  });

  it('keeps the error state, with the section title, when tasks fail', () => {
    mockAssigned = mockQ(undefined, { isError: true, error: new Error('boom') });
    show();
    expect(texts()).toContain('Unable to load tasks');
    expect(texts()).toContain('Recent Tasks');
  });

  it('keeps the empty state when there are no tasks, and still has no Recent Activity', () => {
    mockAssigned = mockQ([]);
    show();
    expect(texts()).toContain('No recent tasks');
    expect(texts()).not.toContain('View all');
    expect(texts().join('|')).not.toContain('Recent Activity');
  });
});
