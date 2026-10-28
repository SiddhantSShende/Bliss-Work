import { useEffect, useMemo, useRef, useState } from 'react';
import { CheckSquare, MessageCircle, Users, type LucideIcon } from 'lucide-react-native';
import { Animated, Easing, Pressable, StyleSheet, Text, View, type LayoutChangeEvent } from 'react-native';
import { LinearGradient } from 'expo-linear-gradient';
import { withAlpha } from '../lib/color';
import { type ThemeColors } from '../constants/theme';
import { useThemeColors } from '../theme/ThemeProvider';
import type { QuickMode } from './quickLinks';

/** The three flows, in the order Quick Access shows them (the launcher shortcuts use the same order). */
export const QUICK_TABS: readonly { mode: QuickMode; label: string; icon: LucideIcon }[] = [
  { mode: 'chat', label: 'Chats', icon: MessageCircle },
  { mode: 'channel', label: 'Channel', icon: Users },
  { mode: 'task', label: 'Task', icon: CheckSquare },
];

const PAD = 6;
const GAP = 6;
const TAB_HEIGHT = 70;
const CAPSULE_BORDER = 1;

/**
 * The capsule that switches between the Chats, Channel and Task flows. Three equal-width tabs; the selected one
 * gets an accent icon and label and a thin accent bar under the label. One rounded green glass highlight (a
 * gradient with a restrained glow) sits behind the tabs and glides to the selected one, so a switch reads as a
 * single smooth motion rather than one tab going dark and another lighting up.
 */
export function QuickTabs({ mode, onChange }: { mode: QuickMode; onChange: (mode: QuickMode) => void }) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const index = Math.max(0, QUICK_TABS.findIndex((t) => t.mode === mode));
  const [width, setWidth] = useState(0);
  // Where the highlight is, in tab units (0, 1, 2); it eases to the selected tab.
  const pos = useRef(new Animated.Value(index)).current;
  useEffect(() => {
    Animated.timing(pos, { toValue: index, duration: 220, easing: Easing.out(Easing.cubic), useNativeDriver: true }).start();
  }, [index, pos]);
  // The capsule's own 1px border is inside its measured width.
  const tabW = (width - 2 * CAPSULE_BORDER - 2 * PAD - (QUICK_TABS.length - 1) * GAP) / QUICK_TABS.length;
  const slide = pos.interpolate({ inputRange: [0, 1, 2], outputRange: [0, tabW + GAP, 2 * (tabW + GAP)] });
  const onLayout = (e: LayoutChangeEvent) => setWidth(e.nativeEvent.layout.width);
  return (
    <View style={styles.capsule} accessibilityRole="tablist" onLayout={onLayout}>
      {width > 0 ? (
        <Animated.View pointerEvents="none" style={[styles.highlight, { width: tabW, transform: [{ translateX: slide }] }]}>
          <LinearGradient
            colors={[withAlpha(colors.accent, 0.34), withAlpha(colors.accentSecondary, 0.14)]}
            start={{ x: 0.1, y: 0 }}
            end={{ x: 0.9, y: 1 }}
            style={StyleSheet.absoluteFill}
          />
        </Animated.View>
      ) : null}
      {QUICK_TABS.map(({ mode: m, label, icon: Icon }) => {
        const on = m === mode;
        const tint = on ? colors.accent : colors.muted;
        return (
          <Pressable
            key={m}
            onPress={() => onChange(m)}
            style={styles.tab}
            accessibilityRole="tab"
            accessibilityLabel={label}
            accessibilityState={{ selected: on }}
          >
            <Icon size={26} color={tint} strokeWidth={on ? 2.2 : 1.9} />
            <Text style={[styles.label, { color: tint }, on && styles.labelOn]} numberOfLines={1}>
              {label}
            </Text>
            {on ? <View style={styles.bar} /> : null}
          </Pressable>
        );
      })}
    </View>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    capsule: {
      flexDirection: 'row',
      padding: PAD,
      gap: GAP,
      borderRadius: 34,
      backgroundColor: withAlpha(colors.surface2, 0.55),
      borderWidth: CAPSULE_BORDER,
      borderColor: colors.border,
    },
    tab: { flex: 1, height: TAB_HEIGHT, borderRadius: 28, alignItems: 'center', justifyContent: 'center', gap: 4 },
    highlight: {
      position: 'absolute',
      top: PAD,
      left: PAD,
      height: TAB_HEIGHT,
      borderRadius: 28,
      overflow: 'hidden',
      borderWidth: 1,
      borderColor: withAlpha(colors.accent, 0.5),
      // The glow stays soft: the highlight is glass with a green edge, not a lit-up block.
      shadowColor: colors.accent,
      shadowOpacity: 0.4,
      shadowRadius: 12,
      shadowOffset: { width: 0, height: 0 },
      elevation: 6,
    },
    label: { fontSize: 15, fontWeight: '500' },
    labelOn: { fontWeight: '700' },
    bar: { position: 'absolute', bottom: 5, width: 28, height: 3, borderRadius: 2, backgroundColor: colors.accent },
  });
}
