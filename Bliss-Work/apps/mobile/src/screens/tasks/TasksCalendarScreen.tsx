import { useEffect, useMemo, useState } from 'react';
import { ArrowLeft, CheckSquare } from 'lucide-react-native';
import { Pressable, ScrollView, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import { useSession } from '@taskboard/app/store/session';
import { useDirectory } from '../../hooks/useDirectory';
import { useSentTasks, useTasks } from '../../hooks/useTasks';
import { EmptyState } from '../../components/EmptyState';
import { GlassSurface } from '../../components/glass/GlassSurface';
import { MeetingsCalendar } from '../../components/meetings/MeetingsCalendar';
import { ErrorState, LoadingState } from '../../components/QueryState';
import { addMonths, dayKey, sameDay } from '../../lib/meetings';
import { buildTaskRows, tasksByDay } from '../../lib/taskFeed';
import { makeNameOf } from '../../lib/you';
import { spacing, type ThemeColors } from '../../constants/theme';
import type { TasksStackParamList } from '../../navigation/types';
import { useThemeColors } from '../../theme/ThemeProvider';
import { TaskCard } from './TaskCard';
import { useTaskRowActions } from './useTaskRowActions';
import { padForBar, useBarInset } from '../../navigation/barInset';

type Props = NativeStackScreenProps<TasksStackParamList, 'TasksCalendar'>;

/** The calendar looks at the first few pages of tasks I created, then stops: it never pulls an unbounded history. */
const MAX_SENT_PAGES = 4;

/**
 * Tasks on a month calendar. A task sits on its deadline day when it has one, otherwise on
 * the day it reached me (assigned) or was created (sent) — all real dates from the backend.
 * A dot marks every day that has a task; picking a day lists that day's tasks with the same
 * cards (and the same real actions) as the Tasks list, so the two stay in step.
 */
export function TasksCalendarScreen({ navigation }: Props) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const barInset = useBarInset();
  const insets = useSafeAreaInsets();
  const me = useSession((s) => s.user?.id);
  const [selected, setSelected] = useState(() => new Date());
  const [expanded, setExpanded] = useState(true);

  const { assigned } = useTasks();
  const sent = useSentTasks();
  const directory = useDirectory('');
  const { open, run, buttonsFor, busyFor, setMenuRow, sheets } = useTaskRowActions(navigation);

  // Bring in a few more pages of my created tasks so the month is reasonably complete — bounded.
  const pages = sent.data?.pages.length ?? 0;
  useEffect(() => {
    if (sent.hasNextPage && !sent.isFetchingNextPage && pages > 0 && pages < MAX_SENT_PAGES) void sent.fetchNextPage();
  }, [sent, pages]);

  const nameById = useMemo(() => new Map(directory.all.map((u) => [u.id, u.displayName])), [directory.all]);
  const sentItems = useMemo(() => sent.data?.pages.flat(), [sent.data]);
  const nameOf = useMemo(() => makeNameOf(me, nameById), [me, nameById]);
  const rows = useMemo(() => buildTaskRows(assigned.data, sentItems, me, nameOf), [assigned.data, sentItems, me, nameOf]);
  const byDay = useMemo(() => tasksByDay(rows), [rows]);
  const days = useMemo(() => new Set(byDay.keys()), [byDay]);
  const dayRows = byDay.get(dayKey(selected)) ?? [];

  const today = new Date();
  const dayTitle = `${sameDay(selected, today) ? 'Today · ' : ''}${selected.toLocaleDateString(undefined, { month: 'short', day: 'numeric', year: 'numeric' })}`;
  const loading = assigned.isLoading || sent.isLoading;
  const failed = [assigned, sent].find((q) => q.isError && !q.data);

  return (
    <View style={[styles.flex, { paddingTop: insets.top }]}>
      <View style={styles.header}>
        <Pressable onPress={() => navigation.goBack()} hitSlop={10} style={styles.headerBtn} accessibilityRole="button" accessibilityLabel="Back">
          <ArrowLeft size={22} color={colors.fg} />
        </Pressable>
        <Text style={styles.headerTitle} accessibilityRole="header">
          Calendar
        </Text>
        <View style={styles.headerBtn} />
      </View>

      {loading ? (
        <LoadingState label="Loading tasks..." />
      ) : failed ? (
        <ErrorState title="Unable to load tasks" error={failed.error} onRetry={() => void Promise.all([assigned.refetch(), sent.refetch()])} />
      ) : (
        <ScrollView contentContainerStyle={padForBar(styles.content, barInset)} keyboardShouldPersistTaps="handled">
          <MeetingsCalendar
            selected={selected}
            onSelect={setSelected}
            onMonthChange={(delta) => setSelected((d) => addMonths(d, delta))}
            meetingDays={days}
            expanded={expanded}
            onToggleExpanded={() => setExpanded((e) => !e)}
          />

          <View style={styles.dayHeader}>
            <Text style={styles.dayTitle}>{dayTitle}</Text>
            <Text style={styles.dayCount}>
              {dayRows.length} {dayRows.length === 1 ? 'task' : 'tasks'}
            </Text>
          </View>

          {dayRows.length === 0 ? (
            <GlassSurface blur={false} style={styles.fullWidth}>
              <EmptyState icon={CheckSquare} title="No tasks on this day" />
            </GlassSurface>
          ) : (
            dayRows.map((r) => <TaskCard key={r.key} row={r} buttons={buttonsFor(r)} busy={busyFor(r)} onOpen={open} onMenu={setMenuRow} onButton={run} />)
          )}
        </ScrollView>
      )}

      {sheets}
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
    content: { padding: spacing.lg, gap: spacing.md, paddingBottom: spacing.xl },
    dayHeader: { flexDirection: 'row', justifyContent: 'space-between', alignItems: 'center', marginTop: spacing.sm },
    dayTitle: { fontSize: 16, fontWeight: '700', color: colors.fg },
    dayCount: { fontSize: 13, color: colors.muted },
  });
}
