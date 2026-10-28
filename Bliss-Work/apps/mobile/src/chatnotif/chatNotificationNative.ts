import { NativeEventEmitter, NativeModules, Platform } from 'react-native';

/**
 * JS side of android/.../ChatNotificationModule.kt — the Android chat notification (MessagingStyle,
 * sender name + message preview, inline Reply, Mark as read). Absent on iOS and in any build that
 * predates the module; `nativePostChatNotification` then reports `null` ("not handled") and
 * messageNotifications.ts falls back to its expo-notifications path.
 */
export type ChatKind = 'chat' | 'channel';

export interface NativeChatPost {
  kind: ChatKind;
  /** conversationId (chat) or channelId (channel) — the id the reply / read APIs take. */
  threadId: string;
  messageId?: string;
  /** The message's seq, so "Mark as read" can say how far. */
  seq?: number;
  senderId?: string;
  senderName: string;
  /** Already turned into readable preview text (never the raw encoded envelope). */
  text: string;
  /** Chat only: what ChatConversation navigates with. */
  peerId?: string;
  peerName?: string;
  /** Channel only. */
  channelName?: string;
  timeMs?: number;
}

export interface NativeChatTap {
  kind: ChatKind;
  threadId: string;
  peerId: string;
  peerName: string;
  channelName: string;
}

export interface ChatNotificationStatus {
  /** The app (Android 13+ POST_NOTIFICATIONS included) may post notifications at all. */
  notificationsEnabled: boolean;
  /** The user's current importance for the chat channel (4 = HIGH, 0 = blocked), -1 = not created yet. */
  channelImportance: number;
  /** True only if Android can show a floating banner given the user's current settings. */
  headsUp: boolean;
}

export interface ChatActionResult {
  clientId: string;
  ok: boolean;
  reason: string;
}

interface NativeChatNotification {
  show(args: NativeChatPost): Promise<boolean>;
  cancelThread(kind: string, threadId: string): void;
  reportActionResult(args: ChatActionResult): void;
  getStatus(): Promise<ChatNotificationStatus>;
  openSettings(): void;
  consumeLaunchTap(): Promise<NativeChatTap | null>;
}

const native: NativeChatNotification | undefined =
  Platform.OS === 'android' ? (NativeModules?.ChatNotification as NativeChatNotification | undefined) : undefined;
const emitter = native ? new NativeEventEmitter(NativeModules.ChatNotification) : undefined;

export const hasNativeChatNotifications = !!native;

/** `true` posted, `false` deliberately not posted (duplicate, or notifications switched off),
 *  `null` no native module in this build. */
export async function nativePostChatNotification(p: NativeChatPost): Promise<boolean | null> {
  if (!native) return null;
  return native.show(p);
}

/** Remove a conversation's notification (the user is now reading it). No-op without the module. */
export function nativeCancelChatNotification(kind: ChatKind, threadId: string): void {
  native?.cancelThread(kind, threadId);
}

/** Headless task -> native: did the reply go out? */
export function reportChatActionResult(r: ChatActionResult): void {
  native?.reportActionResult(r);
}

export function getChatNotificationStatus(): Promise<ChatNotificationStatus | null> {
  return native ? native.getStatus().catch(() => null) : Promise.resolve(null);
}

export function openChatNotificationSettings(): void {
  native?.openSettings();
}

/** A tap on a chat notification, including the one that launched the app. */
export function onNativeChatTap(cb: (tap: NativeChatTap) => void): () => void {
  if (!native || !emitter) return () => {};
  const sub = emitter.addListener('chatNotificationTap', (t: NativeChatTap) => cb(t));
  void native.consumeLaunchTap().then((t) => {
    if (t) cb(t);
  });
  return () => sub.remove();
}
