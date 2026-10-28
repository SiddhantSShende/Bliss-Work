import { useMemo, useState } from 'react';
import { Check, ChevronDown, Clock } from 'lucide-react-native';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { kindsFor } from '@taskboard/app/lib/taskDeadline';
import { ClockTimePicker } from '../../components/meetings/ClockTimePicker';
import { DateTimeRow } from '../../components/meetings/DateTimeRow';
import { Modal } from '../../components/Modal';
import { formatTimeField, to24Hour, toClock12 } from '../../lib/meetingSchedule';
import { nextHour, parseTimeStr, type DeadlineDraft, type DeadlineKind, type DeadlineUnit, type TaskDraft, type TaskErrors } from '../../lib/taskCompose';
import { radius, spacing, type ThemeColors } from '../../constants/theme';
import { useThemeColors } from '../../theme/ThemeProvider';
import { NumberInput } from './NewTaskAllocation';

const KIND_LABEL: Record<DeadlineKind, string> = {
  NONE: 'No deadline',
  AT: 'Date & time',
  RELATIVE: 'After each occurrence',
  FIXED: 'Fixed time each occurrence',
};
const UNITS: { key: DeadlineUnit; label: string }[] = [
  { key: 'MINUTES', label: 'Minutes' },
  { key: 'HOURS', label: 'Hours' },
  { key: 'DAYS', label: 'Days' },
];
const DAY_MS = 24 * 60 * 60 * 1000;
const pad = (n: number) => String(n).padStart(2, '0');

interface Props {
  draft: TaskDraft;
  errors: TaskErrors;
  now: number;
  onChange: (deadline: DeadlineDraft) => void;
}

/**
 * "Deadline": `[ No deadline ▼ ]`, optional. What it offers follows the allocation, exactly as on web
 * (`kindsFor`): Now / Schedule -> No deadline or one Date & time; Recurring -> No deadline, "N units
 * after each occurrence", or a fixed time of day on each occurrence. The rules live in `lib/taskCompose`
 * (via `@taskboard/app/lib/taskDeadline`), the pickers are the ones the New Meeting form uses.
 */
export function NewTaskDeadline({ draft, errors, now, onChange }: Props) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const [menuOpen, setMenuOpen] = useState(false);
  const [clockOpen, setClockOpen] = useState(false);
  const dl = draft.deadline;
  const kinds = kindsFor(draft.allocation);
  // A kind left over from another allocation (a one-off date after switching to Recurring) counts as none.
  const kind: DeadlineKind = kinds.includes(dl.kind) ? dl.kind : 'NONE';
  const set = (patch: Partial<DeadlineDraft>) => onChange({ ...dl, ...patch });

  const pick = (k: DeadlineKind) => {
    setMenuOpen(false);
    // A fresh one-off deadline starts a day after the start (or after the next hour for Now) — always valid.
    if (k === 'AT') set({ kind: k, at: new Date((draft.allocation === 'SCHEDULED' ? draft.startAt : nextHour(now)).getTime() + DAY_MS) });
    else set({ kind: k });
  };

  const fixed = parseTimeStr(dl.fixedTime);
  const fixedDate = new Date(2000, 0, 1, fixed?.hour ?? draft.startAt.getHours(), fixed?.minute ?? draft.startAt.getMinutes());

  return (
    <View style={styles.wrap}>
      <Text style={styles.heading}>Deadline</Text>
      <Pressable
        onPress={() => setMenuOpen(true)}
        style={({ pressed }) => [styles.select, pressed && styles.pressed]}
        accessibilityRole="button"
        accessibilityLabel={`Deadline, ${KIND_LABEL[kind]}`}
      >
        <Text style={[styles.selectText, kind === 'NONE' && styles.selectTextNone]}>{KIND_LABEL[kind]}</Text>
        <ChevronDown size={18} color={colors.muted} />
      </Pressable>

      {kind === 'AT' ? (
        <DateTimeRow label="Due" value={dl.at} onChange={(at) => set({ at })} error={errors.deadline} minDate={draft.allocation === 'SCHEDULED' ? draft.startAt : new Date(now)} />
      ) : null}

      {kind === 'RELATIVE' ? (
        <View style={styles.relative}>
          <View style={styles.inline}>
            <NumberInput value={dl.amount} onChangeText={(amount) => set({ amount })} label="Deadline amount" />
            <View style={styles.units}>
              {UNITS.map((u) => (
                <Pressable key={u.key} onPress={() => set({ unit: u.key })} style={[styles.chip, dl.unit === u.key && styles.chipOn]} accessibilityRole="button" accessibilityState={{ selected: dl.unit === u.key }}>
                  <Text style={[styles.chipText, dl.unit === u.key && styles.chipTextOn]}>{u.label}</Text>
                </Pressable>
              ))}
            </View>
          </View>
          <Text style={styles.hint}>after each occurrence</Text>
        </View>
      ) : null}

      {kind === 'FIXED' ? (
        <View style={styles.relative}>
          <Pressable
            onPress={() => setClockOpen(true)}
            style={({ pressed }) => [styles.timeBtn, errors.deadline ? styles.timeBtnError : null, pressed && styles.pressed]}
            accessibilityRole="button"
            accessibilityLabel={`Deadline time, ${fixed ? formatTimeField(fixedDate) : 'not set'}`}
          >
            <Clock size={16} color={colors.accent} />
            <Text style={styles.timeText}>{fixed ? formatTimeField(fixedDate) : 'Pick a time'}</Text>
          </Pressable>
          <Text style={styles.hint}>on each occurrence&apos;s date</Text>
          <ClockTimePicker
            visible={clockOpen}
            value={toClock12(fixedDate)}
            onCancel={() => setClockOpen(false)}
            onConfirm={(c) => {
              set({ fixedTime: `${pad(to24Hour(c.hour, c.pm))}:${pad(c.minute)}` });
              setClockOpen(false);
            }}
          />
        </View>
      ) : null}

      {kind !== 'AT' && errors.deadline ? <Text style={styles.error}>{errors.deadline}</Text> : null}

      <Modal visible={menuOpen} onClose={() => setMenuOpen(false)} title="Deadline" variant="center">
        <View style={styles.menu} accessibilityRole="radiogroup">
          {kinds.map((k) => (
            <Pressable key={k} onPress={() => pick(k)} style={({ pressed }) => [styles.option, pressed && styles.pressed]} accessibilityRole="radio" accessibilityState={{ selected: k === kind }}>
              <Text style={[styles.optionText, k === kind && styles.optionTextOn]}>{KIND_LABEL[k]}</Text>
              {k === kind ? <Check size={18} color={colors.accent} /> : null}
            </Pressable>
          ))}
        </View>
      </Modal>
    </View>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    wrap: { gap: spacing.sm },
    heading: { fontSize: 15, fontWeight: '700', color: colors.fg },
    pressed: { opacity: 0.7 },
    select: {
      flexDirection: 'row',
      alignItems: 'center',
      justifyContent: 'space-between',
      gap: spacing.sm,
      minHeight: 50,
      paddingHorizontal: spacing.md,
      borderRadius: radius.card,
      borderWidth: 1,
      borderColor: colors.border,
      backgroundColor: colors.input,
    },
    selectText: { flex: 1, fontSize: 15, color: colors.fg },
    selectTextNone: { color: colors.muted },
    relative: { gap: spacing.xs },
    inline: { flexDirection: 'row', alignItems: 'center', gap: spacing.sm, flexWrap: 'wrap' },
    units: { flexDirection: 'row', gap: spacing.xs, flexWrap: 'wrap' },
    chip: { paddingHorizontal: spacing.md, minHeight: 36, justifyContent: 'center', borderRadius: radius.pill, borderWidth: 1, borderColor: colors.border, backgroundColor: colors.surface },
    chipOn: { backgroundColor: colors.accent, borderColor: colors.accent },
    chipText: { fontSize: 13, fontWeight: '600', color: colors.fg },
    chipTextOn: { color: colors.accentFg },
    hint: { fontSize: 13, color: colors.muted },
    timeBtn: { alignSelf: 'flex-start', flexDirection: 'row', alignItems: 'center', gap: spacing.sm, minHeight: 44, paddingHorizontal: spacing.md, borderRadius: radius.card, borderWidth: 1, borderColor: colors.border, backgroundColor: colors.surface },
    timeBtnError: { borderColor: colors.danger },
    timeText: { fontSize: 14, color: colors.fg },
    error: { fontSize: 12, color: colors.danger },
    menu: { gap: spacing.xs },
    option: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', minHeight: 48, paddingHorizontal: spacing.xs },
    optionText: { fontSize: 15, color: colors.fg },
    optionTextOn: { fontWeight: '700', color: colors.accent },
  });
}
