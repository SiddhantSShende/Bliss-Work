import type { StyleProp, ViewStyle } from 'react-native';
import { getFocusedRouteNameFromRoute } from '@react-navigation/native';

/**
 * Which screens take the whole window and so hide the bottom tab bar (Home / Chats / Tasks / Meetings / More).
 *
 * A conversation, a channel (and its Info, Members, Files and Settings detail screens) and an individual email
 * (with its compose / reply screen) are full-screen destinations: the composer or the reading view should reach the
 * bottom of the window instead of stopping above a bar that has nothing to do with them. The main lists — the Chats
 * list, the Mail list, Tasks, Meetings, the More menu — keep the bar.
 *
 * Decided by ROUTE NAME, the stable identifier of a screen (never a title, a label or message text), and by the
 * navigator's own `tabBarStyle` option: there is no second, hand-built bar. The same names are used by the Chats and
 * the More stacks, which both host channel and mail screens, so a channel or an email hides the bar wherever it was
 * opened from.
 */
export const FULL_SCREEN_ROUTES: ReadonlySet<string> = new Set([
  // Direct chats
  'ChatConversation',
  // Channels: the conversation and the detail screens opened from it
  'ChannelConversation',
  'ChannelDetail',
  'ChannelMembers',
  'ChannelFiles',
  'ChannelSettings',
  // Mail: an individual email and writing / replying to one
  'MailDetail',
  'MailCompose',
]);

export const isTabBarHiddenFor = (routeName: string | undefined): boolean => routeName !== undefined && FULL_SCREEN_ROUTES.has(routeName);

/** `display: 'none'` takes the bar out of the layout entirely, so the screen above it is given the freed space. */
export const HIDDEN_TAB_BAR_STYLE = { display: 'none' } as const;

/**
 * The tab bar style for one tab: the bar's normal style, or hidden when the screen currently focused INSIDE that tab's
 * stack is a full-screen one. `getFocusedRouteNameFromRoute` answers from the navigation state, and — before the
 * nested stack has been created, as when another tab navigates straight to `Chats → ChatConversation` — from the
 * `screen` param of that navigation, so the bar is already hidden on the first frame of the transition: it neither
 * flashes into view nor jumps away afterwards.
 */
export function tabBarStyleFor(
  route: Parameters<typeof getFocusedRouteNameFromRoute>[0],
  shown: StyleProp<ViewStyle>,
): StyleProp<ViewStyle> {
  return isTabBarHiddenFor(getFocusedRouteNameFromRoute(route)) ? HIDDEN_TAB_BAR_STYLE : shown;
}
