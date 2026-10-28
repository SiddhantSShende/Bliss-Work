import { AppState, Platform } from 'react-native';
import * as Notifications from 'expo-notifications';
import { listPreview } from '@taskboard/app/chatEnvelope';
import { isNewResponse } from './responseDedupe';
import { isPushDelivering } from '../push/pushState';
import { isConversationMuted, whenMutedReady } from '../lib/mutedConversations';
import { nativeCancelChatNotification, nativePostChatNotification, onNativeChatTap } from '../chatnotif/chatNotificationNative';

/**
 * "New message" notifications — local, scheduled the instant the message
 * arrives over the already-open WebSocket (see useWsBridge.ts), same
 * mechanism as the meeting reminders and the incoming-call ring's expo
 * fallback. Real sender/text from the WS event every time; nothing here is
 * hardcoded.
 *
 * What this covers: a message that arrives while the app process is alive —
 * foreground on a DIFFERENT screen than that conversation, or backgrounded
 * with the WebSocket still connected.
 *
 * What it cannot cover on its own: a message that arrives after the OS has
 * killed/frozen the app. Nothing is running to receive the WebSocket frame;
 * that needs a server-sent push (FCM on Android, APNs on iOS) — see push/ and
 * CALLING.md, which documents the identical limit for calls.
 *
 * HOW it is drawn: on Android by the native ChatNotification module (chatnotif/,
 * android/.../ChatNotifications.kt) — a MessagingStyle notification on the
 * high-importance `chat-messages-v2` channel, sender name + message preview,
 * inline Reply and Mark as read. iOS (and an Android build without that module)
 * keeps the expo-notifications path below.
 */

const MESSAGE_CHANNEL = 'messages';
const MESSAGE_CATEGORY = 'chat_message';

export type ThreadRef = { kind: 'chat'; id: string } | { kind: 'channel'; id: string };

function sameThread(a: ThreadRef, b: ThreadRef): boolean {
  return a.kind === b.kind && a.id === b.id;
}

// ── "is the user already looking at this" ───────────────────────────────────
// Set by ChatConversationScreen/ChannelConversationScreen via useFocusEffect
// (see those files) — screen-navigation focus, not app foreground/background;
// combined with AppState below so a screen left focused while the app is
// merely backgrounded does not suppress the notification.
let focused: ThreadRef | null = null;

export function setThreadFocused(ref: ThreadRef): void {
  focused = ref;
  // The user is reading it now: whatever the tray still holds for it is stale.
  nativeCancelChatNotification(ref.kind, ref.id);
  watchForeground();
}

let watching = false;

/** Coming back to the app while a conversation is open on screen also means "read". */
function watchForeground(): void {
  if (watching || typeof AppState.addEventListener !== 'function') return;
  watching = true;
  AppState.addEventListener('change', (state) => {
    if (state === 'active' && focused) nativeCancelChatNotification(focused.kind, focused.id);
  });
}

export function clearThreadFocused(ref: ThreadRef): void {
  if (focused && sameThread(focused, ref)) focused = null;
}

function isAlreadyViewing(ref: ThreadRef): boolean {
  return AppState.currentState === 'active' && !!focused && sameThread(focused, ref);
}

let initPromise: Promise<void> | null = null;

/** Idempotent, like initCallNotifications — every caller awaits the same run. */
function initMessageNotifications(): Promise<void> {
  if (!initPromise) {
    initPromise = setup().catch((e) => {
      initPromise = null;
      throw e;
    });
  }
  return initPromise;
}

async function setup(): Promise<void> {
  if (Platform.OS === 'android') {
    await Notifications.setNotificationChannelAsync(MESSAGE_CHANNEL, {
      name: 'Messages',
      description: 'New chat and channel messages in BlissWork',
      importance: Notifications.AndroidImportance.HIGH,
      sound: 'default',
      vibrationPattern: [0, 250],
    });
  }
  await Notifications.setNotificationCategoryAsync(MESSAGE_CATEGORY, []);
}

export interface IncomingMessage {
  ref: ThreadRef;
  /** Real display name from the WS event / query cache — never hardcoded. */
  senderName: string;
  /** The message's RAW body — for an image/file/location message this is the
   *  encoded envelope (readable prefix + a control char + JSON), never shown
   *  as-is; `showMessageNotification` runs it through the same `listPreview`
   *  the Chats/Channels list rows use, so a photo reads "Image sent" here
   *  too, never the raw prefix+JSON. */
  body: string;
  /** Channel messages only: shown as "#name" above the sender line. */
  channelName?: string;
  /** The message's own id and seq — de-duplication and "Mark as read". Optional: older callers omit them. */
  messageId?: string;
  seq?: number;
  senderId?: string;
  /** What tapping the notification navigates to — the real ids the existing
   *  ChatConversation/ChannelConversation screens require. */
  nav:
    | { kind: 'chat'; conversationId: string; peerId: string; peerName: string }
    | { kind: 'channel'; channelId: string; channelName: string };
}

/** Post a message notification, unless the user is already looking at that
 *  exact thread right now (foreground + that screen focused). */
export async function showMessageNotification(m: IncomingMessage): Promise<void> {
  if (isAlreadyViewing(m.ref)) return;
  // "Mute notifications" on this chat/channel (header menu or Channel Info): no alert at all.
  await whenMutedReady();
  if (isConversationMuted(m.ref.id)) return;
  // Backgrounded with the socket still alive AND server push registered: the system tray already
  // shows the push for this same message. Drawing our own as well is the duplicate.
  if (AppState.currentState !== 'active' && isPushDelivering()) return;
  await initMessageNotifications();
  // Always incoming (the caller never notifies for the viewer's own message),
  // so isOwn is always false here.
  const preview = listPreview(m.body, false);
  // Android: the native MessagingStyle notification (null = this build has no native module).
  const posted = await nativePostChatNotification(
    m.nav.kind === 'chat'
      ? {
          kind: 'chat',
          threadId: m.nav.conversationId,
          messageId: m.messageId,
          seq: m.seq,
          senderId: m.senderId ?? m.nav.peerId,
          senderName: m.senderName,
          text: preview,
          peerId: m.nav.peerId,
          peerName: m.nav.peerName,
        }
      : {
          kind: 'channel',
          threadId: m.nav.channelId,
          messageId: m.messageId,
          seq: m.seq,
          senderId: m.senderId,
          senderName: m.senderName,
          text: preview,
          channelName: m.nav.channelName,
        },
  );
  if (posted !== null) return;
  await Notifications.scheduleNotificationAsync({
    content: {
      title: 'BlissWork',
      subtitle: m.channelName ? `#${m.channelName}` : undefined,
      body: `${m.senderName}: ${preview}`,
      categoryIdentifier: MESSAGE_CATEGORY,
      data: { type: 'message', nav: m.nav },
      sound: 'default',
    },
    trigger: Platform.OS === 'android' ? { channelId: MESSAGE_CHANNEL } : null,
  });
}

/** Taps on a message notification, including one that launched the app from
 *  a killed state. */
export function onMessageNotificationResponse(cb: (nav: IncomingMessage['nav']) => void): () => void {
  const stopNative = onNativeChatTap((t) =>
    cb(
      t.kind === 'chat'
        ? { kind: 'chat', conversationId: t.threadId, peerId: t.peerId, peerName: t.peerName || 'Chat' }
        : { kind: 'channel', channelId: t.threadId, channelName: t.channelName || 'Channel' },
    ),
  );
  const parse = (r: Notifications.NotificationResponse | null | undefined) => {
    const data = r?.notification.request.content.data as { type?: string; nav?: IncomingMessage['nav'] } | undefined;
    return r && data?.type === 'message' && data.nav && isNewResponse(r) ? data.nav : null;
  };
  const sub = Notifications.addNotificationResponseReceivedListener((resp) => {
    const nav = parse(resp);
    if (nav) cb(nav);
  });
  void Notifications.getLastNotificationResponseAsync().then((resp) => {
    const nav = parse(resp);
    if (nav) cb(nav);
  });
  return () => {
    stopNative();
    sub.remove();
  };
}
