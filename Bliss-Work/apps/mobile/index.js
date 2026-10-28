import './src/polyfills';
import { registerGlobals } from '@livekit/react-native';
import { registerRootComponent } from 'expo';
import * as TaskManager from 'expo-task-manager';
import * as Notifications from 'expo-notifications';
import { AppRegistry, NativeModules } from 'react-native';
import App from './App';
import { QuickRoot } from './src/quick/QuickRoot';
import { installNotificationHandler } from './src/calls/notifications';
import { chatNotificationActionTask } from './src/chatnotif/chatActionTask';

// Installs RTCPeerConnection / mediaDevices / MediaStream (react-native-webrtc)
// and the LiveKit polyfills. Must run before any call code executes.
registerGlobals();

// Foreground notification policy (banner + sound) must be in place before any notification arrives.
installNotificationHandler();

const BACKGROUND_NOTIFICATION_TASK = 'BACKGROUND-NOTIFICATION-TASK';

TaskManager.defineTask(BACKGROUND_NOTIFICATION_TASK, ({ data, error, executionInfo }) => {
  if (error) {
    console.error("Background notification task error:", error);
    return;
  }
  if (data) {
    const { notification } = data;
    if (notification && notification.request && notification.request.trigger && notification.request.trigger.type === 'push') {
      const payload = notification.request.trigger.remoteMessage?.data;
      if (payload && payload.type === 'call.invite') {
        const { IncomingCall } = NativeModules;
        if (IncomingCall) {
          IncomingCall.show(
            payload.callId || 'unknown',
            payload.callerName || 'Someone',
            payload.isVideo === 'true' || payload.isVideo === true ? 'video' : 'audio',
            'direct', // or 'channel'
            'BlissWork'
          );
        }
      }
    }
  }
});

Notifications.registerTaskAsync(BACKGROUND_NOTIFICATION_TASK);

// Reply / Mark as read buttons on a chat notification (android/.../ChatActionService.kt). Registered at
// module load so it also exists when the OS had closed the app and the service boots the bundle.
AppRegistry.registerHeadlessTask('ChatNotificationAction', () => chatNotificationActionTask);
 
// Expo ka entry point
registerRootComponent(App);

// Android launcher quick actions (long-press the app icon): rendered by QuickActionActivity only —
// a small root with no navigation stack, separate from "main" above. See src/quick/QuickRoot.tsx.
AppRegistry.registerComponent('quick', () => QuickRoot);