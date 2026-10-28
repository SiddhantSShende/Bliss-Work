import { useMemo, useRef, useState } from 'react';
import { Search, X } from 'lucide-react-native';
import { Pressable, StyleSheet, TextInput, View } from 'react-native';
import { withAlpha } from '../lib/color';
import { type ThemeColors } from '../constants/theme';
import { useThemeColors } from '../theme/ThemeProvider';

/** One placeholder for all three Quick Access tabs: the field searches whatever the tab lists. */
export const QUICK_SEARCH_PLACEHOLDER = 'Type a name, channel or task...';

interface QuickSearchProps {
  value: string;
  onChangeText: (text: string) => void;
}

/**
 * Quick Access's search field: a rounded translucent field with a leading search icon and, once something is
 * typed, a clear (×). The × only empties the query — it never closes the sheet or changes tab — and the field
 * keeps the keyboard so the next query can be typed straight away.
 */
export function QuickSearch({ value, onChangeText }: QuickSearchProps) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const [focused, setFocused] = useState(false);
  const input = useRef<TextInput>(null);
  return (
    <View style={[styles.container, focused && styles.focused]}>
      <Search size={20} color={colors.muted} />
      <TextInput
        ref={input}
        value={value}
        onChangeText={onChangeText}
        placeholder={QUICK_SEARCH_PLACEHOLDER}
        placeholderTextColor={colors.muted}
        style={styles.input}
        autoCapitalize="none"
        autoCorrect={false}
        onFocus={() => setFocused(true)}
        onBlur={() => setFocused(false)}
        returnKeyType="search"
        accessibilityLabel="Search"
      />
      {value.length > 0 ? (
        <Pressable
          onPress={() => {
            onChangeText('');
            input.current?.focus();
          }}
          hitSlop={10}
          style={styles.clear}
          accessibilityRole="button"
          accessibilityLabel="Clear search"
        >
          <X size={14} color={colors.bgSolid} strokeWidth={3} />
        </Pressable>
      ) : null}
    </View>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    container: {
      flexDirection: 'row',
      alignItems: 'center',
      gap: 12,
      height: 52,
      paddingHorizontal: 16,
      borderRadius: 18,
      backgroundColor: withAlpha(colors.surface2, 0.7),
      borderWidth: 1,
      borderColor: colors.border,
    },
    focused: { borderColor: withAlpha(colors.accent, 0.7) },
    input: { flex: 1, padding: 0, fontSize: 16, color: colors.fg },
    clear: { width: 22, height: 22, borderRadius: 11, backgroundColor: colors.muted, alignItems: 'center', justifyContent: 'center' },
  });
}
