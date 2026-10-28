/**
 * The bottom tab bar is hidden inside a conversation, a channel and an email, and comes back everywhere else. This
 * renders the REAL AppTabs (the real tab bar and its real `tabBarStyle` wiring) over stub stacks that use the REAL route
 * names, and navigates exactly as the app does — through nested `navigate` calls and Back — then looks at the bar's own
 * style. Only data hooks and heavy native widgets are replaced.
 */
import { StyleSheet } from 'react-native';
import { act, create, type ReactTestInstance } from 'react-test-renderer';
import { NavigationContainer, createNavigationContainerRef } from '@react-navigation/native';

jest.mock('lucide-react-native', () => new Proxy({}, { get: () => () => null }));
jest.mock('react-native-safe-area-context', () => require('react-native-safe-area-context/jest/mock').default);
let mockIsDark = true;
jest.mock('../../theme/ThemeProvider', () => {
  const colors = require('../../theme/themes').paletteFor('dominant', 'dark');
  return { useThemeColors: () => colors, useAppTheme: () => ({ colors, isDark: mockIsDark }) };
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

/** A native stack whose screens carry the app's REAL route names; each shows `screen:<name>`. */
function mockStack(first: string, ...others: string[]) {
  const { createNativeStackNavigator } = require('@react-navigation/native-stack');
  const { Text } = require('react-native');
  const Stack = createNativeStackNavigator();
  const make = (name: string) => () => <Text>{`screen:${name}`}</Text>;
  return function Nav() {
    return (
      <Stack.Navigator screenOptions={{ headerShown: false }}>
        {[first, ...others].map((n) => (
          <Stack.Screen key={n} name={n} component={make(n)} />
        ))}
      </Stack.Navigator>
    );
  };
}
const CHANNEL_SCREENS = ['CreateChannel', 'ChannelDetail', 'ChannelConversation', 'ChannelMembers', 'ChannelFiles', 'ChannelSettings'];
jest.mock('../HomeStackNavigator', () => ({ HomeStackNavigator: mockStack('HomeDashboard') }));
jest.mock('../TasksStackNavigator', () => ({ TasksStackNavigator: mockStack('TasksList', 'TaskDetail') }));
jest.mock('../MeetingsStackNavigator', () => ({ MeetingsStackNavigator: mockStack('MeetingsList', 'MeetingDetail') }));
jest.mock('../ChatsStackNavigator', () => ({ ChatsStackNavigator: mockStack('ChatsList', 'ChatConversation', 'NewChat', 'MailDetail', 'MailCompose', ...CHANNEL_SCREENS) }));
jest.mock('../MoreStackNavigator', () => ({ MoreStackNavigator: mockStack('MoreMenu', 'Mail', 'MailDetail', 'MailCompose', 'Channels', 'StarHistory', 'Settings', ...CHANNEL_SCREENS) }));

import { AppTabs } from '../AppTabs';
import { NAV_BOTTOM_GAP, NAV_HEIGHT, NAV_TOP_GAP } from '../tabBarMetrics';
import { FULL_SCREEN_ROUTES, HIDDEN_TAB_BAR_STYLE, isTabBarHiddenFor, tabBarStyleFor } from '../tabBarVisibility';

type R = ReturnType<typeof create>;
const ref = createNavigationContainerRef<never>();
let r: R;

beforeEach(() => {
  mockIsDark = true;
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
const screen = (name: string) => texts().includes(`screen:${name}`);
const settle = () => act(async () => { await new Promise((res) => setTimeout(res, 20)); });
const nav = async (...args: unknown[]) => {
  act(() => (ref.navigate as (...a: unknown[]) => void)(...args));
  await settle();
};
const back = async () => {
  act(() => ref.goBack());
  await settle();
};
const pressTab = async (name: 'Home' | 'Chats' | 'Tasks' | 'Meetings' | 'More') => {
  const label = name === 'Meetings' ? 'Meeting' : name;
  const n = r.root.findAll((x) => typeof x.props.onPress === 'function' && x.props.accessibilityLabel === label)[0]!;
  act(() => n.props.onPress({ nativeEvent: {}, preventDefault: jest.fn() }));
  await settle();
};

/** The tab bar's own container: the node holding the tab list that carries the navigator's `tabBarStyle`. */
function barContainer(): ReactTestInstance {
  const list = r.root.findAll((n) => n.props.role === 'tablist')[0];
  if (!list) throw new Error('no tab bar');
  let node: ReactTestInstance | null = list.parent;
  while (node && typeof node.props.onLayout !== 'function') node = node.parent;
  if (!node) throw new Error('no tab bar container');
  return node;
}
const barHidden = () => StyleSheet.flatten(barContainer().props.style)?.display === 'none';
const barHeight = () => StyleSheet.flatten(barContainer().props.style)?.height;
const floatingPill = () => r.root.findAll((n) => StyleSheet.flatten(n.props.style)?.borderRadius === 999)[0]!;

describe('the bar on the main screens', () => {
  it('switches the floating pill between exact dark and light theme colours', () => {
    expect(StyleSheet.flatten(floatingPill().props.style)?.backgroundColor).toBe('#000000');
    mockIsDark = false;
    act(() => {
      r.update(
        <NavigationContainer ref={ref}>
          <AppTabs />
        </NavigationContainer>,
      );
    });
    expect(StyleSheet.flatten(floatingPill().props.style)?.backgroundColor).toBe('#F7F5FA');
  });

  it('is visible on Home, and on every other tab’s landing screen', async () => {
    expect(screen('HomeDashboard')).toBe(true);
    expect(barHidden()).toBe(false);
    for (const [tab, landing] of [['Chats', 'ChatsList'], ['Tasks', 'TasksList'], ['Meetings', 'MeetingsList'], ['More', 'MoreMenu']] as const) {
      await pressTab(tab);
      expect(screen(landing)).toBe(true);
      expect(barHidden()).toBe(false);
      expect(barHeight()).toBe(NAV_TOP_GAP + NAV_HEIGHT + NAV_BOTTOM_GAP);
    }
  });
  it('stays visible on non-conversation sub-screens (a new chat, a task, a meeting, Settings, the Mail list)', async () => {
    await nav('Chats', { screen: 'NewChat' });
    expect(barHidden()).toBe(false);
    await nav('Tasks', { screen: 'TaskDetail' });
    expect(barHidden()).toBe(false);
    await nav('Meetings', { screen: 'MeetingDetail' });
    expect(barHidden()).toBe(false);
    await nav('More', { screen: 'Settings' });
    expect(barHidden()).toBe(false);
    await nav('More', { screen: 'Mail' });
    expect(screen('Mail')).toBe(true);
    expect(barHidden()).toBe(false);
  });
});

describe('a direct chat', () => {
  it('hides the bar when a conversation opens, and Back restores it on the Chats list', async () => {
    await pressTab('Chats');
    expect(barHidden()).toBe(false);
    await nav('Chats', { screen: 'ChatConversation', params: { peerName: 'Piyush' } });
    expect(screen('ChatConversation')).toBe(true);
    expect(barHidden()).toBe(true);
    await back();
    expect(screen('ChatsList')).toBe(true);
    expect(barHidden()).toBe(false);
    expect(barHeight()).toBe(NAV_TOP_GAP + NAV_HEIGHT + NAV_BOTTOM_GAP);
  });
  it('is hidden on the first frame when another tab opens the chat directly (no flash of the bar)', async () => {
    await nav('Chats', { screen: 'ChatConversation', initial: false, params: { peerName: 'Piyush' } });
    expect(barHidden()).toBe(true);
  });
  it('opened from another tab (Home, a notification, Star History) the Chats LIST stays underneath: Back returns to it with the bar', async () => {
    expect(screen('HomeDashboard')).toBe(true);
    await nav('Chats', { screen: 'ChatConversation', initial: false, params: { peerName: 'Piyush' } });
    expect(barHidden()).toBe(true);
    await back();
    expect(screen('ChatsList')).toBe(true);
    expect(barHidden()).toBe(false);
  });
  it('without `initial: false` the chat would become the ROOT of an unvisited Chats stack — which is why the app always passes it', async () => {
    await nav('Chats', { screen: 'ChatConversation', params: { peerName: 'Piyush' } });
    expect(barHidden()).toBe(true);
    await back(); // nothing under it to return to
    expect(screen('ChatsList')).toBe(false);
  });
});

describe('a channel', () => {
  it('hides the bar in the channel conversation and in every screen opened from it, from the Chats tab', async () => {
    await pressTab('Chats');
    for (const name of ['ChannelConversation', 'ChannelDetail', 'ChannelMembers', 'ChannelFiles', 'ChannelSettings']) {
      await nav('Chats', { screen: name, params: {} });
      expect(screen(name)).toBe(true);
      expect(barHidden()).toBe(true);
    }
  });
  it('does the same from the More tab, where channels are also reachable', async () => {
    await pressTab('More');
    await nav('More', { screen: 'Channels' });
    expect(barHidden()).toBe(false); // the channel LIST keeps the bar
    await nav('More', { screen: 'ChannelConversation', params: {} });
    expect(barHidden()).toBe(true);
    await nav('More', { screen: 'ChannelDetail', params: {} });
    expect(barHidden()).toBe(true);
    await back();
    await back();
    expect(screen('Channels')).toBe(true);
    expect(barHidden()).toBe(false);
  });
  it('the channel-creation form is not a conversation: the bar stays', async () => {
    await nav('Chats', { screen: 'CreateChannel', params: {} });
    expect(barHidden()).toBe(false);
  });
});

describe('mail', () => {
  it('an individual email hides the bar, and Back to the list restores it (from the Chats tab’s Mail view)', async () => {
    await pressTab('Chats');
    await nav('Chats', { screen: 'MailDetail', params: { mailId: 'm1' } });
    expect(screen('MailDetail')).toBe(true);
    expect(barHidden()).toBe(true);
    await nav('Chats', { screen: 'MailCompose', params: {} });
    expect(barHidden()).toBe(true); // reply / compose is consistent with the email it belongs to
    await back();
    expect(screen('MailDetail')).toBe(true);
    expect(barHidden()).toBe(true);
    await back();
    expect(screen('ChatsList')).toBe(true);
    expect(barHidden()).toBe(false);
  });
  it('and from the More tab’s Mail list: list shows the bar, email and compose hide it, Back restores it', async () => {
    await nav('More', { screen: 'Mail' });
    expect(barHidden()).toBe(false);
    await nav('More', { screen: 'MailDetail', params: { mailId: 'm1' } });
    expect(barHidden()).toBe(true);
    await nav('More', { screen: 'MailCompose', params: {} });
    expect(barHidden()).toBe(true);
    await back();
    await back();
    expect(screen('Mail')).toBe(true);
    expect(barHidden()).toBe(false);
  });
});

describe('moving between sections', () => {
  it('leaving a conversation by another tab brings the bar back (the section resets)', async () => {
    await nav('Chats', { screen: 'ChatConversation', initial: false, params: { peerName: 'Piyush' } });
    expect(barHidden()).toBe(true);
    await pressTab('Tasks');
    expect(screen('TasksList')).toBe(true);
    expect(barHidden()).toBe(false);
    await pressTab('Chats');
    expect(screen('ChatsList')).toBe(true); // not the chat it was left on
    expect(barHidden()).toBe(false);
  });
  it('a chat, then a channel, then an email in turn never leaves the bar in the wrong state', async () => {
    const steps: [string, string, boolean][] = [
      ['Chats', 'ChatConversation', true],
      ['Chats', 'ChatsList', false],
      ['Chats', 'ChannelConversation', true],
      ['Chats', 'ChatsList', false],
      ['Chats', 'MailDetail', true],
      ['Chats', 'ChatsList', false],
    ];
    for (const [tab, name, hidden] of steps) {
      await nav(tab, { screen: name, params: {} });
      expect(screen(name)).toBe(true);
      expect(barHidden()).toBe(hidden);
    }
  });
  it('opening a conversation from another stack (a starred message → its chat) hides the bar', async () => {
    await pressTab('More');
    await nav('More', { screen: 'StarHistory' });
    expect(barHidden()).toBe(false);
    await nav('Chats', { screen: 'ChatConversation', initial: false, params: { peerName: 'Bob' } });
    expect(barHidden()).toBe(true);
  });
});

describe('the rule itself', () => {
  it('is decided by route name: exactly the conversation, channel and mail-reading screens', () => {
    expect([...FULL_SCREEN_ROUTES].sort()).toEqual(
      ['ChannelConversation', 'ChannelDetail', 'ChannelFiles', 'ChannelMembers', 'ChannelSettings', 'ChatConversation', 'MailCompose', 'MailDetail'].sort(),
    );
    for (const hidden of FULL_SCREEN_ROUTES) expect(isTabBarHiddenFor(hidden)).toBe(true);
    for (const shown of ['ChatsList', 'Mail', 'MailList', 'Channels', 'MoreMenu', 'HomeDashboard', 'TasksList', 'MeetingsList', 'NewChat', 'CreateChannel', '', undefined]) {
      expect(isTabBarHiddenFor(shown as string | undefined)).toBe(false);
    }
  });
  it('a title, a label or message text can never hide the bar', () => {
    expect(isTabBarHiddenFor('Channel conversation')).toBe(false);
    expect(isTabBarHiddenFor('chatconversation')).toBe(false);
  });
  it('tabBarStyleFor answers from the nested state, or the `screen` param before the stack exists', () => {
    const shown = { height: 64 };
    expect(tabBarStyleFor({ key: 'k', name: 'Chats' } as never, shown)).toBe(shown);
    expect(tabBarStyleFor({ key: 'k', name: 'Chats', params: { screen: 'ChatConversation' } } as never, shown)).toBe(HIDDEN_TAB_BAR_STYLE);
    expect(tabBarStyleFor({ key: 'k', name: 'Chats', state: { index: 1, routes: [{ name: 'ChatsList' }, { name: 'MailDetail' }] } } as never, shown)).toBe(HIDDEN_TAB_BAR_STYLE);
    expect(tabBarStyleFor({ key: 'k', name: 'Chats', state: { index: 0, routes: [{ name: 'ChatsList' }, { name: 'MailDetail' }] } } as never, shown)).toBe(shown);
  });
});
