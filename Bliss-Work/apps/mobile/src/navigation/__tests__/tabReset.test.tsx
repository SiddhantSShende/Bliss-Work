/**
 * Switching bottom-navigation tabs resets the section you left. This renders the REAL AppTabs (real tab bar,
 * real `popToTopOnBlur`) with the REAL Chats / Tasks / Meetings list screens inside real native stacks, and
 * presses the real tab buttons. Only data hooks and heavy native widgets are replaced.
 */
import { act, create, type ReactTestInstance } from 'react-test-renderer';
import { NavigationContainer, createNavigationContainerRef } from '@react-navigation/native';

jest.mock('lucide-react-native', () => new Proxy({}, { get: () => () => null }));
jest.mock('react-native-safe-area-context', () => require('react-native-safe-area-context/jest/mock').default);
jest.mock('../../theme/ThemeProvider', () => {
  const colors = require('../../theme/themes').paletteFor('dominant', 'dark');
  return { useThemeColors: () => colors, useAppTheme: () => ({ colors, isDark: true }) };
});
jest.mock('../../components/glass/GlassSurface', () => {
  const { View } = require('react-native');
  return { GlassSurface: ({ children, style }: { children?: unknown; style?: unknown }) => <View style={style as never}>{children as never}</View> };
});
jest.mock('@taskboard/app/lib/runtime', () => ({ useConnectEventBridge: () => undefined, useRuntime: () => ({ api: {} }) }));
jest.mock('../../hooks/useWsBridge', () => ({ useWsBridge: () => undefined }));
jest.mock('../../hooks/useConversations', () => ({ useConversations: () => ({ data: [] }) }));
jest.mock('../../hooks/useNotifications', () => ({ useNotifications: () => ({ data: [] }) }));
jest.mock('../../hooks/useMailInbox', () => ({ useMailInbox: () => ({ data: undefined }) }));
jest.mock('../../hooks/useChannels', () => ({ useChannels: () => ({ data: [] }) }));

// ── Home and More: nothing but a landing screen and one nested screen each ──
function mockStubStack(landing: string, nested: string) {
  const { createNativeStackNavigator } = require('@react-navigation/native-stack');
  const { Text } = require('react-native');
  const Stack = createNativeStackNavigator();
  const Landing = () => <Text>{`${landing}`}</Text>;
  const Nested = () => <Text>{`${nested}`}</Text>;
  return function Nav() {
    return (
      <Stack.Navigator screenOptions={{ headerShown: false }}>
        <Stack.Screen name="Landing" component={Landing} />
        <Stack.Screen name="Nested" component={Nested} />
      </Stack.Navigator>
    );
  };
}
jest.mock('../HomeStackNavigator', () => ({ HomeStackNavigator: mockStubStack('screen:home', 'screen:home-nested') }));
jest.mock('../MoreStackNavigator', () => ({ MoreStackNavigator: mockStubStack('screen:more-menu', 'screen:more-profile') }));

// ── Chats: the REAL list screen (segments), its three views as markers, plus a conversation screen ──
jest.mock('../../screens/chats/ChatsTabView', () => ({ ChatsTabView: () => require('react').createElement(require('react-native').Text, null, 'view:chats') }));
jest.mock('../../screens/chats/ChannelsTabView', () => ({ ChannelsTabView: () => require('react').createElement(require('react-native').Text, null, 'view:channels') }));
jest.mock('../../screens/chats/MailTabView', () => ({ MailTabView: () => require('react').createElement(require('react-native').Text, null, 'view:mail') }));
jest.mock('../../screens/chats/NotificationsSheet', () => ({ NotificationsSheet: () => null }));
jest.mock('../../components/Logo', () => ({ Logo: () => null }));
jest.mock('../ChatsStackNavigator', () => {
  const { createNativeStackNavigator } = require('@react-navigation/native-stack');
  const { Text } = require('react-native');
  const { ChatsListScreen } = require('../../screens/chats/ChatsListScreen');
  const Stack = createNativeStackNavigator();
  const Conversation = ({ route }: { route: { params: { peerName: string } } }) => <Text>{`screen:chat-with-${route.params.peerName}`}</Text>;
  return {
    ChatsStackNavigator: () => (
      <Stack.Navigator screenOptions={{ headerShown: false }}>
        <Stack.Screen name="ChatsList" component={ChatsListScreen} />
        <Stack.Screen name="ChatConversation" component={Conversation} />
      </Stack.Navigator>
    ),
  };
});

// ── Tasks: the REAL list screen over empty task lists, plus a task details screen ──
const query = () => ({ data: [], isLoading: false, isError: false, isFetching: false, isFetchingNextPage: false, hasNextPage: false, error: null, refetch: jest.fn(), fetchNextPage: jest.fn() });
jest.mock('../../hooks/useTasks', () => ({ useTasks: () => ({ assigned: query() }), useSentTasks: () => ({ ...query(), data: { pages: [] } }), useTaskSchedules: () => query() }));
jest.mock('../../hooks/useDirectory', () => ({ useDirectory: () => ({ all: [], filtered: [], isLoading: false, isError: false, error: null, refetch: jest.fn(), meId: undefined }) }));
jest.mock('../../screens/tasks/useTaskRowActions', () => ({ useTaskRowActions: () => ({ open: jest.fn(), run: jest.fn(), buttonsFor: () => [], busyFor: () => undefined, setMenuRow: jest.fn(), sheets: null }) }));
jest.mock('../TasksStackNavigator', () => {
  const { createNativeStackNavigator } = require('@react-navigation/native-stack');
  const { Text } = require('react-native');
  const { TasksListScreen } = require('../../screens/tasks/TasksListScreen');
  const Stack = createNativeStackNavigator();
  const Detail = ({ route }: { route: { params: { taskId: string } } }) => <Text>{`screen:task-${route.params.taskId}`}</Text>;
  return {
    TasksStackNavigator: () => (
      <Stack.Navigator screenOptions={{ headerShown: false }}>
        <Stack.Screen name="TasksList" component={TasksListScreen} />
        <Stack.Screen name="TaskDetail" component={Detail} />
      </Stack.Navigator>
    ),
  };
});

// ── Meetings: the REAL list screen over no meetings, plus a detail screen ──
jest.mock('../../hooks/useMeetings', () => {
  const q = () => ({ data: [], isLoading: false, isError: false, error: null, refetch: jest.fn(), isRefetching: false });
  return {
  useJoinMeeting: () => ({ mutate: jest.fn(), isPending: false }),
  useMeetings: () => ({ upcoming: { ...q(), data: [] }, history: { ...q(), data: { items: [] } } }),
  useMeetingsInRange: () => q(),
  };
});
jest.mock('../MeetingsStackNavigator', () => {
  const { createNativeStackNavigator } = require('@react-navigation/native-stack');
  const { Text } = require('react-native');
  const { MeetingsListScreen } = require('../../screens/meetings/MeetingsListScreen');
  const Stack = createNativeStackNavigator();
  const Detail = () => <Text>screen:meeting-detail</Text>;
  return {
    MeetingsStackNavigator: () => (
      <Stack.Navigator screenOptions={{ headerShown: false }}>
        <Stack.Screen name="MeetingsList" component={MeetingsListScreen} />
        <Stack.Screen name="MeetingDetail" component={Detail} />
      </Stack.Navigator>
    ),
  };
});

import { AppTabs } from '../AppTabs';

type R = ReturnType<typeof create>;
const ref = createNavigationContainerRef<never>();
let r: R;

beforeEach(() => {
  act(() => {
    r = create(
      <NavigationContainer ref={ref}>
        <AppTabs />
      </NavigationContainer>,
    );
  });
});
afterEach(() => act(() => r.unmount()));

const texts = () => r.root.findAllByType('Text' as never).map((t) => [t.props.children].flat().join(''));
const has = (s: string) => texts().includes(s);
/** Let pending work finish: a tab change's transition ends in a later tick, and that is when the stack it left is popped. */
const settle = () => act(async () => { await new Promise((res) => setTimeout(res, 20)); });
const pressWhere = async (match: (n: ReactTestInstance) => boolean, what: string) => {
  const n = r.root.findAll((x) => typeof x.props.onPress === 'function' && match(x))[0];
  if (!n) throw new Error(`nothing pressable: ${what}`);
  act(() => n.props.onPress({ nativeEvent: {}, preventDefault: jest.fn() }));
  await settle();
};
/** A bottom-navigation tab button, pressed the way a thumb does. */
const tab = (name: 'Home' | 'Chats' | 'Tasks' | 'Meetings' | 'More') =>
  pressWhere((n) => n.props.accessibilityLabel === (name === 'Meetings' ? 'Meeting' : name), `tab ${name}`);
/** A Text button inside a screen (a segment, a filter). */
const tapText = (label: string) =>
  pressWhere((n) => n.findAll((c) => (c.type as unknown) === 'Text' && [c.props.children].flat().join('') === label).length > 0 && n.props.accessibilityLabel === undefined, `text ${label}`);
/** The selected segment of the Tasks screen (the same state is exposed on several wrapper nodes, so de-duplicate). */
const BOTTOM_TABS = new Set(['Home', 'Chats', 'Tasks', 'Meeting', 'More']);
const selectedSegments = () => [...new Set(r.root.findAll((n) => n.props.accessibilityState?.selected === true && n.props.accessibilityRole === 'tab' && !BOTTOM_TABS.has(n.props.accessibilityLabel)).flatMap((n) => n.findAllByType('Text' as never).map((t) => [t.props.children].flat().join(''))))];
const nav = async (...args: unknown[]) => {
  act(() => (ref.navigate as (...a: unknown[]) => void)(...args));
  await settle();
};

describe('Chats', () => {
  it('TEST 1 — Chats → Mail → Tasks → Chats: Chats opens on the Chats segment, not Mail', async () => {
    await tab('Chats');
    expect(has('view:chats')).toBe(true);
    await tapText('Mail');
    expect(has('view:mail')).toBe(true);
    await tab('Tasks');
    await tab('Chats');
    expect(has('view:chats')).toBe(true);
    expect(has('view:mail')).toBe(false);
  });
  it('TEST 2 — Chats → Channels → Meetings → Chats: Chats opens on the Chats segment', async () => {
    await tab('Chats');
    await tapText('Channels');
    expect(has('view:channels')).toBe(true);
    await tab('Meetings');
    await tab('Chats');
    expect(has('view:chats')).toBe(true);
    expect(has('view:channels')).toBe(false);
  });
  it('moving between segments inside Chats is normal navigation and is not reset', async () => {
    await tab('Chats');
    await tapText('Mail');
    await tapText('Channels');
    await tapText('Mail');
    expect(has('view:mail')).toBe(true);
  });
  it('an open chat is closed when you leave the tab: Chats comes back on its list', async () => {
    await tab('Chats');
    await nav('Chats', { screen: 'ChatConversation', params: { peerName: 'Piyush' } });
    expect(has('screen:chat-with-Piyush')).toBe(true);
    await tab('Tasks');
    await tab('Chats');
    expect(has('screen:chat-with-Piyush')).toBe(false);
    expect(has('view:chats')).toBe(true);
  });
});

describe('Tasks', () => {
  it('TEST 3 — Tasks → Assigned to Me → Chats → Tasks: opens on All', async () => {
    await tab('Tasks');
    const selected = selectedSegments;
    expect(selected()).toEqual(['All']);
    await pressWhere((n) => n.props.accessibilityRole === 'tab' && n.findAll((c) => [c.props.children].flat().join('') === 'Assigned to Me').length > 0, 'Assigned to Me');
    expect(selected()).toEqual(['Assigned to Me']);
    await tab('Chats');
    await tab('Tasks');
    expect(selected()).toEqual(['All']);
  });
  it('TEST 4 — Tasks → My Tasks → Home → Tasks: opens on All', async () => {
    await tab('Tasks');
    await pressWhere((n) => n.props.accessibilityRole === 'tab' && n.findAll((c) => [c.props.children].flat().join('') === 'My Tasks').length > 0, 'My Tasks');
    await tab('Home');
    await tab('Tasks');
    expect(selectedSegments()).toEqual(['All']);
  });
});

describe('Meetings', () => {
  it('TEST 5 — Meetings → an internal view → Chats → Meetings: opens its default view', async () => {
    await tab('Meetings');
    await nav('Meetings', { screen: 'MeetingDetail', params: { callId: 'c1' } });
    expect(has('screen:meeting-detail')).toBe(true);
    await tab('Chats');
    await tab('Meetings');
    expect(has('screen:meeting-detail')).toBe(false);
  });
});

describe('More', () => {
  it('TEST 6 — More → Profile → Chats → More: opens the More menu; nested navigation inside More still works', async () => {
    await tab('More');
    expect(has('screen:more-menu')).toBe(true);
    await nav('More', { screen: 'Nested' });
    expect(has('screen:more-profile')).toBe(true);
    await tab('Chats');
    await tab('More');
    expect(has('screen:more-profile')).toBe(false);
    expect(has('screen:more-menu')).toBe(true);
    await nav('More', { screen: 'Nested' }); // normal nested navigation is intact
    expect(has('screen:more-profile')).toBe(true);
  });
});

describe('explicit destinations (notifications, deep links, Home tiles) are not undone', () => {
  it('TEST 7 — a chat notification opens that chat directly, even from another tab', async () => {
    await tab('Chats'); // the Chats tab has been opened before (see the todo below for its very first visit)
    await tab('Tasks');
    await nav('Chats', { screen: 'ChatConversation', params: { peerName: 'Piyush' } });
    expect(has('screen:chat-with-Piyush')).toBe(true);
    // ...and it is an ordinary visit: leave and return, and Chats is back on its list.
    await tab('Tasks');
    await tab('Chats');
    expect(has('screen:chat-with-Piyush')).toBe(false);
    expect(has('view:chats')).toBe(true);
  });
  // Known limitation, not asserted: if a notification opens a chat on a tab that has NEVER been visited this session,
  // React Navigation makes the chat the only screen in that tab's stack (no list beneath it), so there is nothing for
  // `popToTopOnBlur` to pop and that first chat stays open on return. Fixing it needs every tab mounted at startup, or
  // `initial: false` on every notification / deep-link navigate (which also changes what Android Back does from the chat).
  it.todo('a chat opened by a notification on a never-visited Chats tab is closed when the tab is left');
  it('TEST 8 — a task notification opens that task directly', async () => {
    await tab('Chats');
    await tapText('Mail'); // leave Chats in a non-default state
    await nav('Tasks', { screen: 'TaskDetail', params: { taskId: 't-42' } });
    expect(has('screen:task-t-42')).toBe(true);
  });
  it('a Home tile / link that asks for a segment still gets it — every time, not just the first', async () => {
    await nav('Chats', { screen: 'ChatsList', params: { tab: 'mail' } });
    expect(has('view:mail')).toBe(true);
    await tab('Tasks');
    await tab('Chats');
    expect(has('view:chats')).toBe(true); // a stale request must not bring Mail back by itself
    await nav('Chats', { screen: 'ChatsList', params: { tab: 'mail' } });
    expect(has('view:mail')).toBe(true); // the same request again works
    await tapText('Channels');
    await nav('Chats', { screen: 'ChatsList', params: { tab: 'mail' } });
    expect(has('view:mail')).toBe(true); // and works from another segment too
  });
  it('a chat notification arriving while already inside Chats is not reset (no tab was left)', async () => {
    await tab('Chats');
    await tapText('Channels');
    await nav('Chats', { screen: 'ChatConversation', params: { peerName: 'Luv' } });
    expect(has('screen:chat-with-Luv')).toBe(true);
  });
});
