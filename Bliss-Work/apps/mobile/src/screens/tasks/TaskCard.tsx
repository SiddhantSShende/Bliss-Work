import { memo, useMemo } from 'react';
import { ActivityIndicator, Pressable, StyleSheet, Text, View } from 'react-native';
import { MoreVertical } from 'lucide-react-native';
import { formatTaskInstant } from '@taskboard/app/lib/taskDates';
import { Avatar } from '../../components/Avatar';
import { GlassSurface } from '../../components/glass/GlassSurface';
import { withAlpha } from '../../lib/color';
import { STATUS_LABEL, statusTone } from '../../lib/taskStatus';
import { inlineActions, PRIMARY_ROLE_KEYS, reassignState, type RoleButton, type RoleKey, type TaskRow } from '../../lib/taskFeed';
import { radius, spacing, type ThemeColors } from '../../constants/theme';
import { useThemeColors } from '../../theme/ThemeProvider';

interface Props {
  row: TaskRow;
  /** The buttons this user's role allows on this task (Complete/Leave for an assignee, Withdraw/Write Review for the creator). */
  buttons: readonly RoleButton[];
  /** The button currently being worked on for THIS task, if any (disables the others, spins this one). */
  busy?: RoleKey;
  onOpen: (row: TaskRow) => void;
  onMenu: (row: TaskRow) => void;
  onButton: (row: TaskRow, key: RoleKey) => void;
}

const namesLine = (prefix: string, names: string[]) => {
  if (names.length === 0) return '';
  const shown = names.slice(0, 2).join(', ');
  return `${prefix} ${shown}${names.length > 2 ? ` +${names.length - 2} more` : ''}`;
};

/**
 * One task as a glass card: who it is from / to, its status, a short description, when
 * it arrived and when it is due, and — only when the server allows them — the actions.
 * Every field comes from the task itself; priority, category and attachments are not
 * on the backend's task model, so they are not drawn. A title or description that is
 * too long is cut with an ellipsis (2 lines each) instead of stretching the card.
 */
export const TaskCard = memo(function TaskCardImpl({ row, buttons, busy, onOpen, onMenu, onButton }: Props) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const tone = statusTone(row.status, colors);
  const peopleNames = row.people.map((p) => p.name);
  const who = row.assigned ? namesLine('from', [row.creatorName]) + (peopleNames.length ? ` · ${namesLine('with', peopleNames)}` : '') : namesLine('to', peopleNames);
  const avatarName = row.assigned ? row.creatorName : peopleNames[0] ?? row.creatorName;
  const when = row.assigned ? 'Assigned' : 'Created';
  const missed = row.status === 'MISSED' && row.missedAt;
  const reassigned = reassignState(row.assigned);
  const done = row.progress && row.sent && !row.assigned ? `${row.progress.done}/${row.progress.total} done` : null;

  const press = (b: RoleButton) => {
    const filled = PRIMARY_ROLE_KEYS.has(b.key);
    return (
      <Pressable
        key={b.key}
        onPress={() => onButton(row, b.key)}
        disabled={busy !== undefined}
        style={({ pressed }) => [styles.actionBtn, filled ? styles.actionPrimary : styles.actionSecondary, pressed && styles.pressed, busy !== undefined && busy !== b.key && styles.dim]}
        accessibilityRole="button"
        accessibilityLabel={`${b.label} task ${row.title}`}
      >
        {busy === b.key ? (
          <ActivityIndicator size="small" color={filled ? colors.accentFg : colors.accent} />
        ) : (
          <Text style={[styles.actionText, filled ? styles.actionTextPrimary : styles.actionTextSecondary]} numberOfLines={1}>
            {b.label}
          </Text>
        )}
      </Pressable>
    );
  };
  // Two buttons to a row, equal width and height; a lone button fills its row. Past two rows the rest live in the ⋮ sheet.
  const inline = inlineActions(buttons);
  const rowsOfButtons = Array.from({ length: Math.ceil(inline.length / 2) }, (_, i) => inline.slice(i * 2, i * 2 + 2));

  return (
    <GlassSurface blur={false} style={styles.card}>
      <Pressable
        onPress={() => onOpen(row)}
        onLongPress={() => onMenu(row)}
        style={({ pressed }) => [styles.body, pressed && styles.pressed]}
        accessibilityRole="button"
        accessibilityLabel={`${row.title}. ${STATUS_LABEL[row.status]}. ${who}`}
      >
        <View style={styles.top}>
          <Avatar name={avatarName} size={40} />
          <View style={styles.titleCol}>
            <Text style={styles.title} numberOfLines={2}>
              {row.title}
            </Text>
            {who ? (
              <Text style={styles.who} numberOfLines={1}>
                {who}
              </Text>
            ) : null}
          </View>
          <Pressable onPress={() => onMenu(row)} hitSlop={10} style={styles.menuBtn} accessibilityRole="button" accessibilityLabel="Task actions">
            <MoreVertical size={18} color={colors.muted} />
          </Pressable>
        </View>

        <View style={styles.badges}>
          <View style={[styles.pill, { backgroundColor: withAlpha(tone, 0.16), borderColor: withAlpha(tone, 0.45) }]}>
            <Text style={[styles.pillText, { color: tone }]} numberOfLines={1}>
              {STATUS_LABEL[row.status]}
            </Text>
          </View>
          {reassigned ? (
            <View
              style={[styles.pill, { backgroundColor: withAlpha(reassigned === 'pending' ? colors.warning : colors.success, 0.16), borderColor: withAlpha(reassigned === 'pending' ? colors.warning : colors.success, 0.45) }]}
              accessibilityLabel={reassigned === 'pending' ? 'Reassigned to you, not acknowledged yet' : 'Reassignment acknowledged'}
            >
              <Text style={[styles.pillText, { color: reassigned === 'pending' ? colors.warning : colors.success }]} numberOfLines={1}>
                {reassigned === 'pending' ? 'Reassigned' : 'Reassignment acknowledged'}
              </Text>
            </View>
          ) : null}
          {done ? (
            <View style={[styles.pill, { backgroundColor: colors.surface2, borderColor: colors.border }]}>
              <Text style={[styles.pillText, { color: colors.textSecondary }]} numberOfLines={1}>
                {done}
              </Text>
            </View>
          ) : null}
        </View>

        {row.description.trim() ? (
          <Text style={styles.description} numberOfLines={2}>
            {row.description.trim()}
          </Text>
        ) : null}

        <View style={styles.meta}>
          <Text style={styles.metaText} numberOfLines={1}>
            {when} {formatTaskInstant(row.at)}
          </Text>
          {missed ? (
            <Text style={[styles.metaText, { color: colors.danger }]} numberOfLines={1}>
              Missed {formatTaskInstant(row.missedAt)}
            </Text>
          ) : row.deadlineAt ? (
            <Text style={styles.metaText} numberOfLines={1}>
              Due {formatTaskInstant(row.deadlineAt)}
            </Text>
          ) : null}
        </View>

        {rowsOfButtons.map((pair, i) => (
          <View key={i} style={styles.actions}>
            {pair.map(press)}
          </View>
        ))}
      </Pressable>
    </GlassSurface>
  );
});

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    card: { alignSelf: 'stretch' },
    body: { padding: spacing.lg, gap: spacing.sm },
    pressed: { opacity: 0.85 },
    dim: { opacity: 0.5 },
    top: { flexDirection: 'row', alignItems: 'flex-start', gap: spacing.md },
    titleCol: { flex: 1, minWidth: 0, gap: 2 },
    title: { fontSize: 16, lineHeight: 21, fontWeight: '700', color: colors.fg },
    who: { fontSize: 13, color: colors.muted },
    menuBtn: { width: 28, height: 28, alignItems: 'center', justifyContent: 'center', marginRight: -6, marginTop: -2 },
    badges: { flexDirection: 'row', flexWrap: 'wrap', gap: spacing.sm },
    pill: { paddingHorizontal: spacing.md, paddingVertical: 3, borderRadius: radius.pill, borderWidth: 1, maxWidth: '100%' },
    pillText: { fontSize: 12, fontWeight: '700' },
    description: { fontSize: 14, lineHeight: 20, color: colors.textSecondary },
    meta: { gap: 2 },
    metaText: { fontSize: 12, color: colors.muted },
    actions: { flexDirection: 'row', gap: spacing.md },
    actionBtn: { flex: 1, minHeight: 44, borderRadius: radius.pill, alignItems: 'center', justifyContent: 'center', paddingHorizontal: spacing.md, borderWidth: 1 },
    actionPrimary: { backgroundColor: colors.accent, borderColor: colors.accent },
    actionSecondary: { backgroundColor: 'transparent', borderColor: colors.accent },
    actionText: { fontSize: 14, fontWeight: '700' },
    actionTextPrimary: { color: colors.accentFg },
    actionTextSecondary: { color: colors.accent },
  });
}
