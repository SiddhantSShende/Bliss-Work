import { useEffect, useMemo, useState } from 'react';
import { Star } from 'lucide-react-native';
import { Pressable, StyleSheet, Text, View } from 'react-native';
import { Avatar } from '../../components/Avatar';
import { Button } from '../../components/Button';
import { Modal } from '../../components/Modal';
import { TextField } from '../../components/TextField';
import { withAlpha } from '../../lib/color';
import { STATUS_LABEL, statusTone } from '../../lib/taskStatus';
import type { RoleTarget } from '../../lib/taskFeed';
import { radius, spacing, type ThemeColors } from '../../constants/theme';
import { useThemeColors } from '../../theme/ThemeProvider';

/** Pick which assignee a creator action (Withdraw / Write Review) is for, when a task has several eligible. */
export function AssigneePickerSheet({
  visible,
  title,
  targets,
  onPick,
  onClose,
}: {
  visible: boolean;
  title: string;
  targets: readonly RoleTarget[];
  onPick: (t: RoleTarget) => void;
  onClose: () => void;
}) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  return (
    <Modal visible={visible} onClose={onClose} title={title} variant="bottom" maxHeight="70%">
      {targets.map((t) => {
        const tone = statusTone(t.status, colors);
        return (
          <Pressable key={t.id} onPress={() => onPick(t)} style={({ pressed }) => [styles.row, pressed && styles.pressed]} accessibilityRole="button" accessibilityLabel={`${title}: ${t.name}`}>
            <Avatar name={t.name} size={38} />
            <Text style={styles.name} numberOfLines={1}>
              {t.name}
            </Text>
            <View style={[styles.pill, { backgroundColor: withAlpha(tone, 0.16), borderColor: withAlpha(tone, 0.45) }]}>
              <Text style={[styles.pillText, { color: tone }]} numberOfLines={1}>
                {STATUS_LABEL[t.status]}
              </Text>
            </View>
          </Pressable>
        );
      })}
    </Modal>
  );
}

/**
 * The creator's review of one assignee who completed the task: an optional 1–5 star rating and
 * written feedback, saved through the existing `reviewTask` API (the same call web's
 * CreateReviewDialog makes). Re-saving edits the review, so an existing one is filled in.
 */
export function ReviewSheet({
  target,
  saving,
  onSave,
  onClose,
}: {
  target: RoleTarget | null;
  saving: boolean;
  onSave: (text: string, rating: number | null) => void;
  onClose: () => void;
}) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const [text, setText] = useState('');
  const [rating, setRating] = useState<number | null>(null);

  // Each time the sheet opens, start from the saved review (the edit case) or empty.
  useEffect(() => {
    if (target) {
      setText(target.review ?? '');
      setRating(target.reviewRating ?? null);
    }
  }, [target]);

  const can = text.trim().length > 0 && !saving;
  return (
    <Modal visible={target !== null} onClose={onClose} title={target ? `Review for ${target.name}` : 'Write Review'} variant="bottom" maxHeight="85%">
      <View style={styles.form}>
        <Text style={styles.label}>Rating (optional)</Text>
        <View style={styles.stars}>
          {[1, 2, 3, 4, 5].map((n) => {
            const on = rating !== null && n <= rating;
            return (
              <Pressable
                key={n}
                onPress={() => setRating((r) => (r === n ? null : n))}
                hitSlop={6}
                style={styles.star}
                accessibilityRole="button"
                accessibilityLabel={`${n} ${n === 1 ? 'star' : 'stars'}`}
                accessibilityState={{ selected: on }}
              >
                <Star size={28} color={on ? colors.warning : colors.muted} fill={on ? colors.warning : 'transparent'} />
              </Pressable>
            );
          })}
        </View>
        <TextField
          label="Feedback"
          value={text}
          onChangeText={setText}
          placeholder="How did they do?"
          multiline
          numberOfLines={5}
          maxLength={4000}
          style={styles.feedback}
        />
        <View style={styles.actions}>
          <Button title="Cancel" variant="ghost" onPress={onClose} style={styles.half} />
          <Button title="Save review" onPress={() => onSave(text, rating)} disabled={!can} loading={saving} style={styles.half} />
        </View>
      </View>
    </Modal>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    row: { flexDirection: 'row', alignItems: 'center', gap: spacing.md, minHeight: 56, paddingVertical: spacing.xs },
    pressed: { opacity: 0.75 },
    name: { flex: 1, minWidth: 0, fontSize: 15, fontWeight: '600', color: colors.fg },
    pill: { paddingHorizontal: spacing.md, paddingVertical: 3, borderRadius: radius.pill, borderWidth: 1, maxWidth: '45%' },
    pillText: { fontSize: 12, fontWeight: '700' },
    form: { gap: spacing.md },
    label: { fontSize: 13, fontWeight: '600', color: colors.muted },
    stars: { flexDirection: 'row', gap: spacing.xs },
    star: { padding: 2 },
    feedback: { minHeight: 110, textAlignVertical: 'top' },
    actions: { flexDirection: 'row', gap: spacing.md },
    half: { flex: 1 },
  });
}
