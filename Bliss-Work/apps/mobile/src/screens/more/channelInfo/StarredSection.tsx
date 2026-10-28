import { useMemo } from 'react';
import { Star } from 'lucide-react-native';
import { ActivityIndicator, Pressable, StyleSheet, Text, View } from 'react-native';
import type { ChannelMessageDTO } from '@taskboard/shared';
import { EmptyState } from '../../../components/EmptyState';
import { ErrorState } from '../../../components/QueryState';
import { useChannelStarredMessages, useToggleStar } from '../../../hooks/useStarredMessages';
import { starredPreview } from '../../../lib/starredMessages';
import { spacing, type ThemeColors } from '../../../constants/theme';
import { useThemeColors } from '../../../theme/ThemeProvider';
import { Section } from './Section';

/**
 * The caller's own starred messages in this channel. The server returns only the caller's stars
 * (per user), and only to a member of the channel. Tapping one goes back to the channel and scrolls
 * to the original message; the star button removes it (the same request the long-press menu makes, so the
 * conversation's bubbles and this list stay in step through one shared cache).
 */
export function StarredSection({ channelId, onOpen }: { channelId: string; onOpen: (message: ChannelMessageDTO) => void }) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const { data, isLoading, isError, error, refetch } = useChannelStarredMessages(channelId);
  const { toggle } = useToggleStar(useMemo(() => ({ kind: 'channel' as const, id: channelId }), [channelId]));

  return (
    <Section title="Starred messages">
      {isLoading ? (
        <ActivityIndicator color={colors.accent} accessibilityLabel="Loading starred messages" style={styles.pad} />
      ) : isError ? (
        <ErrorState title="Unable to load starred messages" error={error} onRetry={() => void refetch()} />
      ) : !data || data.length === 0 ? (
        <EmptyState icon={Star} title="No starred messages" subtitle="Press and hold a message, then choose Star to keep it here." />
      ) : (
        data.map((m, i) => (
          <View key={m.id} style={[styles.row, i > 0 && styles.divider]}>
            <Pressable
              onPress={() => onOpen(m)}
              style={styles.body}
              accessibilityRole="button"
              accessibilityLabel={`Starred message from ${m.senderDisplayName || m.senderUsername}: ${starredPreview(m.body)}`}
              accessibilityHint="Opens the channel at this message"
            >
              <View style={styles.meta}>
                <Text style={styles.sender} numberOfLines={1}>
                  {m.senderDisplayName || m.senderUsername}
                </Text>
                <Text style={styles.date}>{new Date(m.createdAt).toLocaleDateString()}</Text>
              </View>
              <Text style={styles.preview} numberOfLines={3}>
                {starredPreview(m.body)}
              </Text>
            </Pressable>
            <Pressable onPress={() => toggle(m.id, true)} hitSlop={10} style={styles.starBtn} accessibilityRole="button" accessibilityLabel="Unstar message">
              <Star size={18} color="#F5B301" fill="#F5B301" />
            </Pressable>
          </View>
        ))
      )}
    </Section>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    pad: { paddingVertical: spacing.lg },
    row: { flexDirection: 'row', alignItems: 'flex-start', gap: spacing.sm, paddingVertical: spacing.sm },
    divider: { borderTopWidth: StyleSheet.hairlineWidth, borderTopColor: colors.border },
    body: { flex: 1, gap: 2 },
    meta: { flexDirection: 'row', justifyContent: 'space-between', gap: spacing.sm },
    sender: { flexShrink: 1, fontSize: 13, fontWeight: '700', color: colors.accent },
    date: { fontSize: 12, color: colors.muted },
    preview: { fontSize: 14, color: colors.fg },
    starBtn: { padding: spacing.xs },
  });
}
