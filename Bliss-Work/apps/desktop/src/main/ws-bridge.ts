import type { StickyTaskDTO } from "@taskboard/shared";
import type { StickyManager } from "./sticky-manager";
import type { ChatStickyManager } from "./chat-sticky-manager";
import type { CommentsBridge } from "./comments-bridge";

export interface WsProcessMessage {
  type: string;
  event?: unknown;
  status?: "connecting" | "open" | "closed" | "reauth";
  /** True for the connect-time catch-up burst — see WsEventMeta. */
  replayed?: boolean;
  tasks?: StickyTaskDTO[];
  /** The user's pinned / explicitly-unpinned task ids from sticky-svc (the
   *  shared, durable pin state). Absent when that service is not configured
   *  or was unreachable, which is the signal to keep the local mirror as is. */
  pins?: { pinned: string[]; unpinned: string[] };
  // Phase 8: ws-process drives sticky-chat fan-out for pinned threads.
  threadId?: string;
  payload?: unknown;
  clientMsgId?: string;
  // Phase 10: inbound rtc.* control frame to relay to the renderer.
  frame?: unknown;
  // Comments relay (floating note window): matches requestComments's reqId.
  reqId?: string;
  ok?: boolean;
  data?: unknown;
  error?: string;
}

export interface WsBridgeDeps {
  sendToMain(channel: string, ...args: unknown[]): void;
  maybeNotify(event: unknown): void;
  setCachedTasks(tasks: StickyTaskDTO[]): void;
  sticky: StickyManager;
  chatSticky: ChatStickyManager;
  updateTray(): void;
  commentsBridge: CommentsBridge;
}

/** Dispatch one message from the ws-process child — see ws-process.ts's own
 *  header for the protocol this answers. */
export function handleWsProcessMessage(m: WsProcessMessage, deps: WsBridgeDeps): void {
  switch (m.type) {
    case "status":
      if (m.status) deps.sendToMain("ws:status", m.status);
      break;
    case "event":
      deps.sendToMain("ws:event", m.event, { replayed: m.replayed === true });
      // Live events only. The replayed burst is everything that happened
      // while this client was offline, so popping one notification per item
      // would bury the desktop on every reconnect — and the user has
      // already been told about all of it by whatever device was awake.
      if (m.replayed !== true) deps.maybeNotify(m.event);
      break;
    case "sticky": {
      const live = m.tasks ?? [];
      deps.setCachedTasks(live);
      // The user's durable pin state from sticky-svc, when it is deployed and
      // reachable. It is the authority on what the user chose and overrules
      // the local mirror in BOTH directions (a pin or Unpin made on another
      // device lands here); only prunePinned below — driven by the task-svc
      // list — takes a note away because its task finished. Applied BEFORE
      // the auto-pin so an Unpin made elsewhere is already known to it.
      if (m.pins) deps.sticky.applyServerPinState(m.pins);
      // Live server push: auto-pin newly actionable tasks so an allocation
      // pops up on the desktop on its own.
      deps.sticky.setTasks(live, { live: true });
      // LIVE push only: an id absent here means the task left the actionable
      // set (completed/left/ignored), so unpin it. Never prune from the
      // bootstrap cache push, which can be stale/empty.
      deps.sticky.prunePinned(live.map((t) => t.taskId));
      deps.updateTray();
      break;
    }
    case "sticky-chat-message":
      if (m.threadId) deps.chatSticky.pushMessage(m.threadId, m.payload);
      break;
    case "sticky-chat-send-failed":
      if (m.threadId && m.clientMsgId) deps.chatSticky.pushSendFailed(m.threadId, m.clientMsgId);
      break;
    case "rtc-frame":
      deps.sendToMain("rtc:frame", m.frame);
      break;
    case "need-token":
      deps.sendToMain("token:request");
      break;
    case "comments-result":
      deps.commentsBridge.resolve(m.reqId, m.ok === true, m.data, m.error);
      break;
  }
}
