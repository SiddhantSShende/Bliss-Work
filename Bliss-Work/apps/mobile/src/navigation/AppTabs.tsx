import { StyleSheet, View, useWindowDimensions } from 'react-native';
import { MessageCircle, CheckSquare, Video, MoreHorizontal, Home } from 'lucide-react-native';
import { createBottomTabNavigator } from '@react-navigation/bottom-tabs';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { useConnectEventBridge } from '@taskboard/app/lib/runtime';
import { HomeStackNavigator } from './HomeStackNavigator';
import { ChatsStackNavigator } from './ChatsStackNavigator';
import { TasksStackNavigator } from './TasksStackNavigator';
import { MeetingsStackNavigator } from './MeetingsStackNavigator';
import { MoreStackNavigator } from './MoreStackNavigator';
import { useConversations } from '../hooks/useConversations';
import { useNotifications } from '../hooks/useNotifications';
import { useMailInbox } from '../hooks/useMailInbox';
import { useChannels } from '../hooks/useChannels';
import { useWsBridge } from '../hooks/useWsBridge';
import { useAppTheme } from '../theme/ThemeProvider';
import { tabBarStyleFor } from './tabBarVisibility';
import { BottomNavButton } from './BottomNavButton';
import { navColorsFor } from './navColors';
import { NAV_BOTTOM_GAP, NAV_HEIGHT, NAV_PILL_PADDING, NAV_RADIUS, NAV_TOP_GAP, navSideInset } from './tabBarMetrics';
import type { AppTabParamList } from './types';

const Tab = createBottomTabNavigator<AppTabParamList>();

/**
 * The item slot: equal width (the navigator gives every item `flex: 1`), no padding of its own, content centred on
 * both axes. The icon and badge layout inside it is BottomNavButton's, not the navigator's default item —
 * see that file for why.
 */
export const TAB_ITEM_STYLE = {
  padding: 0,
  alignItems: 'center',
  justifyContent: 'center',
} as const;

export function AppTabs() {
  useConnectEventBridge();
  useWsBridge();
  const insets = useSafeAreaInsets();
  const { width } = useWindowDimensions();
  const { isDark } = useAppTheme();
  // Gap between the screen edge and the capsule (more than the minimum once it is capped to a compact width).
  const sideInset = navSideInset(width);
  const navColors = navColorsFor(isDark);

  const { data: conversations } = useConversations();
  const { data: notifications } = useNotifications();
  const { data: mailPage } = useMailInbox();
  const { data: channels } = useChannels();

  const chatsBadge = conversations?.reduce((sum, c) => sum + c.unread, 0) ?? 0;
  const tasksBadge = notifications?.filter((n) => !n.read).length ?? 0;
  const mailUnread = mailPage?.pages.flatMap((p) => p.items).reduce((sum, it) => sum + it.unreadCount, 0) ?? 0;
  const channelsUnread = channels?.reduce((sum, c) => sum + c.unread, 0) ?? 0;
  const moreBadge = mailUnread + channelsUnread;

  // Full-screen destinations hide the entire bar through navigation/tabBarVisibility.
  const shownTabBarStyle = {
    // The bar floats over the screens, which run underneath it: pinned to the bottom of the window, never in the
    // layout, so scrolling content moves behind it and the bar itself never moves. Each stack keeps non-scrolling
    // screens above it and scrolling screens pad their own content: see ./barInset.
    position: 'absolute',
    // Only as wide as the capsule, so content visible beside it still receives touches. `start`/`end` (not
    // left/right) because the navigator's own bottom style sets start/end and those win over left/right.
    start: sideInset,
    end: sideInset,
    bottom: 0,
    backgroundColor: 'transparent',
    borderTopWidth: 0,
    elevation: 0,
    height: NAV_TOP_GAP + NAV_HEIGHT + insets.bottom + NAV_BOTTOM_GAP,
    paddingTop: NAV_TOP_GAP,
    paddingBottom: insets.bottom + NAV_BOTTOM_GAP,
    // The five slots live INSIDE the capsule, with a little padding from its rounded ends.
    paddingHorizontal: NAV_PILL_PADDING,
  } as const;

  return (
    <Tab.Navigator
      initialRouteName="Home"
      screenOptions={({ route }) => ({
        headerShown: false,
        // Leaving a section resets it: its stack goes back to its first screen (Chats list, Tasks list, More menu, ...).
        // Each list screen then resets its own UI state with `useResetOnTabLeave`. Moving INSIDE a section is untouched.
        popToTopOnBlur: true,
        // Icons are drawn by BottomNavButton; the navigator's own label and icon are not used.
        tabBarShowLabel: false,
        tabBarVariant: 'uikit',
        tabBarActiveBackgroundColor: 'transparent',
        tabBarInactiveBackgroundColor: 'transparent',
        tabBarBackground: () => (
          <View
            style={[
              StyleSheet.absoluteFill,
              {
                top: NAV_TOP_GAP,
                left: 0,
                right: 0,
                bottom: insets.bottom + NAV_BOTTOM_GAP,
                borderRadius: NAV_RADIUS,
                backgroundColor: navColors.background,
                // A soft lift off the content: a shadow on white, a faint rim on black (a shadow is invisible there).
                borderWidth: StyleSheet.hairlineWidth,
                borderColor: isDark ? 'rgba(255,255,255,0.16)' : 'rgba(0,0,0,0.08)',
                elevation: 6,
                shadowColor: '#000000',
                shadowOpacity: isDark ? 0.5 : 0.16,
                shadowRadius: 10,
                shadowOffset: { width: 0, height: 3 },
              },
            ]}
          />
        ),
        // Screens are transparent over the shared atmosphere.
        sceneStyle: { backgroundColor: 'transparent' },
        tabBarStyle: tabBarStyleFor(route, shownTabBarStyle),
        tabBarItemStyle: TAB_ITEM_STYLE,
      })}
    >
      <Tab.Screen
        name="Home"
        component={HomeStackNavigator}
        options={{
          tabBarAccessibilityLabel: 'Home',
          tabBarButton: (button) => <BottomNavButton Icon={Home} button={button} />,
        }}
      />
      <Tab.Screen
        name="Chats"
        component={ChatsStackNavigator}
        options={{
          tabBarAccessibilityLabel: 'Chats',
          tabBarButton: (button) => <BottomNavButton Icon={MessageCircle} badge={chatsBadge} button={button} />,
        }}
      />
      <Tab.Screen
        name="Tasks"
        component={TasksStackNavigator}
        options={{
          tabBarAccessibilityLabel: 'Tasks',
          tabBarButton: (button) => <BottomNavButton Icon={CheckSquare} badge={tasksBadge} button={button} />,
        }}
      />
      <Tab.Screen
        name="Meetings"
        component={MeetingsStackNavigator}
        options={{
          tabBarAccessibilityLabel: 'Meeting',
          tabBarButton: (button) => <BottomNavButton Icon={Video} button={button} />,
        }}
      />
      <Tab.Screen
        name="More"
        component={MoreStackNavigator}
        options={{
          tabBarAccessibilityLabel: 'More',
          tabBarButton: (button) => <BottomNavButton Icon={MoreHorizontal} badge={moreBadge} button={button} />,
        }}
      />
    </Tab.Navigator>
  );
}
