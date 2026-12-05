import { trustedHandle, trustedOn } from "./ipc-sender";
import type { ChatStickyManager } from "./chat-sticky-manager";
import { isChatStickyBootstrap, isChatStickySend } from "./ipc-validators";
import { postToWsProcess } from "./ws-supervisor";

export interface StickyChatIpcDeps {
  chatSticky: ChatStickyManager;
}

/** IPC for manually-pinned chat sticky windows — pin/unpin, the ready
 *  handshake, and a reply sent from inside one. */
export function registerStickyChatIpc(deps: StickyChatIpcDeps): void {
  trustedOn("sticky:pin-chat", (_e, boot: unknown) => {
    if (!isChatStickyBootstrap(boot)) {
      console.error("[sticky] sticky:pin-chat ignored — invalid payload");
      return;
    }
    deps.chatSticky.pin(boot);
    // Tell ws-process to forward MessageCreated for this thread into the chat
    // sticky pipeline (it filters before posting back).
    postToWsProcess({ type: "sticky-chat-subscribe", threadId: boot.threadId });
  });
  trustedOn("sticky:unpin-chat", (_e, threadId: unknown) => {
    if (typeof threadId !== "string" || !threadId) return;
    deps.chatSticky.unpin(threadId);
    postToWsProcess({ type: "sticky-chat-unsubscribe", threadId });
  });
  trustedHandle("sticky:list-pinned-chats", () => deps.chatSticky.pinnedIds(), () => []);
  // A chat window's renderer is ready; re-push its bootstrap (see sticky:ready).
  trustedOn("sticky-chat:ready", (_e, threadId: unknown) => {
    if (typeof threadId !== "string" || !threadId) return;
    try {
      deps.chatSticky.onRendererReady(threadId);
    } catch (err) {
      console.error("[sticky] sticky-chat:ready failed", err);
    }
  });

  // IPC originating from a sticky-chat window itself.
  trustedOn("sticky-chat:send", (_e, p: unknown) => {
    if (!isChatStickySend(p)) {
      console.error("[sticky] sticky-chat:send ignored — invalid payload");
      return;
    }
    postToWsProcess({ type: "send-dm", ...p });
  });
  trustedOn("sticky-chat:unpin", (_e, threadId: unknown) => {
    if (typeof threadId !== "string" || !threadId) return;
    deps.chatSticky.unpin(threadId);
    postToWsProcess({ type: "sticky-chat-unsubscribe", threadId });
  });
}
