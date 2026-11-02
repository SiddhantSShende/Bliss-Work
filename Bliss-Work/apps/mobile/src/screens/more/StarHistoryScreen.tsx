import { useCallback, useMemo, useRef } from 'react';
import { ArrowLeft, FileText, Image as ImageIcon, Link2, MapPin, Music, Star, Video, type LucideIcon } from 'lucide-react-native';
import { ActivityIndicator, Alert, FlatList, Pressable, RefreshControl, StyleSheet, Text, View } from 'react-native';
import { useFocusEffect } from '@react-navigation/native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import type { BottomTabNavigationProp } from '@react-navigation/bottom-tabs';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import type { StarredMessageDTO } from '@taskboard/shared';
import { useSession } from '@taskboard/app/store/session';
import { Avatar } from '../../components/Avatar';
import { EmptyState } from '../../components/EmptyState';
import { ErrorState, LoadingState } from '../../components/QueryState';
import { spacing, type ThemeColors } from '../../constants/theme';
import { useDirectory } from '../../hooks/useDirectory';
import { useStarHistory, useUnstarFromHistory } from '../../hooks/useStarredMessages';
import { flattenHistory, starContentKind, starredWhen, starScopeLabel, starTarget, type StarContentKind } from '../../lib/starHistory';
import { starHistoryLoadFailure, starredPreview } from '../../lib/starredMessages';
import { labelFor } from '../../lib/you';
import type { AppTabParamList, MoreStackParamList } from '../../navigation/types';
import { useThemeColors } from '../../theme/ThemeProvider';
import { padForBar, useBarInset } from '../../navigation/barInset';

type Props = NativeStackScreenProps<MoreStackParamList, 'StarHistory'>;

const KIND_ICON: Partial<Record<StarContentKind, { icon: LucideIcon; label: string }>> = {
  image: { icon: ImageIcon, label: 'Photo' },
  video: { icon: Video, label: 'Video' },
  audio: { icon: Music, label: 'Audio' },
  file: { icon: FileText, label: 'File' },
  link: { icon: Link2, label: 'Link' },
  location: { icon: MapPin, label: 'Location' },
};

const GOLD = '#F5B301';

/**
 * Star History: every message the signed-in user has starred, in direct chats and channels, newest star first.
 * The list is the server's (`GET /api/v1/stars`), which only ever returns the caller's own stars and only for
 * conversations they are still in; it pages with a cursor ("load more" as you scroll) and refreshes when the
 * screen is shown again, so a star set or removed elsewhere appears here.
 *
 * Each entry shows who sent it, where it lives, a preview (with an icon for a photo, video, file, link or
 * location), and when it was starred. Tapping it opens the original conversation and scrolls to the message;
 * the gold star removes it from the history (and from the message itself) — rolled back with a message if the
 * server refuses.
 */
export function StarHistoryScreen({ navigation }: Props) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const barInset = useBarInset();
  const insets = useSafeAreaInsets();
  const me = useSession((s) => s.user?.id);
  const directory = useDirectory('');
  const avatarOf = useMemo(() => new Map(directory.all.map((u) => [u.id, u])), [directory.all]);
  const history = useStarHistory();
  const { unstar } = useUnstarFromHistory();
  const items = useMemo(() => flattenHistory(history.data), [history.data]);

  // Coming back to the screen (or from another stack) shows the current stars; the first focus is the initial load.
  const firstFocus = useRef(true);
  useFocusEffect(
    useCallback(() => {
      if (firstFocus.current) {
        firstFocus.current = false;
        return;
      }
      void history.refetch();
      // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [history.refetch]),
  );

  const open = (item: StarredMessageDTO) => {
    const target = starTarget(item);
    if (!target) {
      Alert.alert("Can't open this message", "Its conversation isn't available. You can still remove the star.");
      return;
    }
    if (target.kind === 'channel') {
      navigation.navigate('ChannelConversation', { channelId: target.channelId, channelName: target.channelName, focusMessageId: target.messageId });
      return;
    }
    // Direct chats live in the Chats tab.
    navigation.getParent<BottomTabNavigationProp<AppTabParamList>>()?.navigate('Chats', {
      screen: 'ChatConversation',
      initial: false, // keep the Chats list under the chat: Back returns to it
      params: { conversationId: target.conversationId, peerId: target.peerId, peerName: target.peerName, focusMessageId: target.messageId },
    });
  };

  const renderItem = ({ item }: { item: StarredMessageDTO }) => {
    const sender = labelFor(item.senderId, item.senderDisplayName || item.senderUsername || 'Member', me);
    const kind = starContentKind(item.body);
    const badge = KIND_ICON[kind];
    const when = starredWhen(item.starredAt);
    const preview = starredPreview(item.body);
    return (
      <View style={styles.row}>
        <Pressable
          onPress={() => open(item)}
          style={styles.body}
          accessibilityRole="button"
          accessibilityLabel={`${sender} in ${starScopeLabel(item)}: ${preview}${when ? `. ${when}` : ''}`}
          accessibilityHint="Opens the conversation at this message"
        >
          <Avatar name={sender} src={avatarOf.get(item.senderId)?.avatarUrl} size={36} />
          <View style={styles.text}>
            <View style={styles.meta}>
              <Text style={styles.sender} numberOfLines={1}>
                {sender}
              </Text>
              <Text style={styles.scope} numberOfLines={1}>
                {starScopeLabel(item)}
              </Text>
            </View>
            <View style={styles.previewRow}>
              {badge ? <badge.icon size={14} color={colors.accent} accessibilityLabel={badge.label} /> : null}
              <Text style={styles.preview} numberOfLines={3}>
                {preview}
              </Text>
            </View>
            {when ? <Text style={styles.when}>{when}</Text> : null}
          </View>
        </Pressable>
        <Pressable onPress={() => unstar(item)} hitSlop={10} style={styles.starBtn} accessibilityRole="button" accessibilityLabel={`Unstar message from ${sender}`}>
          <Star size={20} color={GOLD} fill={GOLD} />
        </Pressable>
      </View>
    );
  };

  return (
    <View style={[styles.flex, { paddingTop: insets.top }]}>
      <View style={styles.header}>
        <Pressable onPress={() => navigation.goBack()} hitSlop={8} accessibilityRole="button" accessibilityLabel="Back">
          <ArrowLeft size={22} color={colors.fg} />
        </Pressable>
        <Text style={styles.title} accessibilityRole="header">
          Starred messages
        </Text>
        <View style={styles.headerSpacer} />
      </View>

      {history.isLoading ? (
        <LoadingState label="Loading starred messages..." />
      ) : history.isError && items.length === 0 ? (
        <ErrorState title={starHistoryLoadFailure(history.error)} error={history.error} onRetry={() => void history.refetch()} />
      ) : (
        <FlatList<StarredMessageDTO>
          data={items}
          keyExtractor={(m) => m.messageId}
          renderItem={renderItem}
          contentContainerStyle={padForBar(items.length === 0 ? styles.emptyWrap : styles.list, barInset)}
          refreshControl={<RefreshControl refreshing={history.isRefetching && !history.isFetchingNextPage} onRefresh={() => void history.refetch()} tintColor={colors.accent} />}
          onEndReached={() => history.hasNextPage && !history.isFetchingNextPage && void history.fetchNextPage()}
          onEndReachedThreshold={0.4}
          ListEmptyComponent={<EmptyState icon={Star} title="No starred messages" subtitle="Press and hold a message in a chat or channel, then choose Star to keep it here." />}
          ListFooterComponent={
            history.isFetchingNextPage ? (
              <ActivityIndicator color={colors.accent} accessibilityLabel="Loading more" style={styles.footer} />
            ) : history.isError && items.length > 0 ? (
              <Pressable onPress={() => void history.fetchNextPage()} style={styles.footer} accessibilityRole="button" accessibilityLabel="Retry loading more">
                <Text style={[styles.when, { color: colors.danger }]}>Couldn't load more. Tap to retry.</Text>
              </Pressable>
            ) : undefined
          }
        />
      )}
    </View>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    flex: { flex: 1, backgroundColor: colors.bg },
    header: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', paddingHorizontal: spacing.lg, paddingVertical: spacing.md },
    title: { fontSize: 17, fontWeight: '700', color: colors.fg },
    list: { paddingHorizontal: spacing.lg, paddingBottom: spacing.xl },
    emptyWrap: { flexGrow: 1, justifyContent: 'center', paddingHorizontal: spacing.lg },
    row: { flexDirection: 'row', alignItems: 'flex-start', gap: spacing.sm, paddingVertical: spacing.md, borderBottomWidth: StyleSheet.hairlineWidth, borderBottomColor: colors.border },
    body: { flex: 1, flexDirection: 'row', gap: spacing.md },
    text: { flex: 1, gap: 3 },
    meta: { flexDirection: 'row', alignItems: 'center', gap: spacing.sm },
    sender: { flexShrink: 1, fontSize: 14, fontWeight: '700', color: colors.fg },
    scope: { flexShrink: 1, fontSize: 12, fontWeight: '600', color: colors.accent },
    previewRow: { flexDirection: 'row', alignItems: 'flex-start', gap: 6 },
    preview: { flex: 1, fontSize: 14, lineHeight: 19, color: colors.textSecondary },
    when: { fontSize: 11, color: colors.muted },
    starBtn: { padding: spacing.xs },
    footer: { paddingVertical: spacing.lg, alignItems: 'center' },
    headerSpacer: { width: 22 },
  });
}
