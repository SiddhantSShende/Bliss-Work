import { useEffect, useMemo, useRef, useState } from 'react';
import { Hash, Users } from 'lucide-react-native';
import { Pressable, SectionList, StyleSheet, Text, View, useWindowDimensions } from 'react-native';
import { useChannels } from '../../hooks/useChannels';
import { useDirectory } from '../../hooks/useDirectory';
import {
  allSelected,
  channelRecipients,
  deselectAll,
  filterRecipients,
  memberRecipients,
  recipientKey,
  selectAll,
  selectedRecipients,
  selectionSummary,
  toggle,
  type ForwardRecipient,
} from '../../lib/forwardRecipients';
import { Avatar } from '../../components/Avatar';
import { Button } from '../../components/Button';
import { Checkbox } from '../../components/Checkbox';
import { EmptyState } from '../../components/EmptyState';
import { LoadingState } from '../../components/QueryState';
import { Modal } from '../../components/Modal';
import { SearchInput } from '../../components/SearchInput';
import { radius, spacing, type ThemeColors } from '../../constants/theme';
import { useThemeColors } from '../../theme/ThemeProvider';

interface ForwardMessageSheetProps {
  visible: boolean;
  onClose: () => void;
  /** Called with every selected recipient (members, then channels) when Forward is pressed. */
  onForward: (recipients: ForwardRecipient[]) => void | Promise<unknown>;
  /** One short line per message being forwarded, in order — shown as a preview above the list. */
  preview?: readonly string[];
}

/** Message previews shown before the recipient list; the rest are summarised as "+ N more". */
const PREVIEW_LINES = 3;

interface Section {
  key: 'members' | 'channels';
  title: string;
  data: ForwardRecipient[];
}

/**
 * "Forward" from a message's action sheet: pick who gets it. Members first, then the channels the signed-in user
 * belongs to, with one search over both, a tick on every row, a Select All for everything the search currently
 * shows (and a per-section one), and a live "N selected · x members, y channels" count.
 *
 * Both lists are the full authorized sets from the existing directory and channel queries — not pages — so Select
 * All really is "all of them". The server re-checks every destination when the forward runs and reports any it
 * refused; the alert that follows names them.
 */
export function ForwardMessageSheet({ visible, onClose, onForward, preview }: ForwardMessageSheetProps) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const { height } = useWindowDimensions();
  const [query, setQuery] = useState('');
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const submitting = useRef(false);

  const directory = useDirectory('');
  const channels = useChannels();

  const members = useMemo(() => memberRecipients(directory.all), [directory.all]);
  const channelRows = useMemo(() => channelRecipients(channels.data ?? []), [channels.data]);
  const shownMembers = useMemo(() => filterRecipients(members, query), [members, query]);
  const shownChannels = useMemo(() => filterRecipients(channelRows, query), [channelRows, query]);
  const visibleAll = useMemo(() => [...shownMembers, ...shownChannels], [shownMembers, shownChannels]);
  const picked = useMemo(() => selectedRecipients(selected, members, channelRows), [selected, members, channelRows]);

  // A fresh sheet every time it opens.
  useEffect(() => {
    if (!visible) {
      setQuery('');
      setSelected(new Set());
      setBusy(false);
      submitting.current = false;
    }
  }, [visible]);

  const sections: Section[] = [
    { key: 'members' as const, title: 'Members', data: shownMembers },
    { key: 'channels' as const, title: 'Channels', data: shownChannels },
  ];
  const everythingSelected = allSelected(selected, visibleAll);

  const submit = async () => {
    // A ref, not just `busy`: a second tap in the same frame must not forward twice.
    if (picked.length === 0 || submitting.current) return;
    submitting.current = true;
    setBusy(true);
    try {
      await onForward(picked);
    } finally {
      onClose();
    }
  };

  const loadingFirst = (directory.isLoading || channels.isLoading) && members.length === 0 && channelRows.length === 0;
  const row = (r: ForwardRecipient) => {
    const on = selected.has(recipientKey(r));
    return (
      <Pressable
        style={styles.row}
        onPress={() => setSelected((prev) => toggle(prev, r))}
        accessibilityRole="checkbox"
        accessibilityState={{ checked: on }}
        accessibilityLabel={`${r.kind === 'channel' ? 'Channel' : 'Member'} ${r.name}`}
      >
        {r.kind === 'channel' ? (
          <View style={styles.channelBadge}>
            <Hash size={18} color={colors.accent} />
          </View>
        ) : (
          <Avatar name={r.name} src={r.avatarUrl} size={38} />
        )}
        <View style={styles.rowText}>
          <Text style={styles.name} numberOfLines={1}>
            {r.name}
          </Text>
          <Text style={styles.sub} numberOfLines={1}>
            {r.subtitle}
          </Text>
        </View>
        <Checkbox checked={on} onPress={() => setSelected((prev) => toggle(prev, r))} />
      </Pressable>
    );
  };

  const sectionHeader = (section: Section) => {
    const failed = section.key === 'members' ? directory.isError && members.length === 0 : channels.isError && channelRows.length === 0;
    const allOn = allSelected(selected, section.data);
    return (
      <View style={styles.sectionHeader}>
        <Text style={styles.sectionTitle}>
          {section.title} ({section.data.length})
        </Text>
        {section.data.length > 0 ? (
          <Pressable
            onPress={() => setSelected((prev) => (allOn ? deselectAll(prev, section.data) : selectAll(prev, section.data)))}
            hitSlop={8}
            accessibilityRole="button"
            accessibilityLabel={allOn ? `Clear all ${section.title.toLowerCase()}` : `Select all ${section.title.toLowerCase()}`}
          >
            <Text style={styles.sectionAction}>{allOn ? 'Clear' : 'Select all'}</Text>
          </Pressable>
        ) : failed ? (
          <Pressable onPress={() => void (section.key === 'members' ? directory.refetch() : channels.refetch())} hitSlop={8} accessibilityRole="button">
            <Text style={styles.sectionAction}>Retry</Text>
          </Pressable>
        ) : null}
      </View>
    );
  };

  const emptyFor = (section: Section) => {
    const failed = section.key === 'members' ? directory.isError && members.length === 0 : channels.isError && channelRows.length === 0;
    const total = section.key === 'members' ? members.length : channelRows.length;
    const text = failed
      ? `Couldn't load ${section.title.toLowerCase()}.`
      : total === 0
        ? section.key === 'members'
          ? 'No other members in this workspace.'
          : "You aren't in any channels."
        : 'No matches.';
    return <Text style={[styles.empty, failed && { color: colors.danger }]}>{text}</Text>;
  };

  return (
    <Modal visible={visible} onClose={onClose} title="Forward to..." scroll={false} maxHeight="88%">
      <View style={[styles.wrap, { height: Math.min(580, Math.round(height * 0.7)) }]}>
        {preview && preview.length > 0 ? (
          <View style={styles.preview} accessibilityLabel={`Forwarding ${preview.length} ${preview.length === 1 ? 'message' : 'messages'}`}>
            <Text style={styles.previewTitle}>{preview.length === 1 ? '1 message' : `${preview.length} messages`}</Text>
            {preview.slice(0, PREVIEW_LINES).map((line, i) => (
              <Text key={i} style={styles.previewLine} numberOfLines={1}>
                {line}
              </Text>
            ))}
            {preview.length > PREVIEW_LINES ? <Text style={styles.previewMore}>+ {preview.length - PREVIEW_LINES} more</Text> : null}
          </View>
        ) : null}
        <SearchInput value={query} onChangeText={setQuery} placeholder="Search members and channels..." />

        <Pressable
          style={styles.selectAllRow}
          onPress={() => setSelected((prev) => (everythingSelected ? deselectAll(prev, visibleAll) : selectAll(prev, visibleAll)))}
          disabled={visibleAll.length === 0}
          accessibilityRole="checkbox"
          accessibilityState={{ checked: everythingSelected, disabled: visibleAll.length === 0 }}
          accessibilityLabel="Select all"
        >
          <Checkbox
            checked={everythingSelected}
            onPress={() => setSelected((prev) => (everythingSelected ? deselectAll(prev, visibleAll) : selectAll(prev, visibleAll)))}
          />
          <Text style={[styles.selectAllText, visibleAll.length === 0 && { color: colors.muted }]}>
            {everythingSelected ? 'Deselect all' : 'Select all'}
            {query.trim() ? ` (${visibleAll.length} matching)` : ` (${visibleAll.length})`}
          </Text>
        </Pressable>

        {loadingFirst ? (
          <LoadingState label="Loading members and channels..." />
        ) : (
          <SectionList<ForwardRecipient, Section>
            sections={sections}
            keyExtractor={(r) => recipientKey(r)}
            style={styles.list}
            keyboardShouldPersistTaps="handled"
            stickySectionHeadersEnabled
            renderSectionHeader={({ section }) => sectionHeader(section)}
            renderSectionFooter={({ section }) => (section.data.length === 0 ? emptyFor(section) : null)}
            renderItem={({ item }) => row(item)}
            ListEmptyComponent={<EmptyState icon={Users} title="Nobody to forward to" />}
          />
        )}

        <Text style={styles.count} accessibilityLiveRegion="polite">
          {selectionSummary(picked)}
        </Text>
        <View style={styles.actions}>
          <Button title="Cancel" variant="ghost" onPress={onClose} style={styles.cancel} />
          <Button
            title={picked.length > 1 ? `Forward to ${picked.length}` : 'Forward'}
            onPress={() => void submit()}
            disabled={picked.length === 0}
            loading={busy}
            style={styles.confirm}
          />
        </View>
      </View>
    </Modal>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    wrap: { gap: spacing.sm },
    preview: { gap: 2, padding: spacing.sm, borderRadius: radius.card, backgroundColor: colors.surface2 },
    previewTitle: { fontSize: 12, fontWeight: '800', letterSpacing: 0.4, textTransform: 'uppercase', color: colors.muted },
    previewLine: { fontSize: 13, color: colors.fg },
    previewMore: { fontSize: 12, color: colors.muted },
    list: { flex: 1 },
    selectAllRow: { flexDirection: 'row', alignItems: 'center', gap: spacing.md, paddingVertical: spacing.xs },
    selectAllText: { fontSize: 14, fontWeight: '700', color: colors.fg },
    sectionHeader: {
      flexDirection: 'row',
      alignItems: 'center',
      justifyContent: 'space-between',
      paddingVertical: spacing.xs,
      paddingHorizontal: 2,
      backgroundColor: colors.surface,
      borderBottomWidth: StyleSheet.hairlineWidth,
      borderBottomColor: colors.border,
    },
    sectionTitle: { fontSize: 12, fontWeight: '800', letterSpacing: 0.5, textTransform: 'uppercase', color: colors.muted },
    sectionAction: { fontSize: 13, fontWeight: '700', color: colors.accent },
    row: { flexDirection: 'row', alignItems: 'center', gap: spacing.md, paddingVertical: spacing.sm },
    rowText: { flex: 1, gap: 1 },
    name: { fontSize: 15, fontWeight: '600', color: colors.fg },
    sub: { fontSize: 12, color: colors.muted },
    channelBadge: { width: 38, height: 38, borderRadius: radius.pill, alignItems: 'center', justifyContent: 'center', backgroundColor: colors.accentSoft },
    empty: { fontSize: 13, color: colors.muted, paddingVertical: spacing.sm, paddingHorizontal: 2 },
    count: { fontSize: 13, color: colors.muted },
    actions: { flexDirection: 'row', gap: spacing.sm },
    cancel: { flex: 1 },
    confirm: { flex: 2 },
  });
}
