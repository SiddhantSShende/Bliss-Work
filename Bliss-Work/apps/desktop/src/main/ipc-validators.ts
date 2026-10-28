import type { ChatStickyBootstrap } from "./chat-sticky-manager";

/** Runtime validation for the ChatStickyBootstrap IPC payload — a renderer (or a
 *  compromised one) must not be able to drive window creation with a malformed
 *  object. The four ids must be non-empty strings; peerUsername may be empty. */
export function isChatStickyBootstrap(v: unknown): v is ChatStickyBootstrap {
  if (!v || typeof v !== "object") return false;
  const b = v as Record<string, unknown>;
  const idFields = ["threadId", "conversationId", "myUserId", "peerUserId"];
  return (
    idFields.every((k) => typeof b[k] === "string" && (b[k] as string).length > 0) &&
    typeof b.peerUsername === "string"
  );
}

/** Runtime validation for the sticky-chat:send IPC payload — same reasoning
 *  as isChatStickyBootstrap: a renderer (or a compromised one) must not be
 *  able to drive an outbound message send with a malformed object. threadId
 *  and clientMsgId are ids and must be non-empty; body just needs to be a
 *  real string (an empty message is the composer's call, not this guard's). */
export function isChatStickySend(v: unknown): v is { threadId: string; body: string; clientMsgId: string } {
  if (!v || typeof v !== "object") return false;
  const b = v as Record<string, unknown>;
  return (
    typeof b.threadId === "string" &&
    b.threadId.length > 0 &&
    typeof b.body === "string" &&
    typeof b.clientMsgId === "string" &&
    b.clientMsgId.length > 0
  );
}

/** Runtime validation for the task:intent IPC payload — same reasoning as
 *  isChatStickyBootstrap: this is forwarded straight into ws-process.ts's
 *  `api.taskAction(taskId, action)`, so a malformed object must not reach it. */
export function isTaskIntent(v: unknown): v is { taskId: string; action: "acknowledge" | "complete" | "ignore" | "leave" } {
  if (!v || typeof v !== "object") return false;
  const b = v as Record<string, unknown>;
  return (
    typeof b.taskId === "string" &&
    b.taskId.length > 0 &&
    (b.action === "acknowledge" || b.action === "complete" || b.action === "ignore" || b.action === "leave")
  );
}
