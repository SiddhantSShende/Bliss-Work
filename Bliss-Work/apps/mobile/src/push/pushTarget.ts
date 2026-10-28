/**
 * Where tapping a server push should land, derived ONLY from the data the backend put in the
 * push (services/notification-svc/internal/push/message.go) — real ids, nothing hard-coded.
 * A push whose ids are missing or malformed resolves to null: the app simply opens, and a bad
 * payload can never crash or mis-navigate.
 */
export type PushTarget =
  | { kind: 'chat'; conversationId: string; peerId: string; peerName: string }
  | { kind: 'channel'; channelId: string; channelName: string }
  | { kind: 'task'; taskId: string }
  | { kind: 'meeting'; callId: string };

const str = (v: unknown): string => (typeof v === 'string' ? v.trim() : '');

export function pushTargetFromData(data: Record<string, unknown> | null | undefined): PushTarget | null {
  if (!data || data.type !== 'push') return null;
  const kind = str(data.kind);
  if (kind === 'DM_MESSAGE') {
    const conversationId = str(data.conversationId);
    const peerId = str(data.senderId);
    if (!conversationId || !peerId) return null;
    return { kind: 'chat', conversationId, peerId, peerName: str(data.senderName) || 'Chat' };
  }
  if (kind === 'CHANNEL_MESSAGE' || kind === 'CHANNEL_ADDED' || kind === 'CHANNEL_CREATED' || kind === 'CHANNEL_RENAMED') {
    const channelId = str(data.channelId);
    if (!channelId) return null;
    return { kind: 'channel', channelId, channelName: str(data.channelName) || 'Channel' };
  }
  if (kind.startsWith('TASK_')) {
    const taskId = str(data.taskId);
    return taskId ? { kind: 'task', taskId } : null;
  }
  if (kind === 'MEETING_INVITATION' || kind === 'MEETING_SCHEDULED') {
    const callId = str(data.callId);
    return callId ? { kind: 'meeting', callId } : null;
  }
  return null;
}
