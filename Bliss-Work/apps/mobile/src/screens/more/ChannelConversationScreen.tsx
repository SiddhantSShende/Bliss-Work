import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useFocusEffect, useIsFocused } from '@react-navigation/native';
import { ArrowLeft, ChevronRight, Info, MoreVertical, Phone, Video, X } from 'lucide-react-native';
import {
  ActivityIndicator,
  Alert,
  Dimensions,
  FlatList,
  Pressable,
  StyleSheet,
  Text,
  View,
} from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import type { ChannelMessageDTO } from '@taskboard/shared';
import { useSession } from '@taskboard/app/store/session';
import { copyMessageWithFeedback } from '../../lib/copyMessage';
import { starredPreview } from '../../lib/starredMessages';
import type { Rect } from '../../lib/messageMenuLayout';
import { attachmentIdsOf, parseChatEnvelope, readablePrefix, type MediaItem } from '@taskboard/app/chatEnvelope';
import { useAttachmentLinks } from '@taskboard/app/lib/useAttachmentLinks';
import {
  useChannelMessages,
  useChannelReactions,
  useChannels,
  useSendChannelMessage,
  useSetChannelMessagePin,
  useSetChannelReaction,
} from '../../hooks/useChannels';
import { useMessageSelection } from '../../hooks/useMessageSelection';
import { useSelectionActions } from '../../hooks/useSelectionActions';
import { ErrorState, LoadingState } from '../../components/QueryState';
import { useMutedConversations } from '../../hooks/useMutedConversations';
import { isUnsentMessageId, useStarredIds, useToggleStar } from '../../hooks/useStarredMessages';
import { EmojiPickerModal } from '../../components/EmojiPickerModal';
import { MessageRow } from '../../components/MessageRow';
import { MessageBubble } from '../../components/MessageBubble';
import { MessageContextMenu } from '../../components/MessageContextMenu';
import { SelectionToolbar } from '../../components/SelectionToolbar';
import { ChatKeyboardAvoider } from '../../components/ChatKeyboardAvoider';
import { Composer } from '../../components/Composer';
import { ComposerDock } from '../../components/ComposerDock';
import { PendingAttachmentTray } from '../../components/PendingAttachmentTray';
import { useAttachmentDownload } from '../../hooks/useAttachmentDownload';
import { useChatAttachments } from '../../hooks/useChatAttachments';
import { SearchInput } from '../../components/SearchInput';
import { spacing, type ThemeColors } from '../../constants/theme';
import type { MoreStackParamList } from '../../navigation/types';
import { useThemeColors } from '../../theme/ThemeProvider';
import { useCalls } from '../../calls/CallProvider';
import { clearThreadFocused, setThreadFocused } from '../../calls/messageNotifications';
import { protectThread } from '../../security/screenSecurity';
import { ChatHeaderMenu, type ChatHeaderMenuAnchor } from '../chats/ChatHeaderMenu';
import { ChatMediaLinksModal } from '../chats/ChatMediaLinksModal';
import { ForwardMessageSheet } from '../chats/ForwardMessageSheet';
import { ChannelSeenBySheet } from '../chats/ChannelSeenBySheet';
import { useAppActive } from '../../hooks/useAppActive';
import { useJumpToMessage } from '../../hooks/useJumpToMessage';
import { useChannelRead } from '../../hooks/useChannelRead';
import { useChannelSeenCounts } from '../../hooks/useChannelSeen';
import { ownConfirmedMessageIds, receiptView } from '../../lib/channelSeen';
import { buildMessageActions } from '../chats/MessageActionSheet';
import { ChannelRowMenu } from './ChannelRowMenu';

type Props = NativeStackScreenProps<MoreStackParamList, 'ChannelConversation'>;

/** Where the popup goes when the pressed message could not be measured: the middle of the screen. */
const fallbackAnchor = (): Rect => {
  const { width, height } = Dimensions.get('window');
  return { x: 0, y: height / 2 - 30, width, height: 60 };
};

const URL_PATTERN = /https?:\/\/[^\s]+/gi;

function formatTime(iso: string): string {
  return new Date(iso).toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' });
}

/** Channel thread — brought to feature parity with ChatConversationScreen
 *  (header dropdown, reactions, long-press message actions, search,
 *  selection) in this pass; see that screen for the shared shape (this file
 *  mirrors its structure deliberately rather than a forced shared hook —
 *  the two screens' data/permission model differ enough that the codebase
 *  already keeps their send/message hooks separate, same reasoning here). */
export function ChannelConversationScreen({ route, navigation }: Props) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const { channelId, channelName: routeChannelName, focusMessageId } = route.params;
  const { startChannelCall } = useCalls();
  const insets = useSafeAreaInsets();
  const me = useSession((s) => s.user);
  // While this exact channel is on screen, a new message in it should not
  // also raise an OS notification for what the user is already reading.
  useFocusEffect(
    useCallback(() => {
      const ref = { kind: 'channel' as const, id: channelId };
      setThreadFocused(ref);
      // Screenshots of this channel are blocked (and reported) while it is on screen.
      const release = protectThread({ kind: 'channel', channelId });
      return () => {
        clearThreadFocused(ref);
        release();
      };
    }, [channelId]),
  );
  const { data: channels } = useChannels();
  // The name in the route params is a snapshot from when the screen opened; the channel list is kept
  // live by the channel.renamed event, so a rename shows here at once.
  const channelName = channels?.find((c) => c.id === channelId)?.name || routeChannelName;
  const myRole = channels?.find((c) => c.id === channelId)?.myRole ?? '';
  const canManage = myRole === 'owner' || myRole === 'admin';
  const { messages, isLoading, isError, error, refetch, hasNextPage, fetchNextPage, isFetchingNextPage, data } = useChannelMessages(channelId);
  const reactionsFor = useChannelReactions(channelId, (data?.pageParams as (number | undefined)[] | undefined) ?? [undefined]);
  const setReaction = useSetChannelReaction(channelId);
  const send = useSendChannelMessage(channelId);
  const setPin = useSetChannelMessagePin(channelId);
  const { isMuted, toggle: toggleMute } = useMutedConversations();
  const starScope = useMemo(() => ({ kind: 'channel' as const, id: channelId }), [channelId]);
  const { isStarred } = useStarredIds(starScope);
  const { toggle: toggleStar } = useToggleStar(starScope);
  const [draft, setDraft] = useState('');

  // READ RECEIPTS. A message counts as read only once it has been on screen while this channel is the focused
  // screen and the app is in the foreground (hooks/useChannelRead). The sender's "Seen by N" comes from the
  // persisted receipts, one batched request for all of my own messages, refreshed while I am looking.
  const focused = useIsFocused();
  const appActive = useAppActive();
  const looking = focused && appActive;
  const channelRead = useChannelRead(channelId, looking);
  const ownIds = useMemo(() => ownConfirmedMessageIds(messages, me?.id), [messages, me?.id]);
  const seenCounts = useChannelSeenCounts(channelId, ownIds, looking);
  const [seenByFor, setSeenByFor] = useState<ChannelMessageDTO | null>(null);

  const moreButtonRef = useRef<any>(null);
  const [headerMenuOpen, setHeaderMenuOpen] = useState(false);
  const [headerMenuAnchor, setHeaderMenuAnchor] = useState<ChatHeaderMenuAnchor | null>(null);
  const [rowMenuOpen, setRowMenuOpen] = useState(false);
  const [mediaLinksOpen, setMediaLinksOpen] = useState(false);
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState('');
  // Long press → the reaction bar + action menu, anchored to the pressed message; Forward/Delete from it start a
  // multi-message selection with that message ticked.
  const [menuFor, setMenuFor] = useState<{ message: ChannelMessageDTO; anchor: Rect | null } | null>(null);
  const selection = useMessageSelection(channelId, messages);
  const selectionMode = selection.active;
  const { cancel: cancelSelection } = selection;
  const selectionScope = useMemo(() => ({ kind: 'channel' as const, id: channelId }), [channelId]);
  const describeMessage = useCallback((m: ChannelMessageDTO) => `${m.senderDisplayName || m.senderUsername}: ${starredPreview(m.body)}`, []);
  const selectionActions = useSelectionActions({ scope: selectionScope, selection, meId: me?.id, describe: describeMessage });
  // Leaving the screen (another chat, Channel Info…) drops the selection and any open menu: nothing stale survives.
  useFocusEffect(
    useCallback(
      () => () => {
        cancelSelection();
        setMenuFor(null);
      },
      [cancelSelection],
    ),
  );
  const [emojiPickerFor, setEmojiPickerFor] = useState<ChannelMessageDTO | null>(null);
  const [replyTarget, setReplyTarget] = useState<ChannelMessageDTO | null>(null);

  // Wired here for the first time — channel bubbles previously rendered
  // attachments with no resolver at all (always the loading spinner state).
  // Same batching rationale as ChatConversationScreen's own copy of this.
  const attachmentIds = useMemo(
    () => [...new Set(messages.flatMap((m) => attachmentIdsOf(parseChatEnvelope(m.body))))],
    [messages],
  );
  const { urlFor, isResolved } = useAttachmentLinks(attachmentIds);

  const mediaFiles = useMemo(() => {
    const items: MediaItem[] = [];
    for (const m of messages) {
      const envelope = parseChatEnvelope(m.body);
      if (envelope?.kind === 'media') items.push(...envelope.items);
    }
    return items;
  }, [messages]);

  const chatLinks = useMemo(() => {
    const found = new Set<string>();
    for (const m of messages) {
      if (parseChatEnvelope(m.body)) continue;
      readablePrefix(m.body)
        .match(URL_PATTERN)
        ?.forEach((url) => found.add(url));
    }
    return [...found];
  }, [messages]);

  const displayedMessages = useMemo(() => {
    const query = searchQuery.trim().toLowerCase();
    if (!searchOpen || !query) return messages;
    return messages.filter((m) => readablePrefix(m.body).toLowerCase().includes(query));
  }, [messages, searchOpen, searchQuery]);

  // Newest first, as the inverted list wants it.
  const listData = useMemo(() => [...displayedMessages].reverse(), [displayedMessages]);
  const listRef = useRef<FlatList<ChannelMessageDTO>>(null);
  // "Go to the original message" (Star History, Channel Info → Starred Messages): see hooks/useJumpToMessage.
  const { highlightId, onScrollToIndexFailed } = useJumpToMessage<ChannelMessageDTO>({
    focusMessageId,
    listData,
    listRef,
    isLoading,
    hasNextPage,
    isFetchingNextPage,
    fetchNextPage,
    clearFocus: () => navigation.setParams({ focusMessageId: undefined }),
    searchOpen,
    closeSearch: () => closeSearch(),
    notFoundMessage: 'That message is no longer in this channel.',
  });

  const attachments = useChatAttachments(
    channelId,
    (body, replyToId) => send.mutateAsync(replyToId ? { body, replyToId } : body),
    'channel',
  );
  const downloadFile = useAttachmentDownload();
  /** The images/files a message carries, for the menu's Download. */
  const mediaItemsOf = (m: ChannelMessageDTO | null): MediaItem[] => {
    const envelope = m && !m.deletedForAll ? parseChatEnvelope(m.body) : null;
    return envelope?.kind === 'media' ? envelope.items : [];
  };

  const onSend = async () => {
    // Files are waiting: Send is what uploads them and sends the message. The composer is cleared only once it all
    // went out — on any failure the text, the files and the reply target stay exactly as they were, ready to retry.
    if (attachments.hasPending) {
      const text = draft;
      const replyToId = replyTarget?.id;
      const result = await attachments.submit({ text, replyToId });
      if (result.ok) {
        setDraft((d) => (d === text ? '' : d)); // not if they have typed something new meanwhile
        setReplyTarget(null);
      } else if (result.reason === 'text-failed') {
        setReplyTarget(null); // the attachments already carried the reply
      }
      return;
    }
    const body = draft.trim();
    if (!body) return;
    setDraft('');
    const replyToId = replyTarget?.id;
    setReplyTarget(null);
    send.mutate(replyToId ? { body, replyToId } : body);
  };

  const openHeaderMenu = () => {
    if (headerMenuOpen) {
      setHeaderMenuOpen(false);
      return;
    }
    moreButtonRef.current?.measureInWindow((x: number, y: number, width: number, height: number) => {
      setHeaderMenuAnchor({ top: y + height + spacing.xs, right: Dimensions.get('window').width - (x + width) });
      setHeaderMenuOpen(true);
    });
  };

  const closeSearch = () => {
    setSearchOpen(false);
    setSearchQuery('');
  };

  const toggleReaction = (message: ChannelMessageDTO, emoji: string, on: boolean) => {
    setReaction.mutate({ messageId: message.id, emoji, on });
  };

  const menuMessage = menuFor?.message ?? null;
  const menuActions = menuMessage
    ? menuMessage.deletedForAll
      ? // A "this message was deleted" tombstone: the only thing left to do is remove it from my own view.
        buildMessageActions({ onReply: () => undefined, onForward: () => undefined, onCopy: () => undefined, onDelete: () => selection.start('delete', menuMessage) }).filter((a) => a.key === 'delete')
      : buildMessageActions({
          onReply: () => setReplyTarget(menuMessage),
          onForward: () => selection.start('forward', menuMessage),
          starred: isStarred(menuMessage.id),
          onToggleStar: () => toggleStar(menuMessage.id, isStarred(menuMessage.id)),
          onCopy: () => void copyMessageWithFeedback(menuMessage.body, menuMessage.deletedForAll),
          onDownload: mediaItemsOf(menuMessage).length > 0 ? () => mediaItemsOf(menuMessage).forEach((item) => downloadFile(item, urlFor(item.id))) : undefined,
          onSeenBy: menuMessage.senderId === me?.id ? () => setSeenByFor(menuMessage) : undefined,
          canPin: canManage,
          isPinned: menuMessage.pinned,
          onTogglePin: () => setPin.mutate({ messageId: menuMessage.id, on: !menuMessage.pinned }),
          onDelete: () => selection.start('delete', menuMessage),
        })
    : [];

  return (
    <ChatKeyboardAvoider style={[styles.flex, { paddingTop: insets.top }]} iosKeyboardVerticalOffset={insets.top}>
      {selectionMode ? (
        <SelectionToolbar
          purpose={selection.purpose ?? 'select'}
          count={selection.count}
          busy={selectionActions.busy}
          onCancel={cancelSelection}
          onForward={selectionActions.openForward}
          onDelete={selectionActions.requestDelete}
        />
      ) : (
        <View style={styles.header}>
          <Pressable onPress={() => navigation.goBack()} hitSlop={8}>
            <ArrowLeft size={22} color={colors.fg} />
          </Pressable>
          {/* The name opens Channel Info; the chevron says it is tappable. */}
          <Pressable
            onPress={() => navigation.navigate('ChannelDetail', { channelId, channelName })}
            style={styles.titleButton}
            hitSlop={{ top: 8, bottom: 8 }}
            accessibilityRole="button"
            accessibilityLabel={`${channelName}, channel info`}
            accessibilityHint="Opens channel information"
          >
            <Text style={styles.channelTitle} numberOfLines={1}>
              # {channelName}
            </Text>
            <ChevronRight size={16} color={colors.muted} />
          </Pressable>
          <View style={styles.headerActions}>
            {/* In-app channel call: joins the call already running here, or starts one. */}
            <Pressable onPress={() => void startChannelCall(channelId, channelName, 'audio')} hitSlop={8} style={styles.headerIcon} accessibilityLabel="Start voice call">
              <Phone size={20} color={colors.fg} />
            </Pressable>
            <Pressable onPress={() => void startChannelCall(channelId, channelName, 'video')} hitSlop={8} style={styles.headerIcon} accessibilityLabel="Start video call">
              <Video size={20} color={colors.fg} />
            </Pressable>
            <Pressable onPress={() => navigation.navigate('ChannelDetail', { channelId, channelName })} hitSlop={8} style={styles.headerIcon}>
              <Info size={20} color={colors.fg} />
            </Pressable>
            <Pressable ref={moreButtonRef} onPress={openHeaderMenu} hitSlop={8} style={styles.headerIcon}>
              <MoreVertical size={20} color={colors.fg} />
            </Pressable>
          </View>
        </View>
      )}

      {searchOpen ? (
        <View style={styles.searchWrap}>
          <View style={styles.searchInput}>
            <SearchInput value={searchQuery} onChangeText={setSearchQuery} placeholder="Search in this channel..." />
          </View>
          <Pressable onPress={closeSearch} hitSlop={8}>
            <X size={20} color={colors.muted} />
          </Pressable>
        </View>
      ) : null}

      {isLoading ? (
        <LoadingState label="Loading messages..." />
      ) : isError && messages.length === 0 ? (
        <ErrorState title="Unable to load messages" error={error} onRetry={() => void refetch()} />
      ) : (
        <FlatList<ChannelMessageDTO>
          ref={listRef}
          data={listData}
          onScrollToIndexFailed={onScrollToIndexFailed}
          keyExtractor={(m) => m.id}
          inverted
          // With the keyboard open, a long press on a message must reach the message (the popup closes the keyboard
          // itself); the default would swallow that first touch just to dismiss the keyboard.
          keyboardShouldPersistTaps="handled"
          onViewableItemsChanged={channelRead.onViewableItemsChanged}
          viewabilityConfig={channelRead.viewabilityConfig}
          contentContainerStyle={styles.messages}
          onEndReached={() => hasNextPage && !isFetchingNextPage && void fetchNextPage()}
          onEndReachedThreshold={0.4}
          ListFooterComponent={isFetchingNextPage ? <ActivityIndicator color={colors.accent} /> : undefined}
          renderItem={({ item }) => (
            <MessageRow
              message={item}
              mine={item.senderId === me?.id}
              time={formatTime(item.createdAt)}
              urlFor={urlFor}
              isResolved={isResolved}
              senderName={item.senderDisplayName || item.senderUsername}
              reactions={reactionsFor(item.id)}
              onToggleReaction={(emoji, on) => toggleReaction(item, emoji, on)}
              reactionsDisabled={setReaction.isPending}
              selectionMode={selectionMode}
              selected={selection.isSelected(item.id)}
              onToggleSelected={() => selection.toggle(item)}
              selectable={selection.canSelect(item)}
              onLongPress={(anchor) => {
                if (isUnsentMessageId(item.id)) return; // not sent yet: nothing to react to / reply to
                setMenuFor({ message: item, anchor: anchor ?? null });
              }}
              onSwipeReply={() => setReplyTarget(item)}
              starred={isStarred(item.id)}
              highlighted={item.id === highlightId}
              receipt={item.senderId === me?.id && !item.deletedForAll ? receiptView(item.id, seenCounts) : undefined}
              onOpenSeenBy={item.senderId === me?.id && !isUnsentMessageId(item.id) ? () => setSeenByFor(item) : undefined}
            />
          )}
        />
      )}

      <ComposerDock hidden={selectionMode}>
        {replyTarget ? (
          <View style={styles.replyBanner}>
            <View style={styles.replyBannerText}>
              <Text style={styles.replyBannerLabel}>
                Replying to {replyTarget.senderId === me?.id ? 'yourself' : replyTarget.senderDisplayName || replyTarget.senderUsername}
              </Text>
              <Text style={styles.replyBannerBody} numberOfLines={1}>
                {readablePrefix(replyTarget.body)}
              </Text>
            </View>
            <Pressable onPress={() => setReplyTarget(null)} hitSlop={8}>
              <X size={18} color={colors.muted} />
            </Pressable>
          </View>
        ) : null}

        <PendingAttachmentTray
          pending={attachments.pending}
          phase={attachments.phase}
          error={attachments.error}
          onRemove={attachments.remove}
          onCancelUploads={attachments.cancelUploads}
          justRemoved={attachments.justRemoved}
          onUndo={attachments.undoRemove}
        />

        <Composer
          value={draft}
          onChangeText={setDraft}
          onSend={() => void onSend()}
          sending={send.isPending || attachments.submitting}
          hasAttachments={attachments.hasPending}
          attachBusy={attachments.submitting}
          attachAvailable
          onAttach={() => void attachments.pickFiles()}
          onAttachMedia={() => void attachments.pickMedia()}
        />
      </ComposerDock>

      <ChatHeaderMenu
        visible={headerMenuOpen}
        anchor={headerMenuAnchor}
        onClose={() => setHeaderMenuOpen(false)}
        onViewProfile={() => navigation.navigate('ChannelDetail', { channelId, channelName })}
        onSearch={() => setSearchOpen(true)}
        onMediaLinksDocs={() => setMediaLinksOpen(true)}
        onSelectMessages={() => selection.start('select')}
        onMuteNotifications={() => toggleMute(channelId)}
        onMore={() => setRowMenuOpen(true)}
        muted={isMuted(channelId)}
      />

      <ChannelRowMenu
        visible={rowMenuOpen}
        onClose={() => setRowMenuOpen(false)}
        channelId={channelId}
        onLeft={() => navigation.goBack()}
      />

      <ChatMediaLinksModal
        visible={mediaLinksOpen}
        onClose={() => setMediaLinksOpen(false)}
        files={mediaFiles}
        links={chatLinks}
        urlFor={urlFor}
      />

      <MessageContextMenu
        visible={Boolean(menuFor)}
        anchor={menuFor ? menuFor.anchor ?? fallbackAnchor() : null}
        mine={menuFor?.message.senderId === me?.id}
        showReactions={!menuFor?.message.deletedForAll}
        renderMessage={() =>
          menuFor ? (
            <MessageBubble
              message={menuFor.message}
              mine={menuFor.message.senderId === me?.id}
              time={formatTime(menuFor.message.createdAt)}
              urlFor={urlFor}
              isResolved={isResolved}
              senderName={menuFor.message.senderDisplayName || menuFor.message.senderUsername}
              starred={isStarred(menuFor.message.id)}
            />
          ) : null
        }
        activeEmojis={menuFor ? reactionsFor(menuFor.message.id).filter((r) => r.mine).map((r) => r.emoji) : []}
        onReact={(emoji) => {
          if (!menuFor) return;
          const already = reactionsFor(menuFor.message.id).some((r) => r.emoji === emoji && r.mine);
          toggleReaction(menuFor.message, emoji, !already);
        }}
        onOpenPicker={() => setEmojiPickerFor(menuFor?.message ?? null)}
        actions={menuActions}
        onClose={() => setMenuFor(null)}
      />

      <EmojiPickerModal
        visible={Boolean(emojiPickerFor)}
        onClose={() => setEmojiPickerFor(null)}
        onSelect={(emoji) => {
          if (!emojiPickerFor) return;
          const already = reactionsFor(emojiPickerFor.id).some((r) => r.emoji === emoji && r.mine);
          toggleReaction(emojiPickerFor, emoji, !already);
        }}
      />

      <ChannelSeenBySheet
        visible={Boolean(seenByFor)}
        onClose={() => setSeenByFor(null)}
        channelId={channelId}
        channelName={channelName}
        message={seenByFor ? { id: seenByFor.id, body: seenByFor.body } : null}
      />

      <ForwardMessageSheet
        visible={selectionActions.forwardOpen}
        onClose={selectionActions.closeForward}
        onForward={selectionActions.confirmForward}
        preview={selectionActions.forwardPreview}
      />
    </ChatKeyboardAvoider>
  );
}

function createStyles(colors: ThemeColors) {
  return StyleSheet.create({
    flex: { flex: 1, backgroundColor: colors.bg },
    header: {
      flexDirection: 'row',
      alignItems: 'center',
      justifyContent: 'space-between',
      gap: spacing.sm,
      paddingHorizontal: spacing.lg,
      paddingVertical: spacing.md,
      borderBottomWidth: 1,
      borderBottomColor: colors.border,
      backgroundColor: colors.surface,
    },
    headerTitle: { flex: 1, fontSize: 15, fontWeight: '700', color: colors.fg, textAlign: 'center' },
    titleButton: { flex: 1, flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: 2 },
    channelTitle: { flexShrink: 1, fontSize: 15, fontWeight: '700', color: colors.fg },
    headerActions: { flexDirection: 'row', alignItems: 'center', gap: spacing.sm },
    headerIcon: { padding: 2 },
    selectionCount: { textAlign: 'left' },
    searchWrap: {
      flexDirection: 'row',
      alignItems: 'center',
      gap: spacing.sm,
      paddingHorizontal: spacing.lg,
      paddingVertical: spacing.sm,
      backgroundColor: colors.surface,
      borderBottomWidth: 1,
      borderBottomColor: colors.border,
    },
    searchInput: { flex: 1 },
    spinner: { marginTop: spacing['2xl'] },
    messages: { paddingVertical: spacing.md },
    replyBanner: {
      flexDirection: 'row',
      alignItems: 'center',
      gap: spacing.sm,
      paddingHorizontal: spacing.lg,
      paddingVertical: spacing.sm,
      backgroundColor: colors.surface2,
      borderTopWidth: 1,
      borderTopColor: colors.border,
    },
    replyBannerText: { flex: 1, gap: 1, borderLeftWidth: 2, borderLeftColor: colors.accent, paddingLeft: spacing.sm },
    replyBannerLabel: { fontSize: 12, fontWeight: '700', color: colors.accent },
    replyBannerBody: { fontSize: 13, color: colors.muted },
  });
}
