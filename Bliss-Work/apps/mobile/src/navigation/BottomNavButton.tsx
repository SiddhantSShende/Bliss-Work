import { memo, useEffect, useRef } from 'react';
import { Animated, Pressable, StyleSheet, View, type GestureResponderEvent } from 'react-native';
import type { LucideIcon } from 'lucide-react-native';
import type { BottomTabBarButtonProps } from '@react-navigation/bottom-tabs';
import { Badge } from '../components/Badge';
import { withAlpha } from '../lib/color';
import { useAppTheme } from '../theme/ThemeProvider';
import { navColorsFor } from './navColors';
import { NAV_ICON_BOX, NAV_ICON_SIZE, NAV_ICON_STROKE } from './tabBarMetrics';

const HIGHLIGHT_MS = 160;
export const BADGE_TOP = -2;
export const BADGE_RIGHT = -4;

/** What a tab button needs beyond the navigator's own button props. */
interface BottomNavButtonProps {
  Icon: LucideIcon;
  /** Unread count shown on the icon; nothing for 0 or undefined. */
  badge?: number;
  button: BottomTabBarButtonProps;
}

/**
 * One icon-only item, centred in its equal-width slot. The badge floats above the icon and cannot shift it.
 *
 * It is still a button of the navigator's own tab bar (`tabBarButton`), so the route, selected state, press and
 * long-press, test ids and accessibility name all come from the navigator.
 */
export const BottomNavButton = memo(function BottomNavButtonImpl({ Icon, badge, button }: BottomNavButtonProps) {
  const { isDark } = useAppTheme();
  const { foreground } = navColorsFor(isDark);
  const focused = button['aria-selected'] === true || button.accessibilityState?.selected === true;
  const tint = foreground;
  // The grey circle eases in and out (a short fade and grow) instead of snapping; the selected state itself, and
  // the icon, change at once. It starts in the right state, so nothing animates on first render.
  const shown = useRef(new Animated.Value(focused ? 1 : 0)).current;
  useEffect(() => {
    Animated.timing(shown, { toValue: focused ? 1 : 0, duration: HIGHLIGHT_MS, useNativeDriver: true }).start();
  }, [focused, shown]);
  const name = button['aria-label'] ?? button.accessibilityLabel ?? 'Tab';
  const press = button.onPress as ((e: GestureResponderEvent) => void) | undefined;
  const longPress = button.onLongPress as ((e: GestureResponderEvent) => void) | undefined;

  return (
    <Pressable
      onPress={press}
      onLongPress={longPress}
      testID={button.testID}
      role="tab"
      aria-selected={focused}
      aria-label={typeof name === 'string' ? name : 'Tab'}
      accessibilityLabel={typeof name === 'string' ? name : 'Tab'}
      android_ripple={{ color: withAlpha(tint, 0.12), borderless: true, radius: NAV_ICON_BOX.width / 2 }}
      style={({ pressed }) => [styles.item, pressed && styles.pressed]}
    >
      <View style={styles.iconBox}>
        <Animated.View
          testID="nav-highlight"
          pointerEvents="none"
          style={[
            styles.highlight,
            { backgroundColor: withAlpha(tint, isDark ? 0.18 : 0.12), opacity: shown, transform: [{ scale: shown.interpolate({ inputRange: [0, 1], outputRange: [0.8, 1] }) }] },
          ]}
        />
        <Icon size={NAV_ICON_SIZE} strokeWidth={NAV_ICON_STROKE} color={tint} />
        {badge && badge > 0 ? (
          <View style={styles.badgeAnchor} pointerEvents="none">
            <Badge count={badge} />
          </View>
        ) : null}
      </View>
    </Pressable>
  );
});

const styles = StyleSheet.create({
  // Fills the slot (so the whole slot is the touch target) and centres the column on both axes.
  item: { flex: 1, alignSelf: 'stretch', alignItems: 'center', justifyContent: 'center' },
  pressed: { opacity: 0.7 },
  iconBox: {
    width: NAV_ICON_BOX.width,
    height: NAV_ICON_BOX.height,
    borderRadius: NAV_ICON_BOX.width / 2,
    alignItems: 'center',
    justifyContent: 'center',
  },
  highlight: { ...StyleSheet.absoluteFill, borderRadius: NAV_ICON_BOX.width / 2 },
  // Top-right of the circle, inside the capsule and inside the slot, so even a 99+ count cannot escape either.
  badgeAnchor: {
    position: 'absolute',
    top: BADGE_TOP,
    right: BADGE_RIGHT,
    alignItems: 'flex-end',
  },
});
