/**
 * The bottom bar floats over the screens, so every screen is either ABOVE the bar (its area ends above it: forms,
 * footers, anything pinned to the bottom) or BEHIND it (a scrolling list that runs underneath and pads its own
 * content). This renders each REAL stack navigator and checks, screen by screen, which one it is.
 */
import * as fs from 'node:fs';
import * as path from 'node:path';
import { StyleSheet } from 'react-native';
import { act, create } from 'react-test-renderer';
import { NavigationContainer, createNavigationContainerRef } from '@react-navigation/native';
import { BottomTabBarHeightContext } from '@react-navigation/bottom-tabs';

jest.mock('../../theme/ThemeProvider', () => {
  const colors = require('../../theme/themes').paletteFor('dominant', 'dark');
  return { useThemeColors: () => colors, useAppTheme: () => ({ colors, isDark: true }) };
});

const NAV_DIR = path.join(__dirname, '..');
const STACKS = ['Home', 'Chats', 'Tasks', 'Meetings', 'More'] as const;
const source = (stack: string) => fs.readFileSync(path.join(NAV_DIR, `${stack}StackNavigator.tsx`), 'utf8');

// Replace every screen module with a stub, so only the navigator is real.
for (const stack of STACKS) {
  for (const m of source(stack).matchAll(/import \{ (\w+) \} from '(\.\.\/screens\/[^']+)';/g)) {
    const [, exportName, rel] = m;
    jest.doMock(path.join(NAV_DIR, rel!), () => {
      const { Text } = require('react-native');
      return { [exportName!]: () => <Text>{`screen:${exportName}`}</Text> };
    });
  }
}

const BAR = 104;
const ABOVE = 'above';
const BEHIND = 'behind';
/** Every screen of every stack, and how it meets the bar. Adding a screen to a stack forces a decision here. */
const EXPECTED: Record<(typeof STACKS)[number], Record<string, 'above' | 'behind'>> = {
  Home: { HomeDashboard: BEHIND },
  Chats: {
    ChatsList: BEHIND,
    ChatConversation: ABOVE,
    NewChat: ABOVE,
    MailDetail: ABOVE,
    MailCompose: ABOVE,
    CreateChannel: ABOVE,
    ChannelDetail: ABOVE,
    ChannelConversation: ABOVE,
    ChannelMembers: ABOVE,
    ChannelFiles: ABOVE,
    ChannelSettings: ABOVE,
  },
  Tasks: { TasksList: BEHIND, TaskDetail: ABOVE, AssignTask: ABOVE, TasksCalendar: BEHIND },
  Meetings: { MeetingsList: BEHIND, ScheduleMeeting: ABOVE, MeetingsAll: BEHIND, MeetingDetail: BEHIND },
  More: {
    MoreMenu: BEHIND,
    Account: ABOVE,
    Profile: ABOVE,
    StarHistory: BEHIND,
    Settings: BEHIND,
    MfaSettings: ABOVE,
    ActiveSessions: BEHIND,
    MyActivity: BEHIND,
    About: ABOVE,
    Members: BEHIND,
    MemberDetail: ABOVE,
    Org: BEHIND,
    Mail: BEHIND,
    MailDetail: ABOVE,
    MailCompose: ABOVE,
    Channels: BEHIND,
    CreateChannel: ABOVE,
    ChannelDetail: ABOVE,
    ChannelConversation: ABOVE,
    ChannelMembers: ABOVE,
    ChannelFiles: ABOVE,
    ChannelSettings: ABOVE,
  },
};

const routes = (stack: string) => [...source(stack).matchAll(/<Stack\.Screen\s+name="(\w+)"\s+component=\{(?:gated\()?(\w+)(?:, '[\w.]+'\))?\}/g)].map((m) => ({ name: m[1]!, component: m[2]! }));
const screenNames = (stack: string) => routes(stack).map((r) => r.name);

describe('the table covers every screen', () => {
  it.each(STACKS)('%s', (stack) => {
    expect(screenNames(stack).sort()).toEqual(Object.keys(EXPECTED[stack]).sort());
  });
});

const cases = STACKS.flatMap((stack) => Object.entries(EXPECTED[stack]).map(([name, mode]) => [stack, name, mode] as const));

describe('each screen meets the floating bar the way it should', () => {
  it.each(cases)('%s › %s is %s the bar', async (stack, name, mode) => {
    const Nav = (require(`../${stack}StackNavigator`) as Record<string, () => React.ReactElement>)[`${stack}StackNavigator`]!;
    const ref = createNavigationContainerRef<never>();
    let r!: ReturnType<typeof create>;
    act(() => {
      r = create(
        <BottomTabBarHeightContext.Provider value={BAR}>
          <NavigationContainer ref={ref}>
            <Nav />
          </NavigationContainer>
        </BottomTabBarHeightContext.Provider>,
      );
    });
    act(() => (ref.navigate as unknown as (n: string) => void)(name));
    await act(async () => {
      await new Promise((res) => setTimeout(res, 20));
    });
    const component = routes(stack).find((x) => x.name === name)!.component;
    const shown = r.root.findAll((n) => (n.type as unknown) === 'Text' && [n.props.children].flat().join('') === `screen:${component}`);
    expect(shown.length).toBeGreaterThan(0);
    // Is the screen inside a container that ends above the bar (the stack's `contentStyle` padding)?
    const padded = (n: (typeof shown)[number]) => {
      for (let p = n.parent; p; p = p.parent) if (StyleSheet.flatten(p.props.style)?.paddingBottom === BAR) return true;
      return false;
    };
    expect(padded(shown[0]!)).toBe(mode === ABOVE);
    act(() => r.unmount());
  });
});
