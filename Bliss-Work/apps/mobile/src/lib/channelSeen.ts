import type { ChannelReadReceiptDTO, ChannelSeenCountDTO } from '@taskboard/shared';
import { isUnsentMessageId } from './starredMessages';

/**
 * The pure rules behind "Seen by" on a channel: which messages the sender can ask about, what the indicator on
 * a bubble says, and how a read time is worded. Everything shown comes from persisted receipts the server
 * returned; nothing here infers "seen" from presence, a connection, or the age of a message.
 */

/** How many of one's own messages are asked about at once (the server's own cap). */
export const SEEN_IDS_MAX = 100;

/** Seen counts as the UI uses them. `eligible` is null when an older server could only say who HAS read it. */
export interface SeenCount {
  seen: number;
  eligible: number | null;
}

interface MessageLike {
  id: string;
  senderId: string;
  deletedForAll?: boolean;
}

/**
 * The ids to ask the server about: my own messages that the server knows (not the optimistic `temp:` rows) and
 * that are not deleted, newest last, capped at the newest SEEN_IDS_MAX. Other people's messages are never asked
 * about — the server would not answer for them, and "Seen by" is drawn on one's own bubbles only.
 */
export function ownConfirmedMessageIds(messages: readonly MessageLike[], meId: string | undefined): string[] {
  if (!meId) return [];
  const ids = messages.filter((m) => m.senderId === meId && !isUnsentMessageId(m.id) && !m.deletedForAll).map((m) => m.id);
  return ids.slice(-SEEN_IDS_MAX);
}

export const toSeenCounts = (rows: readonly ChannelSeenCountDTO[]): Map<string, SeenCount> =>
  new Map(rows.map((r) => [r.messageId, { seen: r.seenCount, eligible: r.eligibleCount }]));

/**
 * Counts from the OLDER per-reader receipts endpoint, for a server that does not have the summary endpoint yet.
 * It only lists readers, so how many were eligible is unknown (null) — never guessed.
 */
export function seenCountsFromReceipts(receipts: readonly ChannelReadReceiptDTO[], messageIds: readonly string[]): Map<string, SeenCount> {
  const wanted = new Set(messageIds);
  const readers = new Map<string, Set<string>>();
  for (const r of receipts) {
    if (!wanted.has(r.messageId)) continue;
    let set = readers.get(r.messageId);
    if (!set) readers.set(r.messageId, (set = new Set()));
    set.add(r.readerId); // one reader counts once however many rows
  }
  return new Map([...readers].map(([id, set]) => [id, { seen: set.size, eligible: null }]));
}

export type ReceiptState = 'sending' | 'sent' | 'seen';

export interface ReceiptView {
  state: ReceiptState;
  /** "Seen by 3" — present only when at least one member has read it. */
  label?: string;
  /** Spoken description for the control. */
  a11y: string;
}

/**
 * What the indicator on one of my channel messages shows:
 *  - `sending`  not on the server yet (a clock);
 *  - `sent`     on the server, nobody has read it yet — or the count has not loaded — (one tick);
 *  - `seen`     at least one member's recorded read position has reached it (two ticks and "Seen by N").
 * "Seen" is never shown without a persisted receipt behind it.
 */
export function receiptView(messageId: string, counts: ReadonlyMap<string, SeenCount> | undefined): ReceiptView {
  if (isUnsentMessageId(messageId)) return { state: 'sending', a11y: 'Sending' };
  const c = counts?.get(messageId);
  if (!c || c.seen <= 0) return { state: 'sent', a11y: 'Sent. Not seen by anyone yet. Tap for details' };
  const everyone = c.eligible !== null && c.eligible > 0 && c.seen >= c.eligible;
  const label = everyone ? 'Seen by all' : `Seen by ${c.seen}`;
  return { state: 'seen', label, a11y: `${label}. Tap to see who` };
}

/**
 * How a read time is worded. The server's time is when that member's read position last moved, so the message was
 * seen AT OR BEFORE it — "by 2:32 PM", never "at 2:32 PM". Today's times show just the clock; older ones add the day.
 */
export function seenByTime(iso: string | undefined, now: Date = new Date()): string | null {
  if (!iso) return null;
  const t = new Date(iso);
  if (Number.isNaN(t.getTime())) return null;
  const clock = t.toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' });
  const sameDay = t.toDateString() === now.toDateString();
  if (sameDay) return `by ${clock}`;
  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  if (t.toDateString() === yesterday.toDateString()) return `by yesterday ${clock}`;
  return `by ${t.toLocaleDateString(undefined, { month: 'short', day: 'numeric' })} ${clock}`;
}

/** "Seen by 3 of 12", or "Seen by 3" when the eligible total is not known. */
export function seenSummary(seen: number, eligible: number | null): string {
  return eligible === null ? `Seen by ${seen}` : `Seen by ${seen} of ${eligible}`;
}
