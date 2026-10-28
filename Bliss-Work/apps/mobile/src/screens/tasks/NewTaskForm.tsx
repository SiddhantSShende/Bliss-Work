import { useCallback, useContext, useEffect, useMemo, useRef, useState } from 'react';
import { ArrowLeft, Hash, Plus, X } from 'lucide-react-native';
import { Keyboard, Pressable, ScrollView, StyleSheet, Text, TextInput, View } from 'react-native';
import { BottomTabBarHeightContext } from '@react-navigation/bottom-tabs';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { errorText } from '@taskboard/app/lib/errorText';
import { useChannels } from '../../hooks/useChannels';
import { useCreateTask } from '../../hooks/useTasks';
import { Button } from '../../components/Button';
import { ChatKeyboardAvoider } from '../../components/ChatKeyboardAvoider';
import { FocusScrollContext } from '../../components/FocusScrollContext';
import { GlassSurface } from '../../components/glass/GlassSurface';
import { ChannelPickerSheet } from '../../components/meetings/ChannelPickerSheet';
import { TextField } from '../../components/TextField';
import { buildTaskRequest, emptyDraft, firstProblem, validateTask, type Allocation, type DeadlineDraft, type TaskDraft } from '../../lib/taskCompose';
import { radius, spacing, type ThemeColors } from '../../constants/theme';
import { useThemeColors } from '../../theme/ThemeProvider';
import { NewTaskAllocation } from './NewTaskAllocation';
import { NewTaskDeadline } from './NewTaskDeadline';
import { NewTaskPeople } from './NewTaskPeople';

/** Air kept between a focused input and the edge of the visible form. */
const FOCUS_MARGIN = 24;
/** The keyboard-avoider animates its padding for this long after the keyboard shows (KEYBOARD_PAD_DURATION_MS). */
const AFTER_KEYBOARD_MS = 260;
/** How often the "earliest selectable moment" follows the clock while the form sits open. */
const CLOCK_TICK_MS = 30_000;

export interface TaskCreated {
  allocation: Allocation;
  people: number;
  channels: number;
}

interface Props {
  /** Back arrow / Cancel / hardware Back: leave without creating anything. */
  onClose: () => void;
  /** The task was created (the API answered). The caller decides what to say and where to go. */
  onCreated: (result: TaskCreated) => void;
}

/**
 * The New Task form — ONE implementation behind every way of opening task creation (the Tasks tab's
 * Assign Task screen, Home's shortcut, and the launcher's Quick Task). Title, description, People
 * (real members, you included as "(You)"), Channels, Allocation (Now / Schedule / Recurring) and an
 * optional Deadline, with a Cancel / Create Task footer that stays put under the scrolling form.
 *
 * It submits the same `api.createTask` web's CreateTaskDialog does (`useCreateTask`), built by
 * `lib/taskCompose` from rules that mirror web's. Layout: the form scrolls as a whole; the People list
 * has its own bounded scroll; `ChatKeyboardAvoider` (the app's working Android/iOS keyboard handling)
 * shrinks the viewport above the keyboard, and the focused input is scrolled clear of it.
 */
export function NewTaskForm({ onClose, onCreated }: Props) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const insets = useSafeAreaInsets();
  // Inside the tab bar the screen already ends above it (and its inset); standalone (the launcher's quick
  // task) the form owns the bottom inset itself.
  const tabBarHeight = useContext(BottomTabBarHeightContext) ?? 0;
  const create = useCreateTask();
  const channelsQuery = useChannels();

  const [draft, setDraft] = useState<TaskDraft>(() => emptyDraft());
  const [attempted, setAttempted] = useState(false);
  const [submitError, setSubmitError] = useState<string | null>(null);
  const [channelPickerOpen, setChannelPickerOpen] = useState(false);
  const [now, setNow] = useState(() => Date.now());
  const [keyboardUp, setKeyboardUp] = useState(false);

  const patch = useCallback((p: Partial<TaskDraft>) => setDraft((d) => ({ ...d, ...p })), []);
  const toggleIn = (key: 'peopleIds' | 'channelIds', id: string) =>
    setDraft((d) => ({ ...d, [key]: d[key].includes(id) ? d[key].filter((x) => x !== id) : [...d[key], id] }));

  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), CLOCK_TICK_MS);
    return () => clearInterval(t);
  }, []);

  // ── keeping the focused input clear of the keyboard ──
  const scrollRef = useRef<ScrollView>(null);
  const viewportRef = useRef<View>(null);
  const scrollY = useRef(0);
  const peopleY = useRef(0);
  const ensureFocusedVisible = useCallback(() => {
    const input = TextInput.State.currentlyFocusedInput?.();
    const sv = scrollRef.current;
    const viewport = viewportRef.current;
    if (!input || !sv || !viewport) return;
    // The viewport's window rectangle IS the visible part of the form: the avoider has already
    // shrunk it above the keyboard.
    viewport.measureInWindow((_sx, sy, _sw, sh) => {
      input.measureInWindow((_x, y, _w, h) => {
        const bottomEdge = sy + sh - FOCUS_MARGIN;
        const topEdge = sy + FOCUS_MARGIN;
        let delta = 0;
        if (y + h > bottomEdge) delta = y + h - bottomEdge;
        else if (y < topEdge) delta = y - topEdge;
        if (delta !== 0) sv.scrollTo({ y: Math.max(0, scrollY.current + delta), animated: true });
      });
    });
  }, []);
  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const show = Keyboard.addListener('keyboardDidShow', () => {
      setKeyboardUp(true);
      clearTimeout(timer);
      timer = setTimeout(ensureFocusedVisible, AFTER_KEYBOARD_MS);
    });
    const hide = Keyboard.addListener('keyboardDidHide', () => setKeyboardUp(false));
    return () => {
      clearTimeout(timer);
      show.remove();
      hide.remove();
    };
  }, [ensureFocusedVisible]);
  const onFocusScroll = useCallback(() => {
    setTimeout(ensureFocusedVisible, 120);
  }, [ensureFocusedVisible]);
  const openPeople = useCallback(() => {
    // The picker unfolds first, then its heading is brought to the top so search and list are above the keyboard.
    setTimeout(() => scrollRef.current?.scrollTo({ y: Math.max(0, peopleY.current - spacing.sm), animated: true }), 80);
  }, []);

  // ── submitting ──
  const errors = useMemo(() => validateTask(draft, now), [draft, now]);
  const problem = attempted ? firstProblem(errors) : null;
  const shown = attempted ? errors : {};

  const submit = () => {
    if (create.isPending) return;
    setAttempted(true);
    setSubmitError(null);
    const found = validateTask(draft, Date.now());
    if (firstProblem(found)) return;
    create.mutate(buildTaskRequest(draft), {
      onSuccess: () => onCreated({ allocation: draft.allocation, people: draft.peopleIds.length, channels: draft.channelIds.length }),
      onError: (e) => setSubmitError(errorText(e)),
    });
  };

  const channelName = (id: string) => channelsQuery.data?.find((c) => c.id === id)?.name ?? 'Channel';
  const footerMessage = submitError ?? problem;

  return (
    <View style={[styles.screen, { paddingTop: insets.top }]}>
      <ChatKeyboardAvoider style={styles.flex} iosKeyboardVerticalOffset={insets.top}>
        <View style={styles.header}>
          <Pressable onPress={onClose} hitSlop={10} style={styles.headerBtn} accessibilityRole="button" accessibilityLabel="Back">
            <ArrowLeft size={22} color={colors.fg} />
          </Pressable>
          <Text style={styles.headerTitle} accessibilityRole="header">
            New Task
          </Text>
          <View style={styles.headerBtn} />
        </View>

        <FocusScrollContext.Provider value={onFocusScroll}>
          {/* The viewport shrinks and grows with the keyboard: keep the focused input in it. */}
          <View ref={viewportRef} style={styles.flex} collapsable={false} onLayout={ensureFocusedVisible}>
            <ScrollView
              ref={scrollRef}
              style={styles.flex}
              contentContainerStyle={styles.content}
              keyboardShouldPersistTaps="handled"
              keyboardDismissMode="on-drag"
              showsVerticalScrollIndicator={false}
              scrollEventThrottle={16}
              onScroll={(e) => {
                scrollY.current = e.nativeEvent.contentOffset.y;
              }}
            >
              <GlassSurface blur={false} borderRadius={20}>
                <View style={styles.card}>
                  <TextField label="Title" value={draft.title} onChangeText={(title) => patch({ title })} placeholder="What needs doing?" maxLength={200} returnKeyType="next" />
                  {shown.title ? <Text style={styles.error}>{shown.title}</Text> : null}
                  <TextField
                    label="Description"
                    value={draft.description}
                    onChangeText={(description) => patch({ description })}
                    placeholder="Add details..."
                    multiline
                    numberOfLines={4}
                    style={styles.description}
                  />
                </View>
              </GlassSurface>

              <View onLayout={(e) => (peopleY.current = e.nativeEvent.layout.y)}>
                <GlassSurface blur={false} borderRadius={20}>
                  <View style={styles.card}>
                    <Text style={styles.sectionTitle}>Assign to</Text>
                    <NewTaskPeople selected={draft.peopleIds} onToggle={(id) => toggleIn('peopleIds', id)} onOpen={openPeople} />
                    <View style={styles.divider} />
                    <View style={styles.channels}>
                      <Text style={styles.heading}>Channels ({draft.channelIds.length})</Text>
                      {draft.channelIds.length === 0 ? (
                        <Text style={styles.hint}>No channels added yet.</Text>
                      ) : (
                        <View style={styles.chips}>
                          {draft.channelIds.map((id) => (
                            <Pressable key={id} onPress={() => toggleIn('channelIds', id)} style={styles.chip} accessibilityRole="button" accessibilityLabel={`Remove ${channelName(id)}`}>
                              <Hash size={13} color={colors.accent} />
                              <Text style={styles.chipText} numberOfLines={1}>
                                {channelName(id)}
                              </Text>
                              <X size={13} color={colors.accent} />
                            </Pressable>
                          ))}
                        </View>
                      )}
                      <Text style={styles.hint}>Every member of the channel receives the task with the same Acknowledge / Ignore flow.</Text>
                      <Pressable onPress={() => setChannelPickerOpen(true)} style={({ pressed }) => [styles.addBtn, pressed && styles.pressed]} accessibilityRole="button" accessibilityLabel="Add channels">
                        <Plus size={16} color={colors.fg} />
                        <Text style={styles.addBtnText}>Add channels</Text>
                      </Pressable>
                    </View>
                    {shown.assignee ? <Text style={styles.error}>{shown.assignee}</Text> : null}
                  </View>
                </GlassSurface>
              </View>

              <GlassSurface blur={false} borderRadius={20}>
                <View style={styles.card}>
                  <NewTaskAllocation draft={draft} errors={shown} now={now} onChange={patch} />
                </View>
              </GlassSurface>

              <GlassSurface blur={false} borderRadius={20}>
                <View style={styles.card}>
                  <NewTaskDeadline draft={draft} errors={shown} now={now} onChange={(deadline: DeadlineDraft) => patch({ deadline })} />
                </View>
              </GlassSurface>
            </ScrollView>
          </View>
        </FocusScrollContext.Provider>

        {/* Outside the ScrollView: the actions stay reachable however long the form gets. */}
        <View style={[styles.footer, { paddingBottom: spacing.md + (tabBarHeight > 0 || keyboardUp ? 0 : insets.bottom) }]}>
          {footerMessage ? (
            <Text style={styles.footerError} accessibilityRole="alert" accessibilityLiveRegion="polite">
              {footerMessage}
            </Text>
          ) : null}
          <View style={styles.actions}>
            <Pressable onPress={onClose} style={({ pressed }) => [styles.cancel, pressed && styles.pressed]} accessibilityRole="button" accessibilityLabel="Cancel">
              <Text style={styles.cancelText}>Cancel</Text>
            </Pressable>
            <Button title="Create Task" onPress={submit} loading={create.isPending} style={styles.create} />
          </View>
        </View>
      </ChatKeyboardAvoider>

      <ChannelPickerSheet
        visible={channelPickerOpen}
        onClose={() => setChannelPickerOpen(false)}
        alreadyIds={draft.channelIds}
        onConfirm={(picked) => setDraft((d) => ({ ...d, channelIds: [...d.channelIds, ...picked.map((c) => c.id).filter((id) => !d.channelIds.includes(id))] }))}
      />
    </View>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    flex: { flex: 1 },
    screen: { flex: 1, backgroundColor: colors.bg },
    header: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', paddingHorizontal: spacing.md, minHeight: 56 },
    headerBtn: { width: 44, height: 44, alignItems: 'center', justifyContent: 'center' },
    headerTitle: { fontSize: 18, fontWeight: '700', color: colors.fg },
    content: { paddingHorizontal: spacing.lg, paddingTop: spacing.xs, paddingBottom: spacing.lg, gap: spacing.md },
    card: { padding: spacing.lg, gap: spacing.md },
    description: { minHeight: 96, textAlignVertical: 'top' },
    sectionTitle: { fontSize: 16, fontWeight: '700', color: colors.fg },
    heading: { fontSize: 15, fontWeight: '700', color: colors.fg },
    hint: { fontSize: 13, color: colors.muted },
    error: { fontSize: 12, color: colors.danger },
    pressed: { opacity: 0.7 },
    divider: { height: StyleSheet.hairlineWidth, backgroundColor: colors.border },
    channels: { gap: spacing.sm },
    chips: { flexDirection: 'row', flexWrap: 'wrap', gap: spacing.xs },
    chip: { flexDirection: 'row', alignItems: 'center', gap: spacing.xs, maxWidth: '100%', paddingHorizontal: spacing.sm, paddingVertical: 6, borderRadius: radius.pill, backgroundColor: colors.accentSoft },
    chipText: { fontSize: 13, color: colors.fg, flexShrink: 1 },
    addBtn: {
      alignSelf: 'flex-start',
      flexDirection: 'row',
      alignItems: 'center',
      gap: spacing.xs,
      paddingHorizontal: spacing.lg,
      minHeight: 44,
      borderRadius: radius.pill,
      borderWidth: 1,
      borderColor: colors.border,
      backgroundColor: colors.surface2,
    },
    addBtnText: { fontSize: 14, fontWeight: '600', color: colors.fg },
    footer: { paddingHorizontal: spacing.lg, paddingTop: spacing.md, gap: spacing.sm, borderTopWidth: StyleSheet.hairlineWidth, borderTopColor: colors.border, backgroundColor: colors.surface },
    footerError: { fontSize: 13, color: colors.danger, textAlign: 'center' },
    actions: { flexDirection: 'row', alignItems: 'center', gap: spacing.md },
    cancel: { flex: 1, minHeight: 50, alignItems: 'center', justifyContent: 'center', borderRadius: radius.card, borderWidth: 1, borderColor: colors.border, backgroundColor: colors.surface2 },
    cancelText: { fontSize: 16, fontWeight: '600', color: colors.fg },
    create: { flex: 1.4, minHeight: 50 },
  });
}
