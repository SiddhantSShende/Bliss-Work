import { ApiClient, type ServerEvent } from "@taskboard/shared";
import { sendStickyChatReply, toStickyChatMessage } from "../shared/sticky-chat-messages";

export interface StickyChatRelay {
  subscribe(threadId: string): void;
  unsubscribe(threadId: string): void;
  /** Forward a MessageCreated event to main iff its thread is pinned. */
  forwardIfSubscribed(e: ServerEvent): void;
  /** Reply from a chat-sticky window, relayed through the one process that
   *  already owns an authenticated ApiClient. */
  sendDm(api: ApiClient | null, threadId: string, body: string, clientMsgId: string): Promise<void>;
}

/**
 * Phase 8: pinned-chat fan-out. `send` posts a message to main — injected so
 * this stays independent of the parentPort wiring in ws-process.ts. Main owns
 * the chat-sticky window lifetime; ws-process owns the WS connection, so a
 * MessageCreated for a pinned thread is forwarded here rather than main
 * re-subscribing to the socket itself.
 */
export function createStickyChatRelay(send: (msg: unknown) => void): StickyChatRelay {
  const pinnedThreads = new Set<string>();

  function subscribe(threadId: string): void {
    pinnedThreads.add(threadId);
  }

  function unsubscribe(threadId: string): void {
    pinnedThreads.delete(threadId);
  }

  function forwardIfSubscribed(e: ServerEvent): void {
    if (e.type !== "message.created") return;
    // Default threadId ← conversationId for legacy producers.
    const bucket = e.threadId ?? e.conversationId;
    if (!pinnedThreads.has(bucket)) return;
    send({
      type: "sticky-chat-message",
      threadId: bucket,
      // clientMsgId rides along so the window can match this echo to the
      // optimistic bubble of a reply it sent itself.
      payload: toStickyChatMessage(e),
    });
  }

  async function sendDm(api: ApiClient | null, threadId: string, body: string, clientMsgId: string): Promise<void> {
    // Use the post-Phase-0 caller-supplied clientMsgId so the sticky's
    // optimistic bubble dedupes cleanly with the server echo (the WS
    // MessageCreated handler in the bridge will see the same clientMsgId).
    // A failure is reported back so the window can show the bubble as unsent.
    await sendStickyChatReply(
      api ? api.replyToThread.bind(api) : undefined,
      { threadId, body, clientMsgId },
      (failedThreadId, failedClientMsgId) =>
        send({ type: "sticky-chat-send-failed", threadId: failedThreadId, clientMsgId: failedClientMsgId }),
    );
  }

  return { subscribe, unsubscribe, forwardIfSubscribed, sendDm };
}
