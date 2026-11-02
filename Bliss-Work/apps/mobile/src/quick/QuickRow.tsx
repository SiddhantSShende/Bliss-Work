import { useMemo, type ReactNode } from 'react';
import { Check, ChevronRight } from 'lucide-react-native';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { withAlpha } from '../lib/color';
import { type ThemeColors } from '../constants/theme';
import { useThemeColors } from '../theme/ThemeProvider';

/** Width of the leading avatar/icon every result row uses, so rows and their separators line up. */
export const QUICK_LEAD = 48;

interface QuickRowProps {
  /** Avatar or icon circle, QUICK_LEAD wide. */
  lead: ReactNode;
  title: string;
  /** Shown only when there is real data for it. */
  subtitle?: string | null;
  selected: boolean;
  onPress: () => void;
  role: 'radio' | 'checkbox' | 'button';
  /** Replaces the default marker (an arrow, or a check once selected). */
  trailing?: ReactNode;
}

/** One search result: a circular lead, name, description, and an arrow; a restrained green glass highlight when picked or pressed. */
export function QuickRow({ lead, title, subtitle, selected, onPress, role, trailing }: QuickRowProps) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  return (
    <Pressable
      onPress={onPress}
      style={({ pressed }) => [styles.row, (selected || pressed) && styles.rowOn]}
      accessibilityRole={role}
      accessibilityState={role === 'radio' ? { selected } : role === 'checkbox' ? { checked: selected } : { busy: selected }}
      accessibilityLabel={subtitle ? `${title}, ${subtitle}` : title}
    >
      {lead}
      <View style={styles.text}>
        <Text style={styles.title} numberOfLines={1}>
          {title}
        </Text>
        {subtitle ? (
          <Text style={styles.subtitle} numberOfLines={1}>
            {subtitle}
          </Text>
        ) : null}
      </View>
      {trailing ??
        (selected ? (
          <View style={styles.check}>
            <Check size={14} color={colors.accentFg} strokeWidth={3} />
          </View>
        ) : (
          <ChevronRight size={22} color={colors.muted} />
        ))}
    </Pressable>
  );
}

/** Hairline between rows, starting under the text rather than under the avatar. */
export function QuickSeparator() {
  const colors = useThemeColors();
  return <View style={[createStyles(colors).separator, { backgroundColor: withAlpha(colors.border, 0.7) }]} />;
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    row: { flexDirection: 'row', alignItems: 'center', gap: 14, minHeight: 68, marginHorizontal: 12, paddingHorizontal: 12, paddingVertical: 10, borderRadius: 18, borderWidth: 1, borderColor: 'transparent' },
    rowOn: { backgroundColor: withAlpha(colors.accent, 0.14), borderColor: withAlpha(colors.accent, 0.32) },
    text: { flex: 1, minWidth: 0, gap: 2 },
    title: { fontSize: 18, fontWeight: '600', color: colors.fg },
    subtitle: { fontSize: 14, color: colors.muted },
    check: { width: 24, height: 24, borderRadius: 12, backgroundColor: colors.accent, alignItems: 'center', justifyContent: 'center' },
    separator: { height: StyleSheet.hairlineWidth * 2, marginLeft: 12 + 12 + QUICK_LEAD + 14, marginRight: 24 },
  });
}
