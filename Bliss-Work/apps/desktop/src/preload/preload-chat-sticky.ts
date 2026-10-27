import { contextBridge, ipcRenderer } from "electron";

/**
 * Phase 8 — chat-sticky bridge. Exposed under window.chatSticky so the
 * PinButton component can detect Electron and call into the main process.
 * On the web app this object simply isn't present and PinButton renders null.
 */
export interface ChatStickyPinBoot {
  threadId: string;
  conversationId: string;
  myUserId: string;
  peerUserId: string;
  peerUsername: string;
}

const chatStickyApi = {
  pin: (boot: ChatStickyPinBoot) => ipcRenderer.send("sticky:pin-chat", boot),
  unpin: (threadId: string) => ipcRenderer.send("sticky:unpin-chat", threadId),
  list: (): Promise<string[]> => ipcRenderer.invoke("sticky:list-pinned-chats"),
};

contextBridge.exposeInMainWorld("chatSticky", chatStickyApi);
export type ChatStickyBridge = typeof chatStickyApi;
