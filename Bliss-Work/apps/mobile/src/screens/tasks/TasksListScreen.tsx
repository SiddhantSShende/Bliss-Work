import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Calendar as CalendarIcon, CheckSquare, Plus, Search, X } from 'lucide-react-native';
import { ActivityIndicator, Animated, FlatList, Pressable, ScrollView, StyleSheet, Text, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import type { ScheduledTaskDTO } from '@taskboard/shared';
import { formatTaskInstant } from '@taskboard/app/lib/taskDates';
import { useSession } from '@taskboard/app/store/session';
import { useDirectory } from '../../hooks/useDirectory';
import { useResetOnTabLeave } from '../../hooks/useResetOnTabLeave';
import { useSentTasks, useTaskSchedules, useTasks } from '../../hooks/useTasks';
import { Avatar } from '../../components/Avatar';
import { Chip } from '../../components/Chip';
import { EmptyState } from '../../components/EmptyState';
import { GlassSurface } from '../../components/glass/GlassSurface';
import { ErrorState } from '../../components/QueryState';
import { SearchInput } from '../../components/SearchInput';
import { SegmentedTabs } from '../../components/SegmentedTabs';
import { STATUS_LABEL } from '../../lib/taskStatus';
import { makeNameOf } from '../../lib/you';
import {
  buildTaskRows,
  describeRecurrence,
  filterTaskRows,
  matchesScheduleQuery,
  peopleOf,
  sortSchedules,
  windowRows,
  type TaskPerson,
  type TaskStatusFilter,
  type TaskTab,
} from '../../lib/taskFeed';
import { radius, spacing, type ThemeColors } from '../../constants/theme';
import type { TasksStackParamList } from '../../navigation/types';
import { useThemeColors } from '../../theme/ThemeProvider';
import { TaskCard } from './TaskCard';
import { useTaskRowActions } from './useTaskRowActions';
import { padForBar, useBarInset } from '../../navigation/barInset';

type Props = NativeStackScreenProps<TasksStackParamList, 'TasksList'>;

/** How many task cards are mounted at first, and added each time the list is scrolled to its end. */
const BATCH = 10;
/** People shown in the People panel. */
const MAX_PEOPLE = 12;

const TABS = [
  { key: 'all', label: 'All' },
  { key: 'mine', label: 'My Tasks' },
  { key: 'assigned', label: 'Assigned to Me' },
] as const;

/** The status chips, in the order the design shows them (Scheduled is only meaningful for tasks I create). */
const STATUS_CHIPS: readonly TaskStatusFilter[] = ['SENT', 'ACKNOWLEDGED', 'COMPLETED', 'LEFT', 'IGNORED', 'MISSED', 'SCHEDULED'];

const chipLabel = (s: TaskStatusFilter) => (s === 'SCHEDULED' ? 'Scheduled' : STATUS_LABEL[s]);

/**
 * Tasks. Three tabs over the two real task lists — **All** (every task I'm involved in),
 * **My Tasks** (created by me; server-paged like web's board), **Assigned to Me** — with
 * real status filters (including Missed; Scheduled switches to the schedules API), a
 * People filter built from the people actually on the loaded tasks, and search across
 * title, description, creator and people. The list shows 10 cards at a time and asks the
 * server for the next page of my created tasks only when the end is reached.
 *
 * Complete / Leave / Acknowledge / Ignore are the real `taskAction` calls, offered only
 * when the server's own `actions` list for the task allows them; the lists refresh
 * through the existing query invalidation (and the realtime bridge).
 */
export function TasksListScreen({ navigation }: Props) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const barInset = useBarInset();
  const insets = useSafeAreaInsets();
  const me = useSession((s) => s.user?.id);
  const orgId = useSession((s) => s.user?.orgId);

  const [tab, setTab] = useState<TaskTab>('all');
  const [status, setStatus] = useState<TaskStatusFilter | null>(null);
  const [person, setPerson] = useState<TaskPerson | null>(null);
  const [query, setQuery] = useState('');
  const [searchOpen, setSearchOpen] = useState(false);
  const [visible, setVisible] = useState(BATCH);
  // Back on the Tasks tab after visiting another one: default state — "All", no status/person filter, no search.
  useResetOnTabLeave(() => {
    setTab('all');
    setStatus(null);
    setPerson(null);
    setQuery('');
    setSearchOpen(false);
    setVisible(BATCH);
  });

  const { assigned } = useTasks();
  const sent = useSentTasks();
  const schedules = useTaskSchedules();
  const directory = useDirectory('');
  const { open, run, buttonsFor, busyFor, setMenuRow, sheets } = useTaskRowActions(navigation);

  // A different organization means different people and tasks: drop any person filter from the last one.
  useEffect(() => {
    setPerson(null);
  }, [orgId]);

  const nameById = useMemo(() => new Map(directory.all.map((u) => [u.id, u.displayName])), [directory.all]);
  const sentItems = useMemo(() => sent.data?.pages.flat(), [sent.data]);
  // Real names from the directory, and "You" for the signed-in user (matched by id).
  const nameOf = useMemo(() => makeNameOf(me, nameById), [me, nameById]);
  const rows = useMemo(() => buildTaskRows(assigned.data, sentItems, me, nameOf), [assigned.data, sentItems, me, nameOf]);

  const scheduledMode = status === 'SCHEDULED';
  const taskStatus = scheduledMode ? null : status;
  const filtered = useMemo(() => filterTaskRows(rows, { tab, status: taskStatus, person, query }), [rows, tab, taskStatus, person, query]);
  const shown = useMemo(() => windowRows(filtered, visible), [filtered, visible]);
  const people = useMemo(() => peopleOf(rows, tab, me).slice(0, MAX_PEOPLE), [rows, tab, me]);
  const shownSchedules = useMemo(
    () => sortSchedules(schedules.data ?? []).filter((s) => matchesScheduleQuery(s, query)),
    [schedules.data, query],
  );

  // A new filter starts again from the first window.
  useEffect(() => {
    setVisible(BATCH);
  }, [tab, status, person, query]);

  // "Scheduled" only exists for tasks I create.
  const chooseTab = (t: TaskTab) => {
    setTab(t);
    if (t === 'assigned' && status === 'SCHEDULED') setStatus(null);
  };

  // Which queries this view depends on.
  const active = scheduledMode ? [schedules] : tab === 'assigned' ? [assigned] : tab === 'mine' ? [sent] : [assigned, sent];
  const loading = active.some((q) => q.isLoading);
  const failed = active.find((q) => q.isError && !q.data);
  // Pull-to-refresh spinner only: loading the next page of my tasks is shown at the end of the list instead.
  const refreshing = active.some((q) => q.isRefetching && !q.isLoading) && !sent.isFetchingNextPage;
  const refetch = useCallback(() => {
    void assigned.refetch();
    void sent.refetch();
    void schedules.refetch();
  }, [assigned, sent, schedules]);

  const hasMoreFromServer = !scheduledMode && tab !== 'assigned' && Boolean(sent.hasNextPage);
  const loadMore = () => {
    if (scheduledMode) return;
    if (visible < filtered.length) setVisible((v) => v + BATCH);
    else if (hasMoreFromServer && !sent.isFetchingNextPage) void sent.fetchNextPage().then(() => setVisible((v) => v + BATCH));
  };

  const filtersActive = status !== null || person !== null || query.trim() !== '';
  const clearFilters = () => {
    setStatus(null);
    setPerson(null);
    setQuery('');
  };

  const header = (
    <View style={styles.listHeader}>
      <GlassSurface blur={false} style={styles.panel}>
        <View style={styles.panelInner}>
          <Text style={styles.panelTitle}>STATUS</Text>
          <View style={styles.chips}>
            {STATUS_CHIPS.filter((s) => s !== 'SCHEDULED' || tab !== 'assigned').map((s) => (
              <Chip key={s} label={chipLabel(s)} active={status === s} onPress={() => setStatus(status === s ? null : s)} />
            ))}
          </View>
        </View>
      </GlassSurface>

      {!scheduledMode && people.length > 0 ? (
        <GlassSurface blur={false} style={styles.panel}>
          <View style={styles.panelInner}>
            <Text style={styles.panelTitle}>PEOPLE</Text>
            <ScrollView horizontal showsHorizontalScrollIndicator={false} contentContainerStyle={styles.peopleRow} keyboardShouldPersistTaps="handled">
              {people.map((p) => {
                const on = person?.id === p.id;
                return (
                  <Pressable
                    key={p.id}
                    onPress={() => setPerson(on ? null : p)}
                    style={[styles.person, on && styles.personOn]}
                    accessibilityRole="button"
                    accessibilityState={{ selected: on }}
                    accessibilityLabel={`Filter by ${p.name}`}
                  >
                    <Avatar name={p.name} size={26} />
                    <Text style={[styles.personName, on && styles.personNameOn]} numberOfLines={1}>
                      {p.name}
                    </Text>
                  </Pressable>
                );
              })}
            </ScrollView>
          </View>
        </GlassSurface>
      ) : null}

      <View style={styles.countRow}>
        <Text style={styles.countText}>{scheduledMode ? `${shownSchedules.length} scheduled` : `${filtered.length} ${filtered.length === 1 ? 'task' : 'tasks'}`}</Text>
        {filtersActive ? (
          <Pressable onPress={clearFilters} hitSlop={8} accessibilityRole="button" accessibilityLabel="Clear filters">
            <Text style={styles.clear}>Clear filters</Text>
          </Pressable>
        ) : null}
      </View>
    </View>
  );

  const empty = loading ? (
    <View style={styles.skeletons}>
      {[0, 1, 2].map((i) => (
        <TaskCardSkeleton key={i} />
      ))}
    </View>
  ) : failed ? (
    <GlassSurface blur={false} style={styles.fullWidth}>
      <ErrorState title="Unable to load tasks" error={failed.error} onRetry={refetch} />
    </GlassSurface>
  ) : (
    <GlassSurface blur={false} style={styles.fullWidth}>
      <EmptyState
        icon={CheckSquare}
        title={scheduledMode ? 'No scheduled tasks' : 'No tasks found'}
        subtitle={filtersActive ? 'Try a different search or clear the filters.' : undefined}
      />
    </GlassSurface>
  );

  const footer = !scheduledMode && (sent.isFetchingNextPage || hasMoreFromServer) && visible >= filtered.length && filtered.length > 0 ? (
    <Pressable onPress={loadMore} disabled={sent.isFetchingNextPage} style={styles.loadMore} accessibilityRole="button" accessibilityLabel="Load more tasks">
      {sent.isFetchingNextPage ? <ActivityIndicator color={colors.accent} /> : <Text style={styles.loadMoreText}>Load more</Text>}
    </Pressable>
  ) : null;

  return (
    <View style={[styles.flex, { paddingTop: insets.top }]}>
      <View style={styles.header}>
        <Text style={styles.headerTitle} accessibilityRole="header">
          Tasks
        </Text>
        <View style={styles.headerActions}>
          <Pressable
            onPress={() => {
              setSearchOpen((o) => !o);
              if (searchOpen) setQuery('');
            }}
            style={styles.iconBtn}
            hitSlop={4}
            accessibilityRole="button"
            accessibilityLabel={searchOpen ? 'Close search' : 'Search tasks'}
          >
            {searchOpen ? <X size={20} color={colors.fg} /> : <Search size={20} color={colors.fg} />}
          </Pressable>
          <Pressable onPress={() => navigation.navigate('TasksCalendar')} style={styles.iconBtn} hitSlop={4} accessibilityRole="button" accessibilityLabel="Calendar">
            <CalendarIcon size={20} color={colors.fg} />
          </Pressable>
          <Pressable onPress={() => navigation.navigate('AssignTask')} style={styles.addBtn} hitSlop={4} accessibilityRole="button" accessibilityLabel="Create task">
            <Plus size={20} color={colors.accentFg} />
          </Pressable>
        </View>
      </View>

      <View style={styles.controls}>
        {searchOpen ? <SearchInput value={query} onChangeText={setQuery} placeholder="Search tasks, people..." autoFocus /> : null}
        <SegmentedTabs tabs={TABS} active={tab} onChange={chooseTab} />
      </View>

      {scheduledMode ? (
        <FlatList
          key="schedules"
          data={shownSchedules}
          keyExtractor={(s) => s.scheduleId}
          contentContainerStyle={padForBar(styles.list, barInset)}
          ListHeaderComponent={header}
          ListEmptyComponent={empty}
          refreshing={refreshing}
          onRefresh={refetch}
          keyboardShouldPersistTaps="handled"
          renderItem={({ item }) => <ScheduleCard schedule={item} />}
          ItemSeparatorComponent={Separator}
        />
      ) : (
        <FlatList
          key="tasks"
          data={shown}
          keyExtractor={(r) => r.key}
          contentContainerStyle={padForBar(styles.list, barInset)}
          ListHeaderComponent={header}
          ListEmptyComponent={empty}
          ListFooterComponent={footer}
          refreshing={refreshing}
          onRefresh={refetch}
          onEndReached={loadMore}
          onEndReachedThreshold={0.4}
          keyboardShouldPersistTaps="handled"
          ItemSeparatorComponent={Separator}
          renderItem={({ item }) => <TaskCard row={item} buttons={buttonsFor(item)} busy={busyFor(item)} onOpen={open} onMenu={setMenuRow} onButton={run} />}
        />
      )}

      {sheets}
    </View>
  );
}

function Separator() {
  return <View style={{ height: spacing.md }} />;
}

/** Glass placeholder shaped like a task card — bars only, never fake task content. */
function TaskCardSkeleton() {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const pulse = useRef(new Animated.Value(0.45)).current;
  useEffect(() => {
    const loop = Animated.loop(
      Animated.sequence([
        Animated.timing(pulse, { toValue: 1, duration: 700, useNativeDriver: true }),
        Animated.timing(pulse, { toValue: 0.45, duration: 700, useNativeDriver: true }),
      ]),
    );
    loop.start();
    return () => loop.stop();
  }, [pulse]);
  const bar = (w: string, h: number) => <View style={{ width: w as `${number}%`, height: h, borderRadius: h / 2, backgroundColor: colors.surface2 }} />;
  return (
    <GlassSurface blur={false} style={styles.fullWidth}>
      <Animated.View style={[styles.skeletonBody, { opacity: pulse }]} accessibilityRole="progressbar" accessibilityLabel="Loading task">
        <View style={styles.skeletonRow}>
          <View style={[styles.skeletonAvatar, { backgroundColor: colors.surface2 }]} />
          <View style={styles.skeletonTextCol}>
            {bar('70%', 14)}
            {bar('40%', 10)}
          </View>
        </View>
        {bar('30%', 20)}
        {bar('95%', 10)}
        {bar('80%', 10)}
      </Animated.View>
    </GlassSurface>
  );
}

/** A scheduled / recurring task definition (read-only): what will be created, for whom, and when next. */
function ScheduleCard({ schedule: s }: { schedule: ScheduledTaskDTO }) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const names = s.assignees.map((a) => a.username);
  const repeat = describeRecurrence(s);
  return (
    <GlassSurface blur={false} style={styles.fullWidth}>
      <View style={styles.scheduleBody}>
        <View style={styles.scheduleTop}>
          <Text style={styles.scheduleTitle} numberOfLines={2}>
            {s.title}
          </Text>
          <View style={styles.schedulePill}>
            <Text style={styles.schedulePillText}>{s.kind === 'RECURRING' ? 'Recurring' : 'Scheduled'}</Text>
          </View>
        </View>
        {s.description.trim() ? (
          <Text style={styles.scheduleDesc} numberOfLines={2}>
            {s.description.trim()}
          </Text>
        ) : null}
        <Text style={styles.scheduleMeta} numberOfLines={1}>
          Next run {formatTaskInstant(s.nextRunAt)}
        </Text>
        {repeat ? (
          <Text style={styles.scheduleMeta} numberOfLines={1}>
            {repeat}
          </Text>
        ) : null}
        {s.deadlineAt ? (
          <Text style={styles.scheduleMeta} numberOfLines={1}>
            Due {formatTaskInstant(s.deadlineAt)}
          </Text>
        ) : null}
        {names.length > 0 ? (
          <Text style={styles.scheduleMeta} numberOfLines={1}>
            To {names.slice(0, 2).join(', ')}
            {names.length > 2 ? ` +${names.length - 2} more` : ''}
          </Text>
        ) : null}
      </View>
    </GlassSurface>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    flex: { flex: 1, backgroundColor: colors.bg },
    fullWidth: { alignSelf: 'stretch' },
    skeletonBody: { padding: spacing.lg, gap: spacing.md },
    skeletonRow: { flexDirection: 'row', gap: spacing.md, alignItems: 'center' },
    skeletonAvatar: { width: 40, height: 40, borderRadius: 20 },
    skeletonTextCol: { flex: 1, gap: spacing.sm },
    header: {
      flexDirection: 'row',
      alignItems: 'center',
      justifyContent: 'space-between',
      paddingHorizontal: spacing.lg,
      paddingTop: spacing.sm,
      paddingBottom: spacing.md,
      minHeight: 56,
    },
    headerTitle: { fontSize: 24, fontWeight: '700', color: colors.fg },
    headerActions: { flexDirection: 'row', alignItems: 'center', gap: spacing.xs },
    iconBtn: { width: 40, height: 40, alignItems: 'center', justifyContent: 'center' },
    addBtn: { width: 36, height: 36, borderRadius: 18, backgroundColor: colors.accent, alignItems: 'center', justifyContent: 'center', marginLeft: spacing.xs },
    controls: { paddingHorizontal: spacing.lg, gap: spacing.md },
    list: { paddingHorizontal: spacing.lg, paddingTop: spacing.md, paddingBottom: spacing.xl },
    listHeader: { gap: spacing.md, paddingBottom: spacing.md },
    panel: { alignSelf: 'stretch' },
    panelInner: { padding: spacing.md, gap: spacing.sm },
    panelTitle: { fontSize: 12, fontWeight: '700', letterSpacing: 0.8, color: colors.muted },
    chips: { flexDirection: 'row', flexWrap: 'wrap', gap: spacing.sm },
    peopleRow: { gap: spacing.sm, paddingRight: spacing.xs },
    person: {
      flexDirection: 'row',
      alignItems: 'center',
      gap: spacing.sm,
      maxWidth: 170,
      paddingVertical: 4,
      paddingLeft: 4,
      paddingRight: spacing.md,
      borderRadius: radius.pill,
      borderWidth: 1,
      borderColor: colors.border,
      backgroundColor: colors.surface2,
    },
    personOn: { backgroundColor: colors.selected, borderColor: colors.accent },
    personName: { flexShrink: 1, fontSize: 13, fontWeight: '600', color: colors.textSecondary },
    personNameOn: { color: colors.accent },
    countRow: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', minHeight: 20 },
    countText: { fontSize: 13, color: colors.muted },
    clear: { fontSize: 13, fontWeight: '700', color: colors.accent },
    skeletons: { gap: spacing.md },
    loadMore: { minHeight: 48, alignItems: 'center', justifyContent: 'center', marginTop: spacing.md, borderRadius: radius.pill, borderWidth: 1, borderColor: colors.accent },
    loadMoreText: { fontSize: 14, fontWeight: '700', color: colors.accent },
    scheduleBody: { padding: spacing.lg, gap: spacing.xs },
    scheduleTop: { flexDirection: 'row', alignItems: 'flex-start', gap: spacing.md },
    scheduleTitle: { flex: 1, minWidth: 0, fontSize: 16, lineHeight: 21, fontWeight: '700', color: colors.fg },
    schedulePill: { paddingHorizontal: spacing.md, paddingVertical: 3, borderRadius: radius.pill, backgroundColor: colors.accentSoft, borderWidth: 1, borderColor: colors.accent },
    schedulePillText: { fontSize: 12, fontWeight: '700', color: colors.accent },
    scheduleDesc: { fontSize: 14, lineHeight: 20, color: colors.textSecondary },
    scheduleMeta: { fontSize: 12, color: colors.muted },
  });
}
