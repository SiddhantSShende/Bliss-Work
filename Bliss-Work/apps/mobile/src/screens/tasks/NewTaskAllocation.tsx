import { useMemo, useState } from 'react';
import { CalendarClock, CalendarDays, Repeat, Zap, type LucideIcon } from 'lucide-react-native';
import { Pressable, StyleSheet, Text, TextInput, View } from 'react-native';
import { CalendarSheet, DateTimeRow } from '../../components/meetings/DateTimeRow';
import { formatDateField } from '../../lib/meetingSchedule';
import {
  ORDINAL_LABELS,
  WEEKDAY_LABELS,
  type Allocation,
  type EndCondition,
  type Frequency,
  type MonthlyRule,
  type TaskDraft,
  type TaskErrors,
} from '../../lib/taskCompose';
import { radius, spacing, type ThemeColors } from '../../constants/theme';
import { useThemeColors } from '../../theme/ThemeProvider';

const OPTIONS: { key: Allocation; title: string; description: string; icon: LucideIcon }[] = [
  { key: 'NOW', title: 'Now', description: 'Assign immediately', icon: Zap },
  { key: 'SCHEDULED', title: 'Schedule for later', description: 'Set date and time', icon: CalendarClock },
  { key: 'RECURRING', title: 'Recurring task', description: 'Repeat automatically', icon: Repeat },
];
const FREQUENCIES: { key: Frequency; label: string; unit: string }[] = [
  { key: 'DAILY', label: 'Daily', unit: 'day(s)' },
  { key: 'WEEKLY', label: 'Weekly', unit: 'week(s)' },
  { key: 'MONTHLY', label: 'Monthly', unit: 'month(s)' },
];
const END_OPTIONS: { key: EndCondition; label: string }[] = [
  { key: 'NO_END', label: 'No end' },
  { key: 'AFTER_OCCURRENCES', label: 'After…' },
  { key: 'ON_DATE', label: 'On date' },
];

interface Props {
  draft: TaskDraft;
  errors: TaskErrors;
  /** The clock the date pickers' "earliest day" is judged against. */
  now: number;
  onChange: (patch: Partial<TaskDraft>) => void;
}

/**
 * "Allocation": Now (default), Schedule for later, or Recurring — the three the backend's
 * `createTask` takes (`allocation`). Scheduling and recurrence reuse the New Meeting form's date and
 * clock pickers; the recurrence controls mirror web's (frequency, interval, weekdays, monthly rule,
 * end condition) and the same rules, in `lib/taskCompose`.
 */
export function NewTaskAllocation({ draft, errors, now, onChange }: Props) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const [endPickerOpen, setEndPickerOpen] = useState(false);
  const freq = FREQUENCIES.find((f) => f.key === draft.frequency)!;
  const toggleWeekday = (d: number) => onChange({ weekdays: draft.weekdays.includes(d) ? draft.weekdays.filter((x) => x !== d) : [...draft.weekdays, d] });

  return (
    <View style={styles.wrap}>
      <Text style={styles.heading}>Allocation</Text>
      <View style={styles.cards} accessibilityRole="radiogroup">
        {OPTIONS.map(({ key, title, description, icon: Icon }) => {
          const on = draft.allocation === key;
          return (
            <Pressable
              key={key}
              onPress={() => onChange({ allocation: key })}
              style={({ pressed }) => [styles.card, on && styles.cardOn, pressed && styles.pressed]}
              accessibilityRole="radio"
              accessibilityState={{ selected: on }}
              accessibilityLabel={`${title}, ${description}`}
            >
              <View style={[styles.cardIcon, on && styles.cardIconOn]}>
                <Icon size={18} color={on ? colors.accentFg : colors.muted} />
              </View>
              <View style={styles.cardText}>
                <Text style={styles.cardTitle}>{title}</Text>
                <Text style={styles.cardDesc}>{description}</Text>
              </View>
              <View style={[styles.radio, on && styles.radioOn]}>{on ? <View style={styles.radioDot} /> : null}</View>
            </Pressable>
          );
        })}
      </View>

      {draft.allocation !== 'NOW' ? (
        <View style={styles.panel}>
          <DateTimeRow
            label={draft.allocation === 'SCHEDULED' ? 'Start' : 'First occurrence'}
            value={draft.startAt}
            onChange={(startAt) => onChange({ startAt })}
            error={errors.start}
            minDate={new Date(now)}
          />

          {draft.allocation === 'RECURRING' ? (
            <>
              <View style={styles.group}>
                <Text style={styles.label}>Repeat</Text>
                <View style={styles.chipRow}>
                  {FREQUENCIES.map((f) => (
                    <Chip key={f.key} label={f.label} on={draft.frequency === f.key} onPress={() => onChange({ frequency: f.key })} />
                  ))}
                </View>
              </View>

              <View style={styles.inline}>
                <Text style={styles.inlineText}>Every</Text>
                <NumberInput value={draft.interval} onChangeText={(interval) => onChange({ interval })} label="Repeat interval" />
                <Text style={styles.inlineText}>{freq.unit}</Text>
              </View>

              {draft.frequency === 'WEEKLY' ? (
                <View style={styles.group}>
                  <Text style={styles.label}>On</Text>
                  <View style={styles.chipRow}>
                    {WEEKDAY_LABELS.map((label, day) => (
                      <Chip key={label} label={label} on={draft.weekdays.includes(day)} onPress={() => toggleWeekday(day)} />
                    ))}
                  </View>
                </View>
              ) : null}

              {draft.frequency === 'MONTHLY' ? (
                <View style={styles.group}>
                  <View style={styles.chipRow}>
                    {(['DAY_OF_MONTH', 'WEEKDAY_PATTERN'] as MonthlyRule[]).map((rule) => (
                      <Chip key={rule} label={rule === 'DAY_OF_MONTH' ? 'Day of month' : 'Weekday pattern'} on={draft.monthlyRule === rule} onPress={() => onChange({ monthlyRule: rule })} />
                    ))}
                  </View>
                  {draft.monthlyRule === 'DAY_OF_MONTH' ? (
                    <View style={styles.inline}>
                      <Text style={styles.inlineText}>Day</Text>
                      <NumberInput value={draft.monthlyDay} onChangeText={(monthlyDay) => onChange({ monthlyDay })} label="Day of month" />
                    </View>
                  ) : (
                    <>
                      <View style={styles.chipRow}>
                        {ORDINAL_LABELS.map((label, i) => (
                          <Chip key={label} label={label} on={draft.monthlyOrdinal === String(i + 1)} onPress={() => onChange({ monthlyOrdinal: String(i + 1) })} />
                        ))}
                      </View>
                      <View style={styles.chipRow}>
                        {WEEKDAY_LABELS.map((label, day) => (
                          <Chip key={label} label={label} on={draft.monthlyWeekday === String(day)} onPress={() => onChange({ monthlyWeekday: String(day) })} />
                        ))}
                      </View>
                    </>
                  )}
                </View>
              ) : null}

              <View style={styles.group}>
                <Text style={styles.label}>Ends</Text>
                <View style={styles.chipRow}>
                  {END_OPTIONS.map((o) => (
                    <Chip key={o.key} label={o.label} on={draft.endCondition === o.key} onPress={() => onChange({ endCondition: o.key })} />
                  ))}
                </View>
                {draft.endCondition === 'AFTER_OCCURRENCES' ? (
                  <View style={styles.inline}>
                    <NumberInput value={draft.occurrenceCount} onChangeText={(occurrenceCount) => onChange({ occurrenceCount })} label="Number of occurrences" />
                    <Text style={styles.inlineText}>occurrence(s)</Text>
                  </View>
                ) : null}
                {draft.endCondition === 'ON_DATE' ? (
                  <Pressable
                    onPress={() => setEndPickerOpen(true)}
                    style={({ pressed }) => [styles.dateBtn, errors.endDate ? styles.dateBtnError : null, pressed && styles.pressed]}
                    accessibilityRole="button"
                    accessibilityLabel={`End date, ${formatDateField(draft.endDate)}`}
                  >
                    <CalendarDays size={16} color={colors.accent} />
                    <Text style={styles.dateBtnText}>{formatDateField(draft.endDate)}</Text>
                  </Pressable>
                ) : null}
              </View>
              {errors.recurrence ? <Text style={styles.error}>{errors.recurrence}</Text> : null}
              {errors.endDate ? <Text style={styles.error}>{errors.endDate}</Text> : null}
              <CalendarSheet
                visible={endPickerOpen}
                value={draft.endDate}
                title="End date"
                minDate={draft.startAt}
                onClose={() => setEndPickerOpen(false)}
                onPick={(y, m, d) => {
                  onChange({ endDate: new Date(y, m, d) });
                  setEndPickerOpen(false);
                }}
              />
            </>
          ) : null}
        </View>
      ) : null}
    </View>
  );
}

function Chip({ label, on, onPress }: { label: string; on: boolean; onPress: () => void }) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  return (
    <Pressable onPress={onPress} style={[styles.chip, on && styles.chipOn]} accessibilityRole="button" accessibilityState={{ selected: on }}>
      <Text style={[styles.chipText, on && styles.chipTextOn]}>{label}</Text>
    </Pressable>
  );
}

/** A short numeric field (interval, day of month, count). Text, so it can be cleared and retyped. */
export function NumberInput({ value, onChangeText, label }: { value: string; onChangeText: (t: string) => void; label: string }) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  return (
    <TextInput
      value={value}
      onChangeText={(t) => onChangeText(t.replace(/[^0-9]/g, ''))}
      keyboardType="number-pad"
      maxLength={4}
      selectTextOnFocus
      style={styles.number}
      placeholderTextColor={colors.muted}
      accessibilityLabel={label}
    />
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    wrap: { gap: spacing.sm },
    heading: { fontSize: 15, fontWeight: '700', color: colors.fg },
    pressed: { opacity: 0.7 },
    cards: { gap: spacing.sm },
    card: {
      flexDirection: 'row',
      alignItems: 'center',
      gap: spacing.md,
      paddingHorizontal: spacing.md,
      paddingVertical: spacing.sm,
      minHeight: 64,
      borderRadius: radius.card,
      borderWidth: 1,
      borderColor: colors.border,
      backgroundColor: colors.surface2,
    },
    cardOn: { borderColor: colors.accent, backgroundColor: colors.accentSoft },
    cardIcon: { width: 36, height: 36, borderRadius: 10, alignItems: 'center', justifyContent: 'center', backgroundColor: colors.surface },
    cardIconOn: { backgroundColor: colors.accent },
    cardText: { flex: 1, minWidth: 0, gap: 1 },
    cardTitle: { fontSize: 15, fontWeight: '600', color: colors.fg },
    cardDesc: { fontSize: 12, color: colors.muted },
    radio: { width: 22, height: 22, borderRadius: 11, borderWidth: 2, borderColor: colors.border, alignItems: 'center', justifyContent: 'center' },
    radioOn: { borderColor: colors.accent },
    radioDot: { width: 10, height: 10, borderRadius: 5, backgroundColor: colors.accent },
    panel: { gap: spacing.md, padding: spacing.md, borderRadius: radius.card, borderWidth: 1, borderColor: colors.border, backgroundColor: colors.surface2 },
    group: { gap: spacing.xs },
    label: { fontSize: 13, fontWeight: '600', color: colors.muted },
    chipRow: { flexDirection: 'row', flexWrap: 'wrap', gap: spacing.xs },
    chip: { paddingHorizontal: spacing.md, minHeight: 36, justifyContent: 'center', borderRadius: radius.pill, borderWidth: 1, borderColor: colors.border, backgroundColor: colors.surface },
    chipOn: { backgroundColor: colors.accent, borderColor: colors.accent },
    chipText: { fontSize: 13, fontWeight: '600', color: colors.fg },
    chipTextOn: { color: colors.accentFg },
    inline: { flexDirection: 'row', alignItems: 'center', gap: spacing.sm },
    inlineText: { fontSize: 14, color: colors.fg },
    number: { minWidth: 64, minHeight: 44, textAlign: 'center', fontSize: 15, color: colors.fg, backgroundColor: colors.input, borderWidth: 1, borderColor: colors.border, borderRadius: 12, paddingHorizontal: spacing.sm },
    dateBtn: { alignSelf: 'flex-start', flexDirection: 'row', alignItems: 'center', gap: spacing.sm, minHeight: 44, paddingHorizontal: spacing.md, borderRadius: radius.card, borderWidth: 1, borderColor: colors.border, backgroundColor: colors.surface },
    dateBtnError: { borderColor: colors.danger },
    dateBtnText: { fontSize: 14, color: colors.fg },
    error: { fontSize: 12, color: colors.danger },
  });
}
