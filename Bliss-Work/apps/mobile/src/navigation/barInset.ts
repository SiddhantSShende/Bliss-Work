import { useContext } from 'react';
import { StyleSheet, type StyleProp, type ViewStyle } from 'react-native';
import { BottomTabBarHeightContext } from '@react-navigation/bottom-tabs';

/**
 * The bottom bar floats OVER the screens (it is absolutely positioned at the bottom of the window), so a screen's
 * content can scroll underneath it. These are the two ways a screen deals with that:
 *
 *  - ABOVE the bar (the default, set by every stack): the screen's whole area ends above the bar, exactly as if the
 *    bar were not floating. Right for forms, footers with buttons, and anything pinned to the bottom.
 *  - BEHIND the bar (opt-in, for scrolling lists and pages): the screen extends under the bar and pads the END of
 *    its scrolling content with `useBarInset()`, so the last row can always be scrolled clear of the bar.
 *
 * The value is the bar's real height (its gaps, the capsule, and the system navigation inset), and 0 whenever there
 * is no bar: on a full-screen route that hides it, or outside the tabs.
 */
export function useBarInset(): number {
  return useContext(BottomTabBarHeightContext) ?? 0;
}

/** Screen options: the screen ends above the bar. */
export const aboveBar = (inset: number) => ({ contentStyle: { backgroundColor: 'transparent', paddingBottom: inset } satisfies ViewStyle }) as const;

/** Screen options: the screen runs under the bar; it pads its own scrolling content with `useBarInset()`. */
export const behindBar = { contentStyle: { backgroundColor: 'transparent' } satisfies ViewStyle } as const;

/**
 * A scroll container's content style with the bar's height ADDED to whatever bottom padding it already has (an
 * override would drop that padding). Pass the result as `contentContainerStyle`.
 */
export function padForBar(style: StyleProp<ViewStyle>, inset: number): ViewStyle {
  const flat = StyleSheet.flatten(style) ?? {};
  const base = [flat.paddingBottom, flat.paddingVertical, flat.padding].find((v): v is number => typeof v === 'number') ?? 0;
  return { ...flat, paddingBottom: base + inset };
}
