import { useMemo, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { useTranslation } from "react-i18next";
import { Bell, BellOff, MessageSquarePlus, MoreVertical, Phone, Pin, Plus, Search, StickyNote, Trash2 } from "lucide-react";
import { Avatar, EmptyState } from "@taskboard/ui";
import type { ConversationDTO } from "@taskboard/shared";
import { useRuntime } from "../lib/runtime";
import { qk } from "../lib/queryBridge";
import { displayNameOf, useUserLabels } from "../lib/userLabel";
import { ListHeader, rowClass, relTime } from "../features/ListPane";
import { GroupCallDialog } from "../features/GroupCallDialog";
import { NewChatDialog } from "../features/NewChatDialog";
import { usePresence } from "../lib/usePresence";
import { toggleConversationPref, useConversationPrefs } from "../lib/conversationPrefs";
import { usePopupDismiss } from "../lib/usePopupDismiss";
import { useMenuKeyboard } from "../lib/useMenuKeyboard";
import { useSelectedChat } from "../lib/selectedChat";
import { useOpenSelfChat } from "../lib/useSelfChat";
import { listPreview, readablePrefix, withSenderLabel } from "../lib/chatEnvelope";
import { ConfirmDialog } from "../features/ConfirmDialog";
import { useSession } from "../store/session";
import { AnchoredPopover } from "../features/AnchoredPopover";

function ChatListMenu({
  muted,
  pinned,
  onToggleMute,
  onTogglePin,
  onDelete,
}: {
  muted: boolean;
  pinned: boolean;
  onToggleMute: () => void;
  onTogglePin: () => void;
  onDelete: () => void;
}) {
  const { t } = useTranslation("chatList");
  const [open, setOpen] = useState(false);
  const close = () => setOpen(false);
  const panelRef = useRef<HTMLDivElement>(null);
  const wrap = usePopupDismiss<HTMLDivElement>(open, close, [panelRef]);
  useMenuKeyboard(open, panelRef, close);
  const pick = (run: () => void) => (event: React.MouseEvent) => {
    event.preventDefault();
    event.stopPropagation();
    close();
    run();
  };

  return (
    <div ref={wrap} className="relative shrink-0" onClick={(event) => event.stopPropagation()}>
      <button
        type="button"
        title={t("chatsList.menu.optionsLabel")}
        aria-label={t("chatsList.menu.optionsLabel")}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={(event) => {
          event.preventDefault();
          setOpen((value) => !value);
        }}
        className="flex items-center rounded-lg px-1.5 py-1 text-muted transition-colors hover:bg-surface-2 hover:text-fg"
      >
        <MoreVertical size={16} />
      </button>
      {open && (
        // The click-away backdrop this used to carry covered the whole app at
        // z-[999], so opening one row's menu made every other row — and the
        // chat list itself — unclickable until you had spent a click closing
        // it. usePopupDismiss closes on an outside click without a layer in the
        // way, and closes any other popup that was open.
        <AnchoredPopover
          anchor={wrap}
          panelRef={panelRef}
          gap={6}
          role="menu"
          aria-label={t("chatsList.menu.optionsLabel")}
          className="w-52 overflow-y-auto rounded-xl border border-border bg-surface p-1 shadow-card"
        >
          <ChatListMenuItem icon={<Pin size={15} />} label={pinned ? t("chatsList.menu.unpin") : t("chatsList.menu.pin")} onClick={pick(onTogglePin)} />
          <ChatListMenuItem
            icon={<Trash2 size={15} />}
            label={t("chatsList.menu.delete")}
            onClick={pick(onDelete)}
            danger
          />
          <ChatListMenuItem
            icon={muted ? <Bell size={15} /> : <BellOff size={15} />}
            label={muted ? t("common.unmuteNotifications") : t("common.muteNotifications")}
            onClick={pick(onToggleMute)}
          />
        </AnchoredPopover>
      )}
    </div>
  );
}

function ChatListMenuItem({
  icon,
  label,
  onClick,
  danger = false,
}: {
  icon: React.ReactNode;
  label: string;
  onClick: (event: React.MouseEvent) => void;
  danger?: boolean;
}) {
  return (
    <button
      type="button"
      role="menuitem"
      onClick={onClick}
      className={`flex w-full items-center gap-2.5 rounded-lg px-3 py-2 text-sm transition-colors ${
        danger ? "text-danger hover:bg-danger/10" : "text-fg hover:bg-surface-2"
      }`}
    >
      <span className={danger ? "" : "text-muted"}>{icon}</span>
      <span className="font-medium">{label}</span>
    </button>
  );
}

export function ChatsList() {
  const { t } = useTranslation("chatList");
  const { api } = useRuntime();
  const qc = useQueryClient();
  const me = useSession((s) => s.user)!;
  const { selectedId, openChat, closeChat } = useSelectedChat();
  const [newOpen, setNewOpen] = useState(false);
  const [groupCallOpen, setGroupCallOpen] = useState(false);
  const [search, setSearch] = useState("");
  const [filter, setFilter] = useState<"all" | "unread" | "mentions">("all");
  const [deleteTarget, setDeleteTarget] = useState<ConversationDTO | null>(null);
  const { data: conversations = [] } = useQuery({ queryKey: qk.conversations, queryFn: () => api.conversations() });
  // Notes to Self is a real `conversations` row (peerId === the caller) once
  // opened, but it gets its OWN pinned row below rather than appearing twice
  // — see that row's own comment. Everything that lists or sums ordinary
  // chats below reads `otherConversations`, never the raw `conversations`.
  const selfConversation = conversations.find((c: ConversationDTO) => c.peerId === me.id);
  const otherConversations = useMemo(
    () => conversations.filter((c: ConversationDTO) => c.peerId !== me.id),
    [conversations, me.id],
  );
  const selfChat = useOpenSelfChat();
  // Mute and "add shortcut", set from a chat's own overflow menu, are read back
  // here — this list is the only place either one is observable. Both are
  // device-local; see lib/conversationPrefs.
  const prefs = useConversationPrefs();
  // Presence for the peers on screen, not for the whole organisation — see
  // lib/usePresence. This list is bounded by how many chats a person has.
  const onlineSet = usePresence(otherConversations.map((c: ConversationDTO) => c.peerId));
  // Peer avatars resolved live rather than trusted from the conversation row —
  // see displayNameOf's docstring on why the embedded copy can lag a change.
  const { avatarUrlOf } = useUserLabels(otherConversations.map((c: ConversationDTO) => c.peerId));

  // Same two calls DMView's own "Clear Chat" makes from inside the
  // conversation: hide the history for this caller, then drop the
  // conversation off their list. There is no separate "delete" endpoint —
  // clearing and ignoring together is what deleting a 1:1 chat means here.
  const deleteChat = useMutation({
    mutationFn: (conversationId: string) =>
      api.clearConversation(conversationId).then(() => api.ignoreConversation(conversationId)),
    onSuccess: (_result, conversationId) => {
      void qc.invalidateQueries({ queryKey: qk.conversations });
      if (selectedId === conversationId) closeChat();
    },
    onError: () => toast.error(t("chatsList.deleteErrorToast")),
  });

  // Shortcuts float to the top; everything else keeps the server's order (most
  // recent first). A stable partition rather than a sort, so two pinned chats
  // stay in the order the conversation list already put them in.
  const ordered = useMemo(() => {
    const pinned = otherConversations.filter((c: ConversationDTO) => prefs.hasShortcut("chat", c.id));
    if (pinned.length === 0) return otherConversations;
    return [...pinned, ...otherConversations.filter((c: ConversationDTO) => !prefs.hasShortcut("chat", c.id))];
  }, [otherConversations, prefs]);

  const visibleChats = useMemo(() => {
    const query = search.trim().toLowerCase();
    return ordered.filter((conversation: ConversationDTO) => {
      // The readable prefix, not the raw body: an attachment's body carries its
      // envelope JSON after the prefix, which the row never shows.
      const searchableText = `${displayNameOf(conversation)} ${readablePrefix(conversation.lastMessage ?? "")}`.toLowerCase();
      const matchesSearch = !query || searchableText.includes(query);
      const matchesFilter =
        filter === "all" ||
        (filter === "unread" && conversation.unread > 0) ||
        (filter === "mentions" && (conversation.lastMessage ?? "").includes("@"));
      return matchesSearch && matchesFilter;
    });
  }, [filter, ordered, search]);

  return (
    <>
      <ListHeader
        title={t("chatsList.title")}
        action={
          <div className="flex items-center gap-1.5">
            <button
              onClick={() => setGroupCallOpen(true)}
              title={t("chatsList.groupCall")}
              aria-label={t("chatsList.groupCall")}
              className="flex h-8 w-8 items-center justify-center rounded-xl bg-surface-2 text-fg transition hover:bg-surface-2/70"
            >
              <Phone size={15} />
            </button>
            <button
              onClick={() => setNewOpen(true)}
              title={t("chatsList.newChat")}
              className="flex h-8 w-8 items-center justify-center rounded-xl bg-gradient-to-br from-brand-from via-brand-mid to-brand-to text-accent-fg shadow-soft transition hover:brightness-105"
            >
              <Plus size={16} />
            </button>
          </div>
        }
      />
      <div className="space-y-2 border-b border-border/60 px-3 py-2">
        <label className="relative block">
          <Search size={15} className="pointer-events-none absolute left-3 top-1/2 -translate-y-1/2 text-muted" />
          <input
            type="search"
            aria-label={t("chatsList.searchAriaLabel")}
            placeholder={t("chatsList.searchPlaceholder")}
            value={search}
            onChange={(event) => setSearch(event.target.value)}
            className="h-9 w-full rounded-lg border border-border-strong bg-surface-2 pl-9 pr-3 text-sm text-fg outline-none placeholder:text-muted focus:border-accent-ink"
          />
        </label>
        <div className="flex items-center" role="tablist" aria-label={t("chatsList.filtersAriaLabel")}>
          {(["all", "unread", "mentions"] as const).map((value) => (
            <button
              key={value}
              type="button"
              role="tab"
              aria-selected={filter === value}
              onClick={() => setFilter(value)}
              className={`relative flex-1 px-2 py-1.5 text-xs font-medium capitalize transition-colors ${
                filter === value
                  ? "text-accent-ink after:absolute after:inset-x-2 after:bottom-0 after:h-0.5 after:rounded-full after:bg-gradient-to-r after:from-brand-from after:to-brand-to"
                  : "text-muted hover:text-fg"
              }`}
            >
              {t(`chatsList.filters.${value}`)}
              {value === "unread" &&
                otherConversations.filter((conversation: ConversationDTO) => conversation.unread > 0).length > 0 && (
                  <span className="ml-1.5 rounded-pill bg-accent px-1.5 text-[10px] text-accent-fg">
                    {otherConversations.filter((conversation: ConversationDTO) => conversation.unread > 0).length}
                  </span>
                )}
            </button>
          ))}
        </div>
      </div>
      <div className="min-h-0 flex-1 space-y-0.5 overflow-auto p-2">
        {/* Notes to Self: a permanent fixture, not a row from `conversations` —
            it is discoverable before the caller has ever opened it (the
            underlying row may not exist yet; see store.OpenSelfChat), so it
            is rendered unconditionally here rather than being derived from
            the fetched list like every other row below. Never filtered by
            search or the unread/mentions tabs, same as any pinned fixture. */}
        <button
          type="button"
          onClick={() => selfChat.open()}
          disabled={selfChat.busy}
          aria-current={selfConversation && selectedId === selfConversation.id ? "true" : undefined}
          className={rowClass(!!selfConversation && selectedId === selfConversation.id) + " w-full"}
        >
          <span className="flex h-10 w-10 shrink-0 items-center justify-center rounded-full bg-gradient-to-br from-brand-from via-brand-mid to-brand-to text-accent-fg">
            <StickyNote size={18} />
          </span>
          <div className="min-w-0 flex-1">
            <div className="flex items-center justify-between gap-2">
              <span className="truncate font-medium text-fg">{t("chatsList.selfChat.title")}</span>
              {selfConversation && (
                <span className="shrink-0 text-[10px] text-muted">{relTime(selfConversation.lastMessageAt)}</span>
              )}
            </div>
            <span className="truncate text-sm text-muted">
              {selfConversation?.lastMessage
                ? readablePrefix(selfConversation.lastMessage)
                : t("chatsList.selfChat.subtitle")}
            </span>
          </div>
        </button>
        {otherConversations.length === 0 ? (
          <EmptyState icon={<MessageSquarePlus size={22} />} title={t("chatsList.empty.title")} hint={t("chatsList.empty.hint")} />
        ) : visibleChats.length === 0 ? (
          <EmptyState icon={<Search size={22} />} title={t("chatsList.emptySearch.title")} hint={t("chatsList.emptySearch.hint")} />
        ) : (
          visibleChats.map((c: ConversationDTO) => {
            const muted = prefs.isMuted("chat", c.id);
            const pinned = prefs.hasShortcut("chat", c.id);
            const isOwnLastMessage = c.lastMessageSenderId ? c.lastMessageSenderId === me.id : undefined;
            return (
              // No longer a NavLink: there is no per-chat URL to link to, and
              // "active" is now the selection rather than a route match.
              //
              // Shaped as MembersList shapes its rows — a div carrying the row
              // styling, one button for the row itself and the overflow menu as
              // its SIBLING. The menu is a button, and a button inside a button
              // is invalid markup that React refuses to nest; as an anchor's
              // child it merely got away with it.
              <div key={c.id} className={rowClass(selectedId === c.id)}>
                <button
                  type="button"
                  onClick={() => openChat(c.id)}
                  aria-current={selectedId === c.id ? "true" : undefined}
                  className="flex min-w-0 flex-1 items-center gap-3 text-left"
                >
                <Avatar name={displayNameOf(c)} src={avatarUrlOf(c.peerId)} online={onlineSet.has(c.peerId)} />
                <div className="min-w-0 flex-1">
                  <div className="flex items-center justify-between gap-2">
                    <span className="truncate font-medium text-fg">{displayNameOf(c)}</span>
                    <span className="flex shrink-0 items-center gap-1 text-[10px] text-muted">
                      {prefs.hasShortcut("chat", c.id) && (
                        <Pin size={11} aria-label={t("common.pinnedLabel")} className="text-accent-ink" />
                      )}
                      {muted && <BellOff size={11} aria-label={t("common.mutedLabel")} />}
                      {relTime(c.lastMessageAt)}
                    </span>
                  </div>
                  <div className="flex items-center justify-between gap-2">
                    <span className="truncate text-sm text-muted">
                      {c.cleared
                        ? ""
                        : c.lastMessage
                          ? withSenderLabel(
                              listPreview(c.lastMessage, isOwnLastMessage),
                              isOwnLastMessage ? t("chatsList.you") : undefined,
                            )
                          : t("chatsList.startChatting")}
                    </span>
                    {c.unread > 0 && (
                      // A muted chat still says how much is waiting; it just
                      // stops asking for attention while it does. That is the
                      // whole of what muting can mean here — nothing else in
                      // the app raises a notification for a message.
                      <span
                        className={`shrink-0 rounded-pill px-1.5 text-[11px] font-semibold ${
                          muted ? "bg-surface-2 text-muted" : "bg-accent text-accent-fg"
                        }`}
                      >
                        {c.unread}
                      </span>
                    )}
                  </div>
                </div>
                </button>
                <ChatListMenu
                  muted={muted}
                  pinned={pinned}
                  onToggleMute={() => toggleConversationPref("muted", "chat", c.id)}
                  onTogglePin={() => toggleConversationPref("shortcut", "chat", c.id)}
                  onDelete={() => setDeleteTarget(c)}
                />
              </div>
            );
          })
        )}
      </div>
      <NewChatDialog open={newOpen} onClose={() => setNewOpen(false)} />
      <GroupCallDialog open={groupCallOpen} onClose={() => setGroupCallOpen(false)} />
      <ConfirmDialog
        open={!!deleteTarget}
        onClose={() => setDeleteTarget(null)}
        title={t("chatsList.deleteDialog.title")}
        message={t("chatsList.deleteDialog.message")}
        confirmLabel={t("chatsList.deleteDialog.confirmLabel")}
        danger
        busy={deleteChat.isPending}
        onConfirm={() => {
          if (!deleteTarget) return;
          deleteChat.mutate(deleteTarget.id, { onSuccess: () => setDeleteTarget(null) });
        }}
      />
    </>
  );
}
