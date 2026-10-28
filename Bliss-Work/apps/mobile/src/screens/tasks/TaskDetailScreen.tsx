import { useMemo } from 'react';
import { ArrowLeft, MoreVertical } from 'lucide-react-native';
import { ActivityIndicator, Pressable, ScrollView, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import type { AssigneeStatus } from '@taskboard/shared';
import { formatTaskInstant } from '@taskboard/app/lib/taskDates';
import { useSession } from '@taskboard/app/store/session';
import { useDirectory } from '../../hooks/useDirectory';
import { useSentTasks, useTaskDetail } from '../../hooks/useTasks';
import { Avatar } from '../../components/Avatar';
import { EmptyState } from '../../components/EmptyState';
import { GlassSurface } from '../../components/glass/GlassSurface';
import { ErrorState, LoadingState } from '../../components/QueryState';
import { withAlpha } from '../../lib/color';
import { STATUS_LABEL, statusTone } from '../../lib/taskStatus';
import { makeNameOf } from '../../lib/you';
import { buildTaskRows, inlineActions, PRIMARY_ROLE_KEYS, reassignState, type RoleKey, type TaskRow } from '../../lib/taskFeed';
import { radius, spacing, type ThemeColors } from '../../constants/theme';
import type { TasksStackParamList } from '../../navigation/types';
import { useThemeColors } from '../../theme/ThemeProvider';
import { useTaskRowActions } from './useTaskRowActions';

type Props = NativeStackScreenProps<TasksStackParamList, 'TaskDetail'>;

interface Person {
  id: string;
  name: string;
  status: AssigneeStatus;
  /** The moment that status was reached, when the backend says so. */
  at?: string | null;
  /** The creator's review of this person, when there is one. */
  review?: string | null;
  reviewRating?: number | null;
}

/**
 * Task Details. Two views of the same screen:
 *  - the assignee's own view (`taskDetail`): everything the server knows about my assignment
 *    — status, who sent it, who else is on it, every milestone — and the buttons the server
 *    allows me right now (Complete / Leave, or Acknowledge / Ignore);
 *  - the creator's view (`view: 'sent'`) of a task I created but am not on, built from the
 *    loaded sent list (there is no per-task endpoint for a creator): per-assignee statuses,
 *    created time and deadline, with Add people.
 * Priority, category and attachments are not on the task model, so they are not drawn.
 */
export function TaskDetailScreen({ route, navigation }: Props) {
  const { taskId, view } = route.params;
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const insets = useSafeAreaInsets();
  const me = useSession((s) => s.user?.id);
  const directory = useDirectory('');
  const nameById = useMemo(() => new Map(directory.all.map((u) => [u.id, u.displayName])), [directory.all]);
  const nameOf = useMemo(() => makeNameOf(me, nameById), [me, nameById]);

  const asSender = view === 'sent';
  const detail = useTaskDetail(asSender ? undefined : taskId);
  const sent = useSentTasks();
  const sentTask = useMemo(() => sent.data?.pages.flat().find((t) => t.taskId === taskId), [sent.data, taskId]);

  const task = asSender ? undefined : detail.data;
  const row: TaskRow | undefined = useMemo(
    () => (asSender ? (sentTask ? buildTaskRows([], [sentTask], me, nameOf)[0] : undefined) : task ? buildTaskRows([task], sentTask ? [sentTask] : [], me, nameOf)[0] : undefined),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [asSender, sentTask, task, me, nameById],
  );
  // Leaving a task takes it off my list: go back once the backend has accepted it.
  const rowActions = useTaskRowActions(navigation, { hideOpen: true, onLeft: () => navigation.goBack() });

  const people: Person[] = useMemo(() => {
    if (task) {
      const fromList = task.participants.map((p) => ({ id: p.userId, name: nameOf(p.userId, p.username), status: p.status }));
      // The assignee's own row, with its own timeline, if the server did not list me among the participants.
      return fromList;
    }
    if (sentTask) {
      return sentTask.assignees.map((a) => ({
        id: a.assigneeId,
        name: nameOf(a.assigneeId, a.assigneeUsername),
        status: a.status,
        at: a.completedAt ?? a.missedAt ?? a.leftAt ?? a.ignoredAt ?? a.acknowledgedAt ?? a.assignedAt ?? null,
        review: a.review,
        reviewRating: a.reviewRating,
      }));
    }
    return [];
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [task, sentTask, nameById]);

  const timeline: { label: string; at?: string | null }[] = task
    ? [
        { label: 'Assigned', at: task.assignedAt },
        { label: 'Reassigned', at: task.reassignCount ? task.reassignedAt : null },
        { label: 'Due', at: task.deadlineAt },
        { label: 'Acknowledged', at: task.acknowledgedAt },
        { label: 'Completed', at: task.completedAt },
        { label: 'Missed', at: task.missedAt },
        { label: 'Left', at: task.leftAt },
        { label: 'Ignored', at: task.ignoredAt },
        { label: 'Reviewed', at: task.reviewedAt },
      ]
    : sentTask
      ? [
          { label: 'Created', at: sentTask.createdAt },
          { label: 'Due', at: sentTask.deadlineAt },
        ]
      : [];

  const loading = asSender ? sent.isLoading : detail.isLoading;
  const failed = asSender ? false : detail.isError || (!detail.isLoading && !task);
  const notFound = asSender && !sent.isLoading && !sentTask;
  const tone = row ? statusTone(row.status, colors) : colors.muted;
  const reassigned = reassignState(row?.assigned);
  const buttons = row ? rowActions.buttonsFor(row) : [];
  const canAdd = row ? rowActions.canAddFor(row) : false;
  const busy: RoleKey | undefined = row ? rowActions.busyFor(row) : undefined;
  const inline = inlineActions(buttons);
  const rows2 = Array.from({ length: Math.ceil(inline.length / 2) }, (_, i) => inline.slice(i * 2, i * 2 + 2));

  return (
    <View style={[styles.flex, { paddingTop: insets.top }]}>
      <View style={styles.header}>
        <Pressable onPress={() => navigation.goBack()} hitSlop={10} style={styles.headerBtn} accessibilityRole="button" accessibilityLabel="Back">
          <ArrowLeft size={22} color={colors.fg} />
        </Pressable>
        <Text style={styles.headerTitle} accessibilityRole="header">
          Task Details
        </Text>
        <Pressable
          onPress={() => row && rowActions.setMenuRow(row)}
          disabled={!row}
          hitSlop={10}
          style={styles.headerBtn}
          accessibilityRole="button"
          accessibilityLabel="More options"
        >
          <MoreVertical size={22} color={row ? colors.fg : colors.muted} />
        </Pressable>
      </View>

      {loading ? (
        <LoadingState label="Loading task..." />
      ) : failed ? (
        <ErrorState title="Unable to load this task" error={detail.error} onRetry={() => void detail.refetch()} />
      ) : notFound || !row ? (
        <GlassSurface blur={false} style={styles.stateCard}>
          <EmptyState icon={ArrowLeft} title="Task not found" subtitle="It may have been removed, or it is not in the part of your list that has loaded." />
        </GlassSurface>
      ) : (
        <>
          <ScrollView contentContainerStyle={styles.content} keyboardShouldPersistTaps="handled">
            <GlassSurface style={styles.fullWidth}>
              <View style={styles.hero}>
                <Avatar name={row.assigned ? row.creatorName : people[0]?.name ?? row.creatorName} size={52} />
                <View style={styles.heroText}>
                  <Text style={styles.title}>{row.title}</Text>
                  <Text style={styles.from} numberOfLines={2}>
                    {row.assigned ? `from ${row.creatorName}` : `created by You`}
                  </Text>
                  <View style={[styles.pill, { backgroundColor: withAlpha(tone, 0.16), borderColor: withAlpha(tone, 0.45) }]}>
                    <Text style={[styles.pillText, { color: tone }]}>{STATUS_LABEL[row.status]}</Text>
                  </View>
                  {reassigned ? (
                    <View
                      style={[styles.pill, { backgroundColor: withAlpha(reassigned === 'pending' ? colors.warning : colors.success, 0.16), borderColor: withAlpha(reassigned === 'pending' ? colors.warning : colors.success, 0.45) }]}
                      accessibilityLabel={reassigned === 'pending' ? 'Reassigned to you, not acknowledged yet' : 'Reassignment acknowledged'}
                    >
                      <Text style={[styles.pillText, { color: reassigned === 'pending' ? colors.warning : colors.success }]}>
                        {reassigned === 'pending' ? 'Reassigned · acknowledge to start' : 'Reassignment acknowledged'}
                      </Text>
                    </View>
                  ) : null}
                </View>
              </View>
            </GlassSurface>

            <GlassSurface style={styles.fullWidth}>
              <View style={styles.section}>
                <Text style={styles.sectionTitle}>Description</Text>
                <Text style={styles.description}>{row.description.trim() || 'No description.'}</Text>
              </View>
            </GlassSurface>

            {timeline.some((t) => t.at) ? (
              <GlassSurface style={styles.fullWidth}>
                <View style={styles.rows}>
                  {timeline
                    .filter((t) => t.at && formatTaskInstant(t.at))
                    .map((t, i) => (
                      <View key={t.label} style={[styles.infoRow, i > 0 && styles.infoDivider]}>
                        <Text style={styles.infoLabel}>{t.label}</Text>
                        <Text style={[styles.infoValue, t.label === 'Missed' && { color: colors.danger }]}>{formatTaskInstant(t.at)}</Text>
                      </View>
                    ))}
                </View>
              </GlassSurface>
            ) : null}

            {people.length > 0 ? (
              <GlassSurface style={styles.fullWidth}>
                <View style={styles.section}>
                  <Text style={styles.sectionTitle}>{row.assigned ? 'People on this task' : 'Assigned to'}</Text>
                  {people.map((p, i) => {
                    const t = statusTone(p.status, colors);
                    return (
                      <View key={p.id} style={[styles.personRow, i > 0 && styles.infoDivider]}>
                        <Avatar name={p.name} size={34} />
                        <View style={styles.personText}>
                          <Text style={styles.personName} numberOfLines={1}>
                            {p.name}
                          </Text>
                          {p.at && formatTaskInstant(p.at) ? (
                            <Text style={styles.personMeta} numberOfLines={1}>
                              {formatTaskInstant(p.at)}
                            </Text>
                          ) : null}
                          {p.review ? (
                            <Text style={styles.personReview} numberOfLines={3}>
                              {p.reviewRating ? `${'★'.repeat(p.reviewRating)} ` : ''}
                              {p.review}
                            </Text>
                          ) : null}
                        </View>
                        <View style={[styles.pill, { backgroundColor: withAlpha(t, 0.16), borderColor: withAlpha(t, 0.45) }]}>
                          <Text style={[styles.pillText, { color: t }]} numberOfLines={1}>
                            {STATUS_LABEL[p.status]}
                          </Text>
                        </View>
                      </View>
                    );
                  })}
                </View>
              </GlassSurface>
            ) : null}

            {task?.review ? (
              <GlassSurface style={styles.fullWidth}>
                <View style={styles.section}>
                  <Text style={styles.sectionTitle}>Review{task.reviewRating ? ` · ${task.reviewRating}/5` : ''}</Text>
                  <Text style={styles.description}>{task.review}</Text>
                </View>
              </GlassSurface>
            ) : null}
          </ScrollView>

          {/* Outside the scroll area: the actions stay reachable however long the task is. */}
          {buttons.length > 0 || canAdd ? (
            <View style={[styles.footer, { paddingBottom: spacing.md }]}>
              {rows2.map((pair, i) => (
                <View key={i} style={styles.btnRow}>
                  {pair.map((b) => {
                    const filled = PRIMARY_ROLE_KEYS.has(b.key);
                    return (
                      <Pressable
                        key={b.key}
                        onPress={() => rowActions.run(row, b.key)}
                        disabled={busy !== undefined}
                        style={({ pressed }) => [styles.btn, filled ? styles.btnPrimary : styles.btnSecondary, pressed && styles.pressed, busy !== undefined && busy !== b.key && styles.dim]}
                        accessibilityRole="button"
                        accessibilityLabel={b.label}
                      >
                        {busy === b.key ? <ActivityIndicator color={filled ? colors.accentFg : colors.accent} /> : <Text style={filled ? styles.btnPrimaryText : styles.btnSecondaryText} numberOfLines={1}>{b.label}</Text>}
                      </Pressable>
                    );
                  })}
                </View>
              ))}
              {canAdd ? (
                <Pressable onPress={() => rowActions.addPeople(row)} style={({ pressed }) => [styles.btn, styles.btnSecondary, pressed && styles.pressed]} accessibilityRole="button">
                  <Text style={styles.btnSecondaryText}>Add people</Text>
                </Pressable>
              ) : null}
            </View>
          ) : null}
        </>
      )}

      {rowActions.sheets}
    </View>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    flex: { flex: 1, backgroundColor: colors.bg },
    fullWidth: { alignSelf: 'stretch' },
    header: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', paddingHorizontal: spacing.md, minHeight: 56 },
    headerBtn: { width: 44, height: 44, alignItems: 'center', justifyContent: 'center' },
    headerTitle: { fontSize: 18, fontWeight: '700', color: colors.fg },
    stateCard: { marginHorizontal: spacing.lg, marginTop: spacing.lg },
    content: { padding: spacing.lg, gap: spacing.md, paddingBottom: spacing.xl },
    hero: { flexDirection: 'row', alignItems: 'flex-start', gap: spacing.md, padding: spacing.lg },
    heroText: { flex: 1, minWidth: 0, gap: spacing.xs, alignItems: 'flex-start' },
    title: { fontSize: 20, lineHeight: 26, fontWeight: '700', color: colors.fg },
    from: { fontSize: 14, color: colors.muted },
    pill: { paddingHorizontal: spacing.md, paddingVertical: 3, borderRadius: radius.pill, borderWidth: 1, maxWidth: '100%', marginTop: 2 },
    pillText: { fontSize: 12, fontWeight: '700' },
    section: { padding: spacing.lg, gap: spacing.sm },
    sectionTitle: { fontSize: 16, fontWeight: '700', color: colors.fg },
    description: { fontSize: 15, lineHeight: 22, color: colors.textSecondary },
    rows: { paddingHorizontal: spacing.lg, paddingVertical: spacing.xs },
    infoRow: { flexDirection: 'row', justifyContent: 'space-between', alignItems: 'center', gap: spacing.md, minHeight: 48 },
    infoDivider: { borderTopWidth: StyleSheet.hairlineWidth, borderTopColor: colors.border },
    infoLabel: { fontSize: 14, color: colors.muted },
    infoValue: { flexShrink: 1, fontSize: 14, fontWeight: '600', color: colors.fg, textAlign: 'right' },
    personRow: { flexDirection: 'row', alignItems: 'center', gap: spacing.md, paddingVertical: spacing.sm },
    personText: { flex: 1, minWidth: 0 },
    personName: { fontSize: 15, fontWeight: '600', color: colors.fg },
    personMeta: { fontSize: 12, color: colors.muted, marginTop: 1 },
    personReview: { fontSize: 13, lineHeight: 18, color: colors.textSecondary, marginTop: 4 },
    footer: { paddingHorizontal: spacing.lg, paddingTop: spacing.md, gap: spacing.sm, borderTopWidth: StyleSheet.hairlineWidth, borderTopColor: colors.border },
    btnRow: { flexDirection: 'row', gap: spacing.md },
    btn: { flex: 1, minHeight: 52, borderRadius: radius.pill, alignItems: 'center', justifyContent: 'center', borderWidth: 1, paddingHorizontal: spacing.md },
    btnPrimary: { backgroundColor: colors.accent, borderColor: colors.accent },
    btnPrimaryText: { fontSize: 16, fontWeight: '700', color: colors.accentFg },
    btnSecondary: { backgroundColor: 'transparent', borderColor: colors.accent },
    btnSecondaryText: { fontSize: 16, fontWeight: '700', color: colors.accent },
    pressed: { opacity: 0.8 },
    dim: { opacity: 0.5 },
  });
}
