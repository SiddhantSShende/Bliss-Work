import * as Notifications from 'expo-notifications';
import { isNewResponse } from '../calls/responseDedupe';
import { navigationRef } from '../navigation/navigationRef';
import { pushTargetFromData, type PushTarget } from './pushTarget';

export { pushTargetFromData, type PushTarget };

/**
 * Taps on a server push — including the one that launched the app from a fully closed state
 * (expo-notifications replays it through getLastNotificationResponseAsync).
 */
export function onPushNotificationResponse(cb: (target: PushTarget) => void): () => void {
  const parse = (r: Notifications.NotificationResponse | null | undefined) => {
    if (!r || !isNewResponse(r)) return null;
    return pushTargetFromData(r.notification.request.content.data as Record<string, unknown> | undefined);
  };
  const sub = Notifications.addNotificationResponseReceivedListener((resp) => {
    const target = parse(resp);
    if (target) cb(target);
  });
  void Notifications.getLastNotificationResponseAsync().then((resp) => {
    const target = parse(resp);
    if (target) cb(target);
  });
  return () => sub.remove();
}

/**
 * Runs `fn` once navigation is ready. A cold start from a tap fires the response before the
 * navigator has mounted; the other tap handlers drop it in that case, which is exactly the
 * "closed app, tap, nothing opens" bug — so this waits (bounded) instead.
 */
export function whenNavigationReady(fn: () => void, timeoutMs = 15_000): void {
  if (navigationRef.isReady()) {
    fn();
    return;
  }
  const started = Date.now();
  const timer = setInterval(() => {
    if (navigationRef.isReady()) {
      clearInterval(timer);
      fn();
    } else if (Date.now() - started > timeoutMs) {
      clearInterval(timer);
    }
  }, 200);
}

/** Opens the screen for a target, with the same routes the existing in-app notification taps use. */
export function navigateToPushTarget(target: PushTarget): void {
  switch (target.kind) {
    case 'chat':
      navigationRef.navigate('Chats', {
        screen: 'ChatConversation',
        // Keep the Chats list under the conversation (so Back returns to it, and the tab bar with it).
        initial: false,
        params: { conversationId: target.conversationId, peerId: target.peerId, peerName: target.peerName },
      });
      return;
    case 'channel':
      navigationRef.navigate('Chats', {
        screen: 'ChannelConversation',
        initial: false,
        params: { channelId: target.channelId, channelName: target.channelName },
      });
      return;
    case 'task':
      navigationRef.navigate('Tasks', { screen: 'TaskDetail', params: { taskId: target.taskId } });
      return;
    case 'meeting':
      navigationRef.navigate('Meetings', { screen: 'MeetingDetail', params: { callId: target.callId } });
      return;
  }
}
