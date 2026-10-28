import { useMemo } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { GlassSurface } from './glass/GlassSurface';
import { radius, spacing, type ThemeColors } from '../constants/theme';
import { useThemeColors } from '../theme/ThemeProvider';

export interface SegmentSpec<T extends string> {
  key: T;
  label: string;
}

interface Props<T extends string> {
  tabs: readonly SegmentSpec<T>[];
  active: T;
  onChange: (key: T) => void;
}

/**
 * A pill-shaped glass segmented control: equal-width segments on one frosted track,
 * the active one lit in the theme's accent (tinted fill + accent edge + accent label).
 * Every segment is a full-height touch target; labels are single-line and shrink rather
 * than clip on a narrow phone.
 */
export function SegmentedTabs<T extends string>({ tabs, active, onChange }: Props<T>) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  return (
    <GlassSurface blur={false} borderRadius={radius.pill} style={styles.track}>
      <View style={styles.row} accessibilityRole="tablist">
        {tabs.map((t) => {
          const on = t.key === active;
          return (
            <Pressable
              key={t.key}
              onPress={() => onChange(t.key)}
              style={[styles.segment, on && styles.segmentActive]}
              accessibilityRole="tab"
              accessibilityState={{ selected: on }}
            >
              <Text style={[styles.label, on && styles.labelActive]} numberOfLines={1} adjustsFontSizeToFit minimumFontScale={0.8}>
                {t.label}
              </Text>
            </Pressable>
          );
        })}
      </View>
    </GlassSurface>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    track: { alignSelf: 'stretch', padding: 4 },
    row: { flexDirection: 'row', gap: 4 },
    segment: {
      flex: 1,
      minHeight: 40,
      paddingHorizontal: spacing.sm,
      borderRadius: radius.pill,
      borderWidth: 1,
      borderColor: 'transparent',
      alignItems: 'center',
      justifyContent: 'center',
    },
    segmentActive: { backgroundColor: colors.selected, borderColor: colors.accent },
    label: { fontSize: 14, fontWeight: '600', color: colors.muted },
    labelActive: { color: colors.accent, fontWeight: '700' },
  });
}
