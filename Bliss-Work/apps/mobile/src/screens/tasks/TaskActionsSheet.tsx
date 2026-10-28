import { useMemo } from 'react';
import { Ban, Check, CheckCheck, ExternalLink, LogOut, MessageSquarePlus, RotateCcw, UserMinus, UserPlus, type LucideIcon } from 'lucide-react-native';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { formatTaskInstant } from '@taskboard/app/lib/taskDates';
import { Modal } from '../../components/Modal';
import { STATUS_LABEL } from '../../lib/taskStatus';
import type { RoleButton, RoleKey, TaskRow } from '../../lib/taskFeed';
import { radius, spacing, type ThemeColors } from '../../constants/theme';
import { useThemeColors } from '../../theme/ThemeProvider';

interface Props {
  row: TaskRow | null;
  /** The buttons this user's role allows on this task (see `roleActions`). */
  buttons: readonly RoleButton[];
  /** Show "Add people" (creator, task still has an open assignment). */
  canAdd: boolean;
  onClose: () => void;
  onOpen: (row: TaskRow) => void;
  onButton: (row: TaskRow, key: RoleKey) => void;
  onAddPeople: (row: TaskRow) => void;
  /** Hide the Open tile (the sheet is already on that task's details). */
  hideOpen?: boolean;
}

const ICON: Record<RoleKey, LucideIcon> = {
  acknowledge: CheckCheck,
  ignore: Ban,
  complete: Check,
  leave: LogOut,
  withdraw: UserMinus,
  review: MessageSquarePlus,
  reassign: RotateCcw,
};

/**
 * Quick Actions bottom sheet for one task. Only things the backend can really do are
 * offered, by the user's role: Acknowledge / Ignore (then Complete / Leave) for an assignee, Withdraw / Write Review
 * for the creator (Reassign once it is completed), opening the task, and — for a task I created — adding people to it. There is no
 * comment or share API, so those tiles are not drawn.
 */
export function TaskActionsSheet({ row, buttons, canAdd, onClose, onOpen, onButton, onAddPeople, hideOpen }: Props) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);

  const tile = (key: string, label: string, Icon: LucideIcon, onPress: () => void) => (
    <Pressable key={key} onPress={onPress} style={({ pressed }) => [styles.tile, pressed && styles.pressed]} accessibilityRole="button" accessibilityLabel={label}>
      <Icon size={22} color={colors.icon} />
      <Text style={styles.tileLabel} numberOfLines={1}>
        {label}
      </Text>
    </Pressable>
  );

  return (
    <Modal visible={row !== null} onClose={onClose} title="Quick Actions" variant="bottom" maxHeight="70%">
      {row ? (
        <View style={styles.wrap}>
          <Text style={styles.taskTitle} numberOfLines={2}>
            {row.title}
          </Text>
          <View style={styles.grid}>
            {hideOpen ? null : tile('open', 'Open', ExternalLink, () => onOpen(row))}
            {buttons.map((b) => tile(b.key, b.label, ICON[b.key], () => onButton(row, b.key)))}
            {canAdd ? tile('people', 'Add people', UserPlus, () => onAddPeople(row)) : null}
          </View>
          <View style={styles.info}>
            <Text style={styles.infoLabel}>Status</Text>
            <Text style={styles.infoValue}>{STATUS_LABEL[row.status]}</Text>
          </View>
          <View style={styles.info}>
            <Text style={styles.infoLabel}>{row.assigned ? 'Assigned' : 'Created'}</Text>
            <Text style={styles.infoValue}>{formatTaskInstant(row.at)}</Text>
          </View>
          {row.deadlineAt ? (
            <View style={styles.info}>
              <Text style={styles.infoLabel}>Due</Text>
              <Text style={styles.infoValue}>{formatTaskInstant(row.deadlineAt)}</Text>
            </View>
          ) : null}
          <Pressable onPress={onClose} style={({ pressed }) => [styles.close, pressed && styles.pressed]} accessibilityRole="button">
            <Text style={styles.closeText}>Close</Text>
          </Pressable>
        </View>
      ) : null}
    </Modal>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    wrap: { gap: spacing.md },
    taskTitle: { fontSize: 15, fontWeight: '600', color: colors.textSecondary },
    grid: { flexDirection: 'row', flexWrap: 'wrap', gap: spacing.sm },
    // Three equal columns whatever the width: (100% - 2 gaps) / 3.
    tile: {
      flexBasis: '31%',
      flexGrow: 1,
      minHeight: 76,
      gap: spacing.xs,
      alignItems: 'center',
      justifyContent: 'center',
      paddingHorizontal: spacing.xs,
      borderRadius: radius.card,
      borderWidth: 1,
      borderColor: colors.border,
      backgroundColor: colors.surface2,
    },
    pressed: { opacity: 0.75 },
    tileLabel: { fontSize: 13, fontWeight: '600', color: colors.fg },
    info: { flexDirection: 'row', justifyContent: 'space-between', gap: spacing.md, paddingVertical: 2 },
    infoLabel: { fontSize: 13, color: colors.muted },
    infoValue: { flexShrink: 1, fontSize: 13, fontWeight: '600', color: colors.fg, textAlign: 'right' },
    close: { minHeight: 48, borderRadius: radius.pill, borderWidth: 1, borderColor: colors.accent, alignItems: 'center', justifyContent: 'center', marginTop: spacing.xs },
    closeText: { fontSize: 15, fontWeight: '700', color: colors.accent },
  });
}
