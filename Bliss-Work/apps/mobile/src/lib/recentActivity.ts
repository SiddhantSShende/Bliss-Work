import type { ChannelDTO, ConversationDTO, StickyTaskDTO } from '@taskboard/shared';
import { listPreview } from '@taskboard/app/chatEnvelope';

/**
 * Home's "Recent Activity": what other people have just done that involves the signed-in user, newest first.
 *
 * There is no workspace-wide activity feed in the backend (the telemetry timeline is each person's OWN sign-ins and
 * clicks), so this is composed from three live lists the app already holds, so nothing extra is fetched and the
 * websocket events that refresh those lists refresh this too:
 *  - a direct chat whose latest message is from the OTHER person,
 *  - a channel whose latest message is from someone else,
 *  - a task assigned to you by someone else.
 * Each row names who did it, says what, and when, and opens the thing it is about. Your own messages are not
 * "activity" and are left out, as are cleared and blocked conversations.
 */
export type ActivityTarget =
  | { kind: 'chat'; conversationId: string; peerId: string; peerName: string }
  | { kind: 'channel'; channelId: string; channelName: string }
  | { kind: 'task'; taskId: string };

export interface ActivityItem {
  key: string;
  /** Present when the actor's user id is known (a photo can be looked up); channel messages only carry a name. */
  actorId?: string;
  actorName: string;
  description: string;
  /** ISO timestamp of the activity. */
  at: string;
  atMs: number;
  /** Not yet seen: an unread chat/channel, or a task you have not acknowledged. Drives the small dot. */
  fresh: boolean;
  target: ActivityTarget;
}

/** How many rows Home shows. */
export const RECENT_ACTIVITY_LIMIT = 5;

const stamp = (iso: string | null | undefined): number => {
  const t = iso ? Date.parse(iso) : NaN;
  return Number.isFinite(t) ? t : NaN;
};
const clean = (s: string) => s.replace(/\s+/g, ' ').trim();

export function recentActivity(input: {
  conversations?: readonly ConversationDTO[];
  channels?: readonly ChannelDTO[];
  tasks?: readonly StickyTaskDTO[];
  meId?: string;
  limit?: number;
}): ActivityItem[] {
  const { conversations, channels, tasks, meId, limit = RECENT_ACTIVITY_LIMIT } = input;
  if (limit <= 0) return [];
  const items: ActivityItem[] = [];

  for (const c of conversations ?? []) {
    const atMs = stamp(c.lastMessageAt);
    if (!c.lastMessage || c.cleared || Number.isNaN(atMs) || c.blockedByMe || c.blockedByPeer) continue;
    if (meId && c.lastMessageSenderId === meId) continue;
    const name = c.peerDisplayName || c.peerUsername;
    items.push({
      key: `chat:${c.id}`,
      actorId: c.peerId,
      actorName: name,
      description: clean(listPreview(c.lastMessage, false)) || 'Sent you a message',
      at: c.lastMessageAt!,
      atMs,
      fresh: c.unread > 0,
      target: { kind: 'chat', conversationId: c.id, peerId: c.peerId, peerName: name },
    });
  }

  for (const ch of channels ?? []) {
    const atMs = stamp(ch.lastMessageAt);
    if (!ch.lastMessage || ch.cleared || Number.isNaN(atMs)) continue;
    if (meId && ch.lastMessageSenderId === meId) continue;
    items.push({
      key: `channel:${ch.id}`,
      actorId: ch.lastMessageSenderId || undefined,
      actorName: ch.lastMessageSender || 'Someone',
      description: `#${ch.name}: ${clean(listPreview(ch.lastMessage, false))}`,
      at: ch.lastMessageAt!,
      atMs,
      fresh: ch.unread > 0,
      target: { kind: 'channel', channelId: ch.id, channelName: ch.name },
    });
  }

  const seenTasks = new Set<string>();
  for (const t of tasks ?? []) {
    const atMs = stamp(t.assignedAt);
    if (Number.isNaN(atMs) || seenTasks.has(t.taskId)) continue;
    if (meId && t.senderId === meId) continue;
    seenTasks.add(t.taskId);
    items.push({
      key: `task:${t.taskId}`,
      actorId: t.senderId,
      actorName: t.senderDisplayName || t.senderUsername,
      description: `Assigned you a task: ${clean(t.title)}`,
      at: t.assignedAt,
      atMs,
      fresh: t.myStatus === 'SENT',
      target: { kind: 'task', taskId: t.taskId },
    });
  }

  return items.sort((a, b) => b.atMs - a.atMs || a.key.localeCompare(b.key)).slice(0, limit);
}
