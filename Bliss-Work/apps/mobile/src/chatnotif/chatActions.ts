import type { ApiClient } from '@taskboard/shared';

/**
 * What the Reply / Mark as read buttons on a chat notification do. Pure of React Native and of the
 * app runtime: the API, the session check and the reporter are injected (chatActionTask.ts wires
 * the real ones), so every outcome is unit-tested without a device.
 *
 * Nothing here invents an endpoint — it is the same four ApiClient calls the chat screens use:
 *   chat reply      api.reply(conversationId, body, clientMsgId)
 *   channel reply   api.sendChannelMessage(channelId, body, clientMsgId)
 *   chat read       api.read(conversationId, upToSeq)
 *   channel read    api.markChannelRead(channelId, upToSeq)
 *
 * Privacy: nothing in this file logs message text or tokens.
 */

export type ChatActionPayload = {
  action?: string;
  kind?: string;
  threadId?: string;
  text?: string;
  clientId?: string;
  seq?: number;
};

/** Why a reply did not go out — drives the wording of the "not sent" notification (ChatNotifications.kt). */
export type FailureReason = 'auth' | 'network' | 'forbidden' | 'server' | 'unknown';

export type ChatActionOutcome = { ok: true } | { ok: false; reason: FailureReason };

export type SessionState = 'ok' | 'auth' | 'network';

export interface ChatActionDeps {
  api: Pick<ApiClient, 'reply' | 'sendChannelMessage' | 'read' | 'markChannelRead'>;
  /** Make sure there is a usable access token (restores it from the refresh token in a cold process). */
  ensureSession(): Promise<SessionState>;
  /** Tell native how a reply ended, so the notification can show a failure. */
  report(r: { clientId: string; ok: boolean; reason: string }): void;
  sleep(ms: number): Promise<void>;
}

/** The server clamps `upToSeq` to what the caller may mark read (see useMarkPeerRead), so this
 *  means "everything" when the notification did not carry a seq. */
const READ_ALL_SEQ = Number.MAX_SAFE_INTEGER;
const RETRY_DELAY_MS = 1500;

/** Map a thrown error to a reason. ApiError carries `status`; a failed fetch is a TypeError. */
export function classifyFailure(e: unknown): FailureReason {
  const status = (e as { status?: unknown } | null)?.status;
  if (typeof status === 'number') {
    if (status === 401) return 'auth';
    if (status === 403 || status === 404) return 'forbidden';
    if (status === 408) return 'network';
    if (status === 429 || status >= 500) return 'server';
    return 'unknown';
  }
  // fetch() rejecting without a response (offline, DNS, TLS) — ApiClient rethrows it as-is.
  return e instanceof TypeError ? 'network' : 'unknown';
}

const retryable = (r: FailureReason) => r === 'network' || r === 'server';

export async function runChatAction(p: ChatActionPayload, deps: ChatActionDeps): Promise<ChatActionOutcome> {
  const kind = p.kind === 'chat' || p.kind === 'channel' ? p.kind : null;
  const threadId = typeof p.threadId === 'string' ? p.threadId.trim() : '';
  const clientId = typeof p.clientId === 'string' ? p.clientId : '';
  const isReply = p.action === 'reply';
  const fail = (reason: FailureReason): ChatActionOutcome => {
    if (isReply && clientId) deps.report({ clientId, ok: false, reason });
    return { ok: false, reason };
  };

  if (!kind || !threadId || (p.action !== 'reply' && p.action !== 'read')) return fail('unknown');
  const text = typeof p.text === 'string' ? p.text.trim() : '';
  if (isReply && (!text || !clientId)) return fail('unknown');

  const send = (): Promise<unknown> => {
    if (isReply) {
      // clientId doubles as clientMsgId, so the one retry below can never double-post.
      return kind === 'chat' ? deps.api.reply(threadId, text, clientId) : deps.api.sendChannelMessage(threadId, text, clientId);
    }
    const upTo = typeof p.seq === 'number' && p.seq > 0 ? p.seq : READ_ALL_SEQ;
    return kind === 'chat' ? deps.api.read(threadId, upTo) : deps.api.markChannelRead(threadId, upTo);
  };

  const session = await deps.ensureSession().catch((): SessionState => 'network');
  if (session !== 'ok') return fail(session);

  let reason: FailureReason = 'unknown';
  for (let attempt = 0; attempt < 2; attempt++) {
    try {
      await send();
      if (isReply) deps.report({ clientId, ok: true, reason: '' });
      return { ok: true };
    } catch (e) {
      reason = classifyFailure(e);
      if (!retryable(reason) || attempt === 1) break;
      await deps.sleep(RETRY_DELAY_MS);
    }
  }
  return fail(reason);
}
