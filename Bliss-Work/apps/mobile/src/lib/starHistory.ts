import type { StarHistoryPageDTO, StarredMessageDTO } from '@taskboard/shared';
import { parseChatEnvelope } from '@taskboard/app/chatEnvelope';
import { linkify } from './linkify';

/**
 * The pure rules behind Star History: what kind of message an entry is (for the attachment indicator), where
 * opening it goes, how "starred at" is worded, and the cache edits that keep the list honest while a star is
 * removed. The data itself comes from the server (`GET /api/v1/stars`); nothing here invents an entry.
 */

export type StarContentKind = 'text' | 'image' | 'video' | 'audio' | 'file' | 'link' | 'location';

/** What an entry carries, from its body: a photo, a video, a file, a shared location, a link, or plain text. */
export function starContentKind(body: string): StarContentKind {
  const env = parseChatEnvelope(body);
  if (env?.kind === 'location') return 'location';
  if (env?.kind === 'media') {
    const first = env.items[0];
    if (!first) return 'file';
    if (first.mime.startsWith('image/')) return 'image';
    if (first.mime.startsWith('video/')) return 'video';
    if (first.mime.startsWith('audio/')) return 'audio';
    return 'file';
  }
  return linkify(body).some((s) => s.url) ? 'link' : 'text';
}

/** The conversation an entry belongs to: `# design` for a channel, the other person's name for a DM. */
export const starScopeLabel = (item: Pick<StarredMessageDTO, 'kind' | 'scopeName'>): string =>
  item.kind === 'channel' ? `# ${item.scopeName || 'channel'}` : item.scopeName || 'Chat';

export type StarTarget =
  | { kind: 'channel'; channelId: string; channelName: string; messageId: string }
  | { kind: 'dm'; conversationId: string; peerId: string; peerName: string; messageId: string };

/**
 * Where tapping an entry goes. `null` when the entry lacks the ids to open its conversation (it is shown, and can
 * still be unstarred, but there is nothing to navigate to — never a half-built route).
 */
export function starTarget(item: StarredMessageDTO): StarTarget | null {
  if (item.kind === 'channel') {
    return item.channelId ? { kind: 'channel', channelId: item.channelId, channelName: item.scopeName, messageId: item.messageId } : null;
  }
  return item.conversationId && item.peerId
    ? { kind: 'dm', conversationId: item.conversationId, peerId: item.peerId, peerName: item.scopeName, messageId: item.messageId }
    : null;
}

/** "Starred today 2:32 PM" / "Starred yesterday 9:05 AM" / "Starred Oct 5" — null when the time is unreadable. */
export function starredWhen(iso: string, now: Date = new Date()): string | null {
  const t = new Date(iso);
  if (Number.isNaN(t.getTime())) return null;
  const clock = t.toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' });
  if (t.toDateString() === now.toDateString()) return `Starred today ${clock}`;
  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  if (t.toDateString() === yesterday.toDateString()) return `Starred yesterday ${clock}`;
  const sameYear = t.getFullYear() === now.getFullYear();
  return `Starred ${t.toLocaleDateString(undefined, sameYear ? { month: 'short', day: 'numeric' } : { month: 'short', day: 'numeric', year: 'numeric' })}`;
}

/** The shape React Query keeps for an infinite query of history pages. */
export interface StarHistoryData {
  pages: StarHistoryPageDTO[];
  pageParams: unknown[];
}

/** Every loaded entry, newest star first, each message once (a refetch that shifted a page boundary cannot show one twice). */
export function flattenHistory(data: StarHistoryData | undefined): StarredMessageDTO[] {
  const seen = new Set<string>();
  const out: StarredMessageDTO[] = [];
  for (const page of data?.pages ?? []) {
    for (const item of page.items) {
      if (seen.has(item.messageId)) continue;
      seen.add(item.messageId);
      out.push(item);
    }
  }
  return out;
}

/** The cached pages with one message taken out (an unstar), leaving every cursor as it was. */
export function removeFromHistory(data: StarHistoryData | undefined, messageId: string): StarHistoryData | undefined {
  if (!data) return data;
  return { ...data, pages: data.pages.map((p) => ({ ...p, items: p.items.filter((i) => i.messageId !== messageId) })) };
}
