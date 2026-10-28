import { useMemo } from 'react';
import { Hash } from 'lucide-react-native';
import { ActivityIndicator, Pressable, SectionList, StyleSheet, Text, View, useWindowDimensions } from 'react-native';
import { ApiError, type ChannelSeenMemberDTO } from '@taskboard/shared';
import { errorText } from '@taskboard/app/lib/errorText';
import { readablePrefix } from '@taskboard/app/chatEnvelope';
import { Avatar } from '../../components/Avatar';
import { Modal } from '../../components/Modal';
import { radius, spacing, type ThemeColors } from '../../constants/theme';
import { useChannelSeenBy } from '../../hooks/useChannelSeen';
import { useDirectory } from '../../hooks/useDirectory';
import { seenByTime, seenSummary } from '../../lib/channelSeen';
import { useThemeColors } from '../../theme/ThemeProvider';

interface ChannelSeenBySheetProps {
  visible: boolean;
  onClose: () => void;
  channelId: string;
  channelName: string;
  /** The message whose readers are shown; null while closed. */
  message: { id: string; body: string } | null;
}

/** The text a message is previewed by: its readable part, so a photo reads "🖼️ photo.jpg · 2.0 MB" rather than raw JSON. */
export const previewOf = (body: string): string => readablePrefix(body).replace(/\s+/g, ' ').trim() || 'Message';

interface Section {
  key: 'seen' | 'unseen';
  title: string;
}

/**
 * "Seen by" for one of my channel messages, as a bottom sheet: the channel and a preview of the message, then two
 * sections — Seen (members whose read position has reached it, newest first, each with the time they had caught
 * up BY) and Not Seen Yet (every other eligible member). The sender is never in either. Each list loads a page at
 * a time with "Load more", so a big channel is never fetched whole, and both refresh while the sheet is open.
 *
 * Everything shown is what the server persisted; a member is never listed as having seen it because they are
 * online. Profile photos come from the workspace directory when the member has one.
 */
export function ChannelSeenBySheet({ visible, onClose, channelId, channelName, message }: ChannelSeenBySheetProps) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const { height } = useWindowDimensions();
  const messageId = message?.id;
  const seen = useChannelSeenBy(channelId, messageId, 'seen', visible);
  const unseen = useChannelSeenBy(channelId, messageId, 'unseen', visible);
  const directory = useDirectory('');
  const avatarOf = useMemo(() => new Map(directory.all.map((u) => [u.id, u.avatarUrl])), [directory.all]);

  const total = seen.eligibleCount ?? unseen.eligibleCount;
  const seenTotal = seen.seenCount ?? unseen.seenCount;
  const loading = seen.isLoading && unseen.isLoading;
  const refused = [seen.error, unseen.error].some((e) => e instanceof ApiError && e.status === 403);
  const failed = seen.isError && unseen.isError;
  const sections: Section[] = [
    { key: 'seen', title: 'Seen' },
    { key: 'unseen', title: 'Not Seen Yet' },
  ];
  const list = (k: Section['key']) => (k === 'seen' ? seen : unseen);

  const row = (m: ChannelSeenMemberDTO, k: Section['key']) => {
    const time = k === 'seen' ? seenByTime(m.readAt) : null;
    const name = directory.all.find((u) => u.id === m.userId)?.displayName || m.name || 'Member';
    return (
      <View style={styles.row} accessibilityLabel={k === 'seen' ? `${name}, seen${time ? ` ${time}` : ''}` : `${name}, not seen yet`}>
        <Avatar name={name} src={avatarOf.get(m.userId)} size={36} />
        <View style={styles.rowText}>
          <Text style={styles.name} numberOfLines={1}>
            {name}
          </Text>
          <Text style={[styles.sub, k === 'seen' && { color: colors.success }]} numberOfLines={1}>
            {k === 'seen' ? (time ? `Seen · ${time}` : 'Seen') : 'Not seen yet'}
          </Text>
        </View>
      </View>
    );
  };

  const footer = (k: Section['key']) => {
    const l = list(k);
    if (l.isLoading) return <ActivityIndicator color={colors.accent} style={styles.footerSpinner} />;
    if (l.isError) {
      return (
        <View style={styles.footerRow}>
          <Text style={[styles.empty, { color: colors.danger }]}>Couldn't load this list.</Text>
          <Pressable onPress={() => void l.refetch()} hitSlop={8} accessibilityRole="button" accessibilityLabel={`Retry ${k === 'seen' ? 'seen' : 'not seen yet'} list`}>
            <Text style={styles.action}>Retry</Text>
          </Pressable>
        </View>
      );
    }
    if (l.legacy && k === 'unseen') {
      return <Text style={styles.empty}>The list of members who haven't seen it needs a server update.</Text>;
    }
    if (l.members.length === 0) {
      return <Text style={styles.empty}>{k === 'seen' ? 'Nobody has seen this yet.' : total === 0 ? 'Nobody else is in this channel.' : 'Everyone has seen this.'}</Text>;
    }
    if (l.hasNextPage) {
      return (
        <Pressable onPress={() => void l.fetchNextPage()} disabled={l.isFetchingNextPage} style={styles.more} accessibilityRole="button" accessibilityLabel={`Load more ${k === 'seen' ? 'seen' : 'not seen yet'}`}>
          {l.isFetchingNextPage ? <ActivityIndicator size="small" color={colors.accent} /> : <Text style={styles.action}>Load more</Text>}
        </Pressable>
      );
    }
    return null;
  };

  return (
    <Modal visible={visible} onClose={onClose} title="Seen by" scroll={false} maxHeight="85%">
      <View style={[styles.wrap, { height: Math.min(560, Math.round(height * 0.68)) }]}>
        <View style={styles.channelRow}>
          <View style={styles.channelBadge}>
            <Hash size={14} color={colors.accent} />
          </View>
          <Text style={styles.channelName} numberOfLines={1}>
            {channelName}
          </Text>
        </View>
        <View style={styles.preview}>
          <Text style={styles.previewText} numberOfLines={2}>
            {message ? previewOf(message.body) : ''}
          </Text>
        </View>

        {loading ? (
          <View style={styles.center}>
            <ActivityIndicator color={colors.accent} />
            <Text style={styles.empty}>Loading…</Text>
          </View>
        ) : refused ? (
          <View style={styles.center}>
            <Text style={styles.empty}>Only the person who sent a message can see who has read it.</Text>
          </View>
        ) : failed ? (
          <View style={styles.center}>
            <Text style={[styles.empty, { color: colors.danger }]}>{errorText(seen.error)}</Text>
            <Pressable
              onPress={() => {
                void seen.refetch();
                void unseen.refetch();
              }}
              accessibilityRole="button"
              accessibilityLabel="Retry"
            >
              <Text style={styles.action}>Retry</Text>
            </Pressable>
          </View>
        ) : (
          <>
            {seenTotal !== undefined ? (
              <Text style={styles.summary} accessibilityLiveRegion="polite">
                {seenSummary(seenTotal, total ?? null)}
              </Text>
            ) : null}
            <SectionList<ChannelSeenMemberDTO, Section>
              sections={sections.map((s) => ({ ...s, data: list(s.key).members }))}
              keyExtractor={(m, i) => `${m.userId}:${i}`}
              style={styles.list}
              stickySectionHeadersEnabled
              renderSectionHeader={({ section }) => {
                const count = section.key === 'seen' ? seenTotal : total !== undefined && seenTotal !== undefined ? Math.max(0, total - seenTotal) : undefined;
                return (
                  <View style={styles.sectionHeader}>
                    <Text style={styles.sectionTitle}>
                      {section.title}
                      {count !== undefined && !(section.key === 'unseen' && list('unseen').legacy) ? ` (${count})` : ''}
                    </Text>
                  </View>
                );
              }}
              renderItem={({ item, section }) => row(item, section.key)}
              renderSectionFooter={({ section }) => footer(section.key)}
            />
            <Text style={styles.note}>
              Times show when each member last caught up in this channel, so they are the latest the message could have been seen.
            </Text>
          </>
        )}
      </View>
    </Modal>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    wrap: { gap: spacing.sm },
    channelRow: { flexDirection: 'row', alignItems: 'center', gap: spacing.sm },
    channelBadge: { width: 24, height: 24, borderRadius: radius.pill, alignItems: 'center', justifyContent: 'center', backgroundColor: colors.accentSoft },
    channelName: { flex: 1, fontSize: 14, fontWeight: '700', color: colors.fg },
    preview: { borderLeftWidth: 2, borderLeftColor: colors.accent, paddingLeft: spacing.sm },
    previewText: { fontSize: 13, lineHeight: 18, color: colors.textSecondary },
    summary: { fontSize: 13, fontWeight: '700', color: colors.fg },
    list: { flex: 1 },
    center: { flex: 1, alignItems: 'center', justifyContent: 'center', gap: spacing.sm, paddingHorizontal: spacing.lg },
    sectionHeader: { paddingVertical: spacing.xs, backgroundColor: colors.surface, borderBottomWidth: StyleSheet.hairlineWidth, borderBottomColor: colors.border },
    sectionTitle: { fontSize: 12, fontWeight: '800', letterSpacing: 0.5, textTransform: 'uppercase', color: colors.muted },
    row: { flexDirection: 'row', alignItems: 'center', gap: spacing.md, paddingVertical: spacing.sm },
    rowText: { flex: 1, gap: 1 },
    name: { fontSize: 15, fontWeight: '600', color: colors.fg },
    sub: { fontSize: 12, color: colors.muted },
    empty: { fontSize: 13, color: colors.muted, paddingVertical: spacing.sm },
    footerRow: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between' },
    footerSpinner: { paddingVertical: spacing.sm },
    more: { alignItems: 'center', justifyContent: 'center', minHeight: 40 },
    action: { fontSize: 13, fontWeight: '700', color: colors.accent },
    note: { fontSize: 11, lineHeight: 15, color: colors.muted },
  });
}
