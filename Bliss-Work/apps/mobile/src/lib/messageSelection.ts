import { isUnsentMessageId } from './starredMessages';

/**
 * The rules behind multi-message selection (forward / delete), free of React so they can be tested.
 *
 * Nothing here trusts the UI: it only decides what to OFFER. The server re-checks every id — membership for a
 * forward, authorship (or channel moderation) for "delete for everyone" — and reports what it refused.
 */
export interface SelectableMessage {
  id: string;
  senderId: string;
  kind?: string;
  deletedForAll?: boolean;
}

/** What the selection is for. `select` = the header menu's plain "Select messages" (offers both actions). */
export type SelectionPurpose = 'select' | 'forward' | 'delete';

/** One forward carries at most this many messages (the server's own per-batch limit). */
export const MAX_FORWARD_MESSAGES = 50;

/** Can this message be ticked at all? A not-yet-sent message never can. For deleting, anything else can (a
 *  "this message was deleted" tombstone or a system line can still be removed from my own view); for forwarding,
 *  only real messages — not tombstones, and not system lines (a missed call, a screenshot notice). */
export function isSelectable(m: SelectableMessage, purpose: SelectionPurpose): boolean {
  if (isUnsentMessageId(m.id)) return false;
  if (purpose === 'delete') return true;
  if (m.deletedForAll) return false;
  return !m.kind || m.kind === 'text';
}

/** Add or remove one id. Never duplicates, keeps the order ticks were made in. */
export function toggleId(ids: readonly string[], id: string): string[] {
  return ids.includes(id) ? ids.filter((x) => x !== id) : [...ids, id];
}

/** "1 message selected" / "2 messages selected" — always derived from the real count. */
export function selectionLabel(count: number): string {
  return `${count} ${count === 1 ? 'message' : 'messages'} selected`;
}

/** The selected messages in CONVERSATION order (oldest first), whatever order they were ticked in. */
export function inConversationOrder<M extends { id: string }>(ids: readonly string[], messagesAscending: readonly M[]): M[] {
  const wanted = new Set(ids);
  const seen = new Set<string>();
  const out: M[] = [];
  for (const m of messagesAscending) {
    if (wanted.has(m.id) && !seen.has(m.id)) {
      seen.add(m.id);
      out.push(m);
    }
  }
  return out;
}

/** Drop ids that are gone (deleted meanwhile) or no longer selectable for this purpose. */
export function pruneSelection(ids: readonly string[], messages: readonly SelectableMessage[], purpose: SelectionPurpose): string[] {
  const ok = new Set(messages.filter((m) => isSelectable(m, purpose)).map((m) => m.id));
  return ids.filter((id) => ok.has(id));
}

export type DeleteOwnership = 'own' | 'others' | 'mixed';

export interface DeleteOptions {
  ownership: DeleteOwnership;
  /** "Delete for me" — hides them from this user's view only. Always available. */
  forMe: true;
  /** "Delete for everyone" — ONLY when every selected message is the caller's own. */
  forEveryone: boolean;
}

/**
 * What the delete dialog may offer for a selection.
 *
 *   all mine        → Delete for me · Delete for everyone
 *   all others'     → Delete for me
 *   mixed           → Delete for me   (never a bulk "for everyone" over someone else's message)
 *
 * An empty selection offers nothing for everyone.
 */
export function deleteOptions(selected: readonly Pick<SelectableMessage, 'senderId'>[], meId: string | undefined): DeleteOptions {
  const mine = meId ? selected.filter((m) => m.senderId === meId).length : 0;
  const ownership: DeleteOwnership = mine === selected.length && selected.length > 0 ? 'own' : mine === 0 ? 'others' : 'mixed';
  return { ownership, forMe: true, forEveryone: ownership === 'own' };
}
