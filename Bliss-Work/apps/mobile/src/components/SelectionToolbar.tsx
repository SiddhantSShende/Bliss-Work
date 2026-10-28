import { useMemo } from 'react';
import { Forward, Trash2, X } from 'lucide-react-native';
import { ActivityIndicator, Pressable, StyleSheet, Text, View } from 'react-native';
import { selectionLabel, type SelectionPurpose } from '../lib/messageSelection';
import { spacing, type ThemeColors } from '../constants/theme';
import { useThemeColors } from '../theme/ThemeProvider';

interface Props {
  purpose: SelectionPurpose;
  /** How many messages are ticked — the label is derived from this number, never hardcoded. */
  count: number;
  /** Disables the actions while a forward/delete is running. */
  busy?: boolean;
  onCancel: () => void;
  onForward: () => void;
  onDelete: () => void;
}

/**
 * The top bar while messages are being selected (it replaces the chat header): a close button, the live
 * "N messages selected" count, and the action(s) for what the selection is for — Forward, Delete, or both for the
 * plain "Select messages" mode. An action is disabled while nothing is ticked.
 */
export function SelectionToolbar({ purpose, count, busy, onCancel, onForward, onDelete }: Props) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const disabled = count === 0 || !!busy;
  const showForward = purpose === 'forward' || purpose === 'select';
  const showDelete = purpose === 'delete' || purpose === 'select';

  return (
    <View style={styles.bar}>
      <Pressable onPress={onCancel} hitSlop={10} style={styles.close} accessibilityRole="button" accessibilityLabel="Cancel selection">
        <X size={22} color={colors.fg} />
      </Pressable>
      <Text style={styles.count} numberOfLines={1} accessibilityLiveRegion="polite" accessibilityRole="header">
        {selectionLabel(count)}
      </Text>
      {busy ? <ActivityIndicator color={colors.accent} /> : null}
      {showForward ? (
        <Pressable
          onPress={onForward}
          disabled={disabled}
          hitSlop={8}
          style={[styles.action, disabled && styles.disabled]}
          accessibilityRole="button"
          accessibilityLabel={count === 0 ? 'Forward, select at least one message' : `Forward ${count} ${count === 1 ? 'message' : 'messages'}`}
          accessibilityState={{ disabled }}
        >
          <Forward size={18} color={disabled ? colors.muted : colors.accent} />
          <Text style={[styles.actionText, { color: disabled ? colors.muted : colors.accent }]}>Forward</Text>
        </Pressable>
      ) : null}
      {showDelete ? (
        <Pressable
          onPress={onDelete}
          disabled={disabled}
          hitSlop={8}
          style={[styles.action, disabled && styles.disabled]}
          accessibilityRole="button"
          accessibilityLabel={count === 0 ? 'Delete, select at least one message' : `Delete ${count} ${count === 1 ? 'message' : 'messages'}`}
          accessibilityState={{ disabled }}
        >
          <Trash2 size={18} color={disabled ? colors.muted : colors.danger} />
          <Text style={[styles.actionText, { color: disabled ? colors.muted : colors.danger }]}>Delete</Text>
        </Pressable>
      ) : null}
    </View>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    bar: {
      flexDirection: 'row',
      alignItems: 'center',
      gap: spacing.sm,
      paddingHorizontal: spacing.lg,
      paddingVertical: spacing.md,
      borderBottomWidth: 1,
      borderBottomColor: colors.border,
      backgroundColor: colors.surface,
    },
    close: { padding: 2 },
    count: { flex: 1, fontSize: 16, fontWeight: '700', color: colors.fg },
    action: { flexDirection: 'row', alignItems: 'center', gap: 4, paddingHorizontal: spacing.sm, paddingVertical: spacing.xs },
    actionText: { fontSize: 14, fontWeight: '700' },
    disabled: { opacity: 0.5 },
  });
}
