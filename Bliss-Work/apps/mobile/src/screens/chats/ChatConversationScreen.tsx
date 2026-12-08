import { useCallback, useMemo, useRef, useState } from 'react';
import { useJumpToMessage } from '../../hooks/useJumpToMessage';
import { useFocusEffect } from '@react-navigation/native';
import { ArrowLeft, MoreVertical, Phone, X } from 'lucide-react-native';
import {
  ActivityIndicator,
  Dimensions,
  FlatList,
  Pressable,
  StyleSheet,
  Text,
  View,
} from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import type { NativeStackScreenProps } from '@react-navigation/native-stack';
import type { BottomTabNavigationProp } from '@react-navigation/bottom-tabs';
import type { MessageDTO } from '@taskboard/shared';
import { useSession } from '@taskboard/app/store/session';
import { copyMessageWithFeedback } from '../../lib/copyMessage';
import { starredPreview } from '../../lib/starredMessages';
import type { Rect } from '../../lib/messageMenuLayout';
import { attachmentIdsOf, parseChatEnvelope, readablePrefix, type MediaItem } from '@taskboard/app/chatEnvelope';
import { useAttachmentLinks } from '@taskboard/app/lib/useAttachmentLinks';
import { useConversations } from '../../hooks/useConversations';
import { useMessages } from '../../hooks/useMessages';
import { useMessageSelection } from '../../hooks/useMessageSelection';
import { useSelectionActions } from '../../hooks/useSelectionActions';
import { ErrorState, LoadingState } from '../../components/QueryState';
import { useReactions, useSetReaction } from '../../hooks/useReactions';
import { useSendMessage } from '../../hooks/useSendMessage';
import { useChatAttachments } from '../../hooks/useChatAttachments';
import { ComposerDock } from '../../components/ComposerDock';
import { PendingAttachmentTray } from '../../components/PendingAttachmentTray';
import { useAttachmentDownload } from '../../hooks/useAttachmentDownload';
import { usePresence } from '../../hooks/usePresence';
import { useMutedConversations } from '../../hooks/useMutedConversations';
import { isUnsentMessageId, useStarredIds, useToggleStar } from '../../hooks/useStarredMessages';
import { useSendCallLink } from '../../hooks/useMeetings';
import { useCalls } from '../../calls/CallProvider';
import { clearThreadFocused, setThreadFocused } from '../../calls/messageNotifications';
import { protectThread } from '../../security/screenSecurity';
import { Avatar } from '../../components/Avatar';
import { EmojiPickerModal } from '../../components/EmojiPickerModal';
import { MessageRow } from '../../components/MessageRow';
import { MessageBubble } from '../../components/MessageBubble';
import { MessageContextMenu } from '../../components/MessageContextMenu';
import { SelectionToolbar } from '../../components/SelectionToolbar';
import { ChatKeyboardAvoider } from '../../components/ChatKeyboardAvoider';
import { Composer } from '../../components/Composer';
import { SearchInput } from '../../components/SearchInput';
import { spacing, type ThemeColors } from '../../constants/theme';
import type { AppTabParamList, ChatsStackParamList } from '../../navigation/types';
import { useThemeColors } from '../../theme/ThemeProvider';
import { ChatRowMenu } from './ChatRowMenu';
import { CallOptionsMenu } from './CallOptionsMenu';
import { ChatHeaderMenu, type ChatHeaderMenuAnchor } from './ChatHeaderMenu';
import { ForwardMessageSheet } from './ForwardMessageSheet';
import { LocationShareSheet } from './LocationShareSheet';
import { buildMessageActions } from './MessageActionSheet';
import { PeerProfileModal } from './PeerProfileModal';
import { ChatMediaLinksModal } from './ChatMediaLinksModal';

type Props = NativeStackScreenProps<ChatsStackParamList, 'ChatConversation'>;

/** Where the popup goes when the pressed message could not be measured: the middle of the screen. */
const fallbackAnchor = (): Rect => {
  const { width, height } = Dimensions.get('window');
  return { x: 0, y: height / 2 - 30, width, height: 60 };
};

const URL_PATTERN = /https?:\/\/[^\s]+/gi;

function formatTime(iso: string): string {
  return new Date(iso).toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' });
}

export function ChatConversationScreen({ route, navigation }: Props) {
  const colors = useThemeColors();
  const styles = useMemo(() => createStyles(colors), [colors]);
  const { conversationId, peerId, peerName, focusMessageId } = route.params;
  const insets = useSafeAreaInsets();
  const { startDirectCall } = useCalls();
  const me = useSession((s) => s.user);
  const online = usePresence([peerId]);
  // While this exact conversation is on screen, a new message in it should
  // not also raise an OS notification for what the user is already reading.
  useFocusEffect(
    useCallback(() => {
      const ref = { kind: 'chat' as const, id: conversationId };
      setThreadFocused(ref);
      // Screenshots of this conversation are blocked (and reported) while it is on screen.
      const release = protectThread({ kind: 'chat', conversationId, peerId });
      return () => {
        clearThreadFocused(ref);
        release();
      };
    }, [conversationId, peerId]),
  );
  // Looked up from the already-cached Chats list rather than carried as a
  // route param — this screen is also reachable from a brand-new
  // conversation (NewChatScreen) that isn't in that list yet, in which case
  // "not blocked" is the correct default (a conversation that didn't exist a
  // moment ago cannot already be blocked).
  const { data: conversations } = useConversations();
  const blockedByMe = conversations?.find((c) => c.id === conversationId)?.blockedByMe ?? false;
  const { messages, isLoading, isError, error, refetch, hasNextPage, fetchNextPage, isFetchingNextPage, data } = useMessages(conversationId);
  const reactionsFor = useReactions(conversationId, (data?.pageParams as (number | undefined)[] | undefined) ?? [undefined]);
  const setReaction = useSetReaction(conversationId);
  const send = useSendMessage(conversationId);
  const sendCallLink = useSendCallLink();
  const { isMuted, toggle: toggleMute } = useMutedConversations();
  const starScope = useMemo(() => ({ kind: 'chat' as const, id: conversationId }), [conversationId]);
  const { isStarred } = useStarredIds(starScope);
  const { toggle: toggleStar } = useToggleStar(starScope);
  const [draft, setDraft] = useState('');

  // "..." → ChatHeaderMenu (the floating dropdown), which either opens one of
  // the sheets/modes below or, for "More", hands off to the existing
  // ChatRowMenu (Ignore/Clear chat/Block — unchanged, still `menuOpen`).
  const moreButtonRef = useRef<any>(null);
  const [menuOpen, setMenuOpen] = useState(false);
  const [headerMenuOpen, setHeaderMenuOpen] = useState(false);
  const [headerMenuAnchor, setHeaderMenuAnchor] = useState<ChatHeaderMenuAnchor | null>(null);
  const [callMenuOpen, setCallMenuOpen] = useState(false);
  const [profileOpen, setProfileOpen] = useState(false);
  const [mediaLinksOpen, setMediaLinksOpen] = useState(false);
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState('');
  // Long press → the reaction bar + action menu, anchored to the pressed message; Forward/Delete from it start a
  // multi-message selection with that message ticked.
  const [menuFor, setMenuFor] = useState<{ message: MessageDTO; anchor: Rect | null } | null>(null);
  const selection = useMessageSelection(conversationId, messages);
  const selectionMode = selection.active;
  const { cancel: cancelSelection } = selection;
  const selectionScope = useMemo(() => ({ kind: 'chat' as const, id: conversationId }), [conversationId]);
  const describeMessage = useCallback((m: MessageDTO) => `${m.senderId === me?.id ? 'You' : peerName}: ${starredPreview(m.body)}`, [me?.id, peerName]);
  const selectionActions = useSelectionActions({ scope: selectionScope, selection, meId: me?.id, describe: describeMessage });
  // Leaving the screen drops the selection and any open menu: nothing stale survives.
  useFocusEffect(
    useCallback(
      () => () => {
        cancelSelection();
        setMenuFor(null);
      },
      [cancelSelection],
    ),
  );
  const [emojiPickerFor, setEmojiPickerFor] = useState<MessageDTO | null>(null);
  const [replyTarget, setReplyTarget] = useState<MessageDTO | null>(null);

  // Batched once for the whole loaded page rather than per-bubble — see
  // useAttachmentLinks' own doc for why minting per-message would multiply
  // the request count for no benefit.
  const attachmentIds = useMemo(
    () => [...new Set(messages.flatMap((m) => attachmentIdsOf(parseChatEnvelope(m.body))))],
    [messages],
  );
  const { urlFor, isResolved } = useAttachmentLinks(attachmentIds);

  // "Media, Links & Docs" and Search both work over what's already loaded —
  // the same "searches what the reader has" honesty as web's ChatSearchBar
  // (docs/TECHNICAL_AUDIT_AND_REMEDIATION.md §9: encrypted bodies rule out a real server-side
  // search), not a second fetch.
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
      if (parseChatEnvelope(m.body)) continue; // structured envelopes carry no user-typed links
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
  const listRef = useRef<FlatList<MessageDTO>>(null);
  // "Go to the original message" (Star History): see hooks/useJumpToMessage.
  const { highlightId, onScrollToIndexFailed } = useJumpToMessage<MessageDTO>({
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
    notFoundMessage: 'That message is no longer in this chat.',
  });

  const sendBody = (body: string) => send.mutateAsync(body);
  const attachments = useChatAttachments(
    conversationId,
    (body, replyToId) => send.mutateAsync(replyToId ? { body, replyToId } : body),
    'conversation',
  );
  const [locationOpen, setLocationOpen] = useState(false);
  const downloadFile = useAttachmentDownload();
  /** The images/files a message carries, for the menu's Download. */
  const mediaItemsOf = (m: MessageDTO | null): MediaItem[] => {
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

  // In-app 1:1 call over the same ring protocol web/desktop use — the app's
  // own call screen, never a browser.
  const startCall = (media: 'audio' | 'video') => startDirectCall(peerId, peerName, media);

  // Mints a fresh meeting + join link and posts it as a message, rather than
  // starting a call the sender immediately leaves — same shape as web's
  // "send call link" in DMView.tsx.
  const sendCallLinkMessage = async () => {
    try {
      const link = await sendCallLink.mutateAsync({ peerId, peerName });
      await send.mutateAsync(`Join my call: ${link}`);
    } catch {
      // Failure is already surfaced by useSendCallLink's own Alert.
    }
  };

  const openScheduleCall = () => {
    navigation
      .getParent<BottomTabNavigationProp<AppTabParamList>>()
      ?.navigate('Meetings', { screen: 'ScheduleMeeting', params: { inviteeId: peerId, inviteeName: peerName } });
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

  const toggleReaction = (message: MessageDTO, emoji: string, on: boolean) => {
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
          <Avatar name={peerName} size={34} online={online.has(peerId)} />
          <View style={styles.headerText}>
            <Text style={styles.headerName} numberOfLines={1}>
              {peerName}
            </Text>
            <Text style={styles.headerStatus}>{online.has(peerId) ? 'Online' : 'Offline'}</Text>
          </View>
          <Pressable onPress={() => setCallMenuOpen((v) => !v)} hitSlop={8} style={styles.headerIcon}>
            <Phone size={20} color={colors.accent} />
          </Pressable>
          <Pressable ref={moreButtonRef} onPress={openHeaderMenu} hitSlop={8} style={styles.headerIcon}>
            <MoreVertical size={20} color={colors.fg} />
          </Pressable>
        </View>
      )}

      {searchOpen ? (
        <View style={styles.searchWrap}>
          <View style={styles.searchInput}>
            <SearchInput value={searchQuery} onChangeText={setSearchQuery} placeholder="Search in this chat..." />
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
        <FlatList<MessageDTO>
          ref={listRef}
          data={listData}
          onScrollToIndexFailed={onScrollToIndexFailed}
          keyExtractor={(m) => m.id}
          inverted
          // With the keyboard open, a long press on a message must reach the message (the popup closes the keyboard
          // itself); the default would swallow that first touch just to dismiss the keyboard.
          keyboardShouldPersistTaps="handled"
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
            />
          )}
        />
      )}

      <ComposerDock hidden={selectionMode}>
        {replyTarget ? (
          <View style={styles.replyBanner}>
            <View style={styles.replyBannerText}>
              <Text style={styles.replyBannerLabel}>
                Replying to {replyTarget.senderId === me?.id ? 'yourself' : peerName}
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
          onShareLocation={() => setLocationOpen(true)}
        />
      </ComposerDock>

      <ChatRowMenu
        visible={menuOpen}
        onClose={() => setMenuOpen(false)}
        conversationId={conversationId}
        peerId={peerId}
        blockedByMe={blockedByMe}
      />

      <CallOptionsMenu
        visible={callMenuOpen}
        onClose={() => setCallMenuOpen(false)}
        onVoiceCall={() => startCall('audio')}
        onVideoCall={() => startCall('video')}
        onSendCallLink={() => void sendCallLinkMessage()}
        onScheduleCall={openScheduleCall}
      />

      <ChatHeaderMenu
        visible={headerMenuOpen}
        anchor={headerMenuAnchor}
        onClose={() => setHeaderMenuOpen(false)}
        onViewProfile={() => setProfileOpen(true)}
        onSearch={() => setSearchOpen(true)}
        onMediaLinksDocs={() => setMediaLinksOpen(true)}
        onSelectMessages={() => selection.start('select')}
        onMuteNotifications={() => toggleMute(conversationId)}
        onMore={() => setMenuOpen(true)}
        muted={isMuted(conversationId)}
      />

      <PeerProfileModal
        visible={profileOpen}
        onClose={() => setProfileOpen(false)}
        peerName={peerName}
        online={online.has(peerId)}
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

      <LocationShareSheet visible={locationOpen} onClose={() => setLocationOpen(false)} sendBody={sendBody} />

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
      gap: spacing.sm,
      paddingHorizontal: spacing.lg,
      paddingVertical: spacing.sm,
      borderBottomWidth: 1,
      borderBottomColor: colors.border,
      backgroundColor: colors.surface,
    },
    headerText: { flex: 1 },
    headerName: { fontSize: 15, fontWeight: '700', color: colors.fg },
    headerStatus: { fontSize: 11, color: colors.muted },
    headerIcon: { padding: 2 },
    selectionCount: { flex: 1 },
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
