import { useMemo, useState } from 'react';
import { Check, Plus, X } from 'lucide-react-native';
import { Pressable, ScrollView, StyleSheet, Text, View, useWindowDimensions } from 'react-native';
import type { UserDTO } from '@taskboard/shared';
import { useDirectory } from '../../hooks/useDirectory';
import { usePresence } from '../../hooks/usePresence';
import { Avatar } from '../../components/Avatar';
import { Checkbox } from '../../components/Checkbox';
import { ErrorState, LoadingState } from '../../components/QueryState';
import { SearchInput } from '../../components/SearchInput';
import { labelWithYou } from '../../lib/you';
import { radius, spacing, type ThemeColors } from '../../constants/theme';
import { useThemeColors } from '../../theme/ThemeProvider';

/** The list is a plain map inside its own ScrollView; past this many rows the rest is reached by searching. */
const MAX_ROWS = 100;

interface Props {
  /** Real user ids, in the order they were picked. */
  selected: readonly string[];
  onToggle: (id: string) => void;
  /** Called when the picker opens, so the form can bring it to the top of the viewport above the keyboard. */
  onOpen?: () => void;
}

/**
 * "People (N)": who the task goes to. The picked people show as chips (tap to remove) or "No one assigned
 * yet."; "Add people" opens the picker inline — search + a scrollable list of the REAL workspace members
 * (`api.directory()` via `useDirectory`), the signed-in user included and tagged "(You)" (decided by id,
 * never by name; the id that is selected, and sent, is their real one). "Done" folds the picker away.
 * The picker's list has its own bounded scroll area so the form around it stays scrollable.
 */
export function NewTaskPeople({ selected, onToggle, onOpen }: Props) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const { height } = useWindowDimensions();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState('');
  const { all, filtered, isLoading, isError, error, refetch, meId } = useDirectory(query, { includeMe: true });

  // Typing "you" finds yourself, matching what your own row says (the name search itself uses real names).
  const rows = useMemo(() => {
    const me = meId ? all.find((u) => u.id === meId) : undefined;
    return me && query.trim().toLowerCase() === 'you' && !filtered.some((u) => u.id === me.id) ? [me, ...filtered] : filtered;
  }, [all, filtered, meId, query]);
  const shown = rows.slice(0, MAX_ROWS);
  const online = usePresence(shown.map((u) => u.id));

  const byId = useMemo(() => new Map(all.map((u) => [u.id, u])), [all]);
  const chosen = selected.map((id) => byId.get(id)).filter((u): u is UserDTO => u !== undefined);
  const isSelected = (id: string) => selected.includes(id);

  const toggleOpen = () => {
    if (open) setQuery('');
    else onOpen?.();
    setOpen(!open);
  };

  return (
    <View style={styles.wrap}>
      <Text style={styles.heading}>People ({selected.length})</Text>

      {chosen.length === 0 ? (
        <Text style={styles.hint}>No one assigned yet.</Text>
      ) : (
        <View style={styles.chips}>
          {chosen.map((u) => (
            <Pressable key={u.id} onPress={() => onToggle(u.id)} style={styles.chip} accessibilityRole="button" accessibilityLabel={`Remove ${labelWithYou(u.id, u.displayName, meId)}`}>
              <Text style={styles.chipText} numberOfLines={1}>
                {labelWithYou(u.id, u.displayName, meId)}
              </Text>
              <X size={13} color={colors.accent} />
            </Pressable>
          ))}
        </View>
      )}

      <Pressable
        onPress={toggleOpen}
        style={({ pressed }) => [styles.toggle, open && styles.toggleOpen, pressed && styles.pressed]}
        accessibilityRole="button"
        accessibilityLabel={open ? 'Done choosing people' : 'Add people'}
        accessibilityState={{ expanded: open }}
      >
        {open ? <Check size={16} color={colors.accentFg} /> : <Plus size={16} color={colors.fg} />}
        <Text style={[styles.toggleText, open && styles.toggleTextOpen]}>{open ? 'Done' : 'Add people'}</Text>
      </Pressable>

      {open ? (
        <View style={styles.picker}>
          <SearchInput value={query} onChangeText={setQuery} placeholder="Search your organisation..." />
          <View style={styles.listBox}>
            {isLoading ? (
              <LoadingState label="Loading people..." />
            ) : isError && all.length === 0 ? (
              <ErrorState title="Unable to load people" error={error} onRetry={() => void refetch()} />
            ) : shown.length === 0 ? (
              <Text style={styles.empty}>{all.length === 0 ? 'No members in this workspace.' : 'No matches.'}</Text>
            ) : (
              // Its own scroll area (capped height); `nestedScrollEnabled` lets it scroll inside the form on Android.
              <ScrollView style={{ maxHeight: Math.min(300, Math.round(height * 0.38)) }} nestedScrollEnabled keyboardShouldPersistTaps="handled" showsVerticalScrollIndicator>
                {shown.map((u) => {
                  const on = isSelected(u.id);
                  return (
                    <Pressable
                      key={u.id}
                      onPress={() => onToggle(u.id)}
                      style={({ pressed }) => [styles.row, on && styles.rowOn, pressed && styles.pressed]}
                      accessibilityRole="checkbox"
                      accessibilityState={{ checked: on }}
                    >
                      <Avatar name={u.displayName} src={u.avatarUrl} size={38} online={online.has(u.id)} />
                      <View style={styles.rowText}>
                        <Text style={styles.name} numberOfLines={1}>
                          {labelWithYou(u.id, u.displayName, meId)}
                        </Text>
                        <Text style={styles.sub} numberOfLines={1}>
                          @{u.username}
                        </Text>
                      </View>
                      <Checkbox checked={on} onPress={() => onToggle(u.id)} />
                    </Pressable>
                  );
                })}
                {rows.length > MAX_ROWS ? <Text style={styles.more}>Showing the first {MAX_ROWS} — search to narrow down.</Text> : null}
              </ScrollView>
            )}
          </View>
        </View>
      ) : null}
    </View>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    wrap: { gap: spacing.sm },
    heading: { fontSize: 15, fontWeight: '700', color: colors.fg },
    hint: { fontSize: 13, color: colors.muted },
    pressed: { opacity: 0.7 },
    chips: { flexDirection: 'row', flexWrap: 'wrap', gap: spacing.xs },
    chip: { flexDirection: 'row', alignItems: 'center', gap: spacing.xs, maxWidth: '100%', paddingHorizontal: spacing.sm, paddingVertical: 6, borderRadius: radius.pill, backgroundColor: colors.accentSoft },
    chipText: { fontSize: 13, color: colors.fg, flexShrink: 1 },
    toggle: {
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
    toggleOpen: { backgroundColor: colors.accent, borderColor: colors.accent },
    toggleText: { fontSize: 14, fontWeight: '600', color: colors.fg },
    toggleTextOpen: { color: colors.accentFg },
    picker: { gap: spacing.sm },
    listBox: { borderRadius: radius.card, borderWidth: 1, borderColor: colors.border, backgroundColor: colors.surface2, overflow: 'hidden' },
    row: { flexDirection: 'row', alignItems: 'center', gap: spacing.md, paddingHorizontal: spacing.md, paddingVertical: spacing.sm, minHeight: 58 },
    rowOn: { backgroundColor: colors.accentSoft },
    rowText: { flex: 1, minWidth: 0, gap: 1 },
    name: { fontSize: 15, fontWeight: '600', color: colors.fg },
    sub: { fontSize: 12, color: colors.muted },
    empty: { fontSize: 13, color: colors.muted, textAlign: 'center', padding: spacing.lg },
    more: { fontSize: 12, color: colors.muted, textAlign: 'center', padding: spacing.sm },
  });
}
