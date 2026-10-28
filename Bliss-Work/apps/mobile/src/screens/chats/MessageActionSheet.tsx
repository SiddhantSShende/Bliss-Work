import { Copy, CornerUpLeft, Download, Eye, Forward, Pin, PinOff, Star, StarOff, Trash2, type LucideIcon } from 'lucide-react-native';

/**
 * The long-press menu's content, as pure data (the popup that shows it is components/MessageContextMenu).
 *
 * The reaction bar — the emoji a long press offers above the message, then "+" for the full picker.
 */
export const QUICK_REACTIONS = ['👍', '❤️', '😂', '😮', '😢', '🙏'];

export interface MessageAction {
  key: string;
  label: string;
  icon: LucideIcon;
  danger?: boolean;
  onPress: () => void;
}

export interface MessageActionInputs {
  onReply: () => void;
  /** Starts a multi-message FORWARD selection with this message ticked. */
  onForward: () => void;
  /** Whether the caller has starred this message — flips the label to "Unstar". */
  starred?: boolean;
  /** Star / Unstar (a personal bookmark). Omit for a message that cannot be starred (e.g. not sent yet). */
  onToggleStar?: () => void;
  /** Copy the message text — or, for a photo/file, say clearly that it cannot be copied. */
  onCopy: () => void;
  /** Present only for a message carrying images or files: saves them to Downloads. */
  onDownload?: () => void;
  /** Channel only, on the signed-in user's own sent message: who has seen it and who has not yet. */
  onSeenBy?: () => void;
  /** Channel moderators only. */
  canPin?: boolean;
  isPinned?: boolean;
  onTogglePin?: () => void;
  /** Starts a multi-message DELETE selection with this message ticked. */
  onDelete: () => void;
}

/**
 * The actions, in this order: Reply · Forward · Star/Unstar · Copy · Delete — the product's required sequence.
 * A few existing, situational actions keep their place between Copy and Delete: Download (a photo or file),
 * Seen by (my own channel message) and Pin (channel moderators). Cancel is the popup's own last row.
 * Pure and exported so the order is pinned by a test.
 */
export function buildMessageActions(p: MessageActionInputs): MessageAction[] {
  const actions: MessageAction[] = [
    { key: 'reply', label: 'Reply', icon: CornerUpLeft, onPress: p.onReply },
    { key: 'forward', label: 'Forward', icon: Forward, onPress: p.onForward },
  ];
  if (p.onToggleStar) {
    actions.push({ key: 'star', label: p.starred ? 'Unstar' : 'Star', icon: p.starred ? StarOff : Star, onPress: p.onToggleStar });
  }
  actions.push({ key: 'copy', label: 'Copy', icon: Copy, onPress: p.onCopy });
  if (p.onDownload) actions.push({ key: 'download', label: 'Download', icon: Download, onPress: p.onDownload });
  if (p.onSeenBy) actions.push({ key: 'seenBy', label: 'Seen by', icon: Eye, onPress: p.onSeenBy });
  if (p.canPin && p.onTogglePin) {
    actions.push({ key: 'pin', label: p.isPinned ? 'Unpin' : 'Pin', icon: p.isPinned ? PinOff : Pin, onPress: p.onTogglePin });
  }
  actions.push({ key: 'delete', label: 'Delete', icon: Trash2, danger: true, onPress: p.onDelete });
  return actions;
}
