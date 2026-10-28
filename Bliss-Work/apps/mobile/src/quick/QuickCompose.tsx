import { useMemo } from 'react';
import { StyleSheet, Text, TextInput, View } from 'react-native';
import { withAlpha } from '../lib/color';
import { type ThemeColors } from '../constants/theme';
import { useThemeColors } from '../theme/ThemeProvider';

interface QuickInputRowProps {
  value: string;
  onChangeText: (text: string) => void;
  placeholder: string;
  accessibilityLabel: string;
  /** Why nothing was sent (nothing written yet, or the backend's refusal), shown right under the box. */
  error?: string | null;
}

/**
 * The message box, directly under the three tabs. Typing never sends anything: the message goes out when a member
 * or channel in the list below is tapped.
 */
export function QuickInputRow({ value, onChangeText, placeholder, accessibilityLabel, error }: QuickInputRowProps) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  return (
    <View style={styles.wrap}>
      <TextInput
        value={value}
        onChangeText={onChangeText}
        placeholder={placeholder}
        placeholderTextColor={colors.muted}
        style={styles.input}
        multiline
        autoFocus
        accessibilityLabel={accessibilityLabel}
      />
      {error ? (
        <Text style={styles.error} accessibilityRole="alert">
          {error}
        </Text>
      ) : null}
    </View>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    wrap: { paddingHorizontal: 16, paddingTop: 12, paddingBottom: 8, gap: 6 },
    input: {
      minHeight: 50,
      maxHeight: 104,
      paddingHorizontal: 18,
      paddingTop: 14,
      paddingBottom: 14,
      borderRadius: 25,
      backgroundColor: withAlpha(colors.surface2, 0.7),
      borderWidth: 1,
      borderColor: colors.border,
      fontSize: 16,
      color: colors.fg,
    },
    error: { fontSize: 13, color: colors.danger, paddingHorizontal: 8 },
  });
}
