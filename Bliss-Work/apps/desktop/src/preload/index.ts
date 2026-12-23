import { contextBridge } from "electron";
import {
  isMeetingWindow,
  openMeetingWindow,
  pushMeetingWindowStatus,
  onMeetingWindowStatus,
  onMeetingWindowClosed,
  hangUpMeetingWindow,
  showMeetingInvitePopup,
  dismissMeetingInvitePopup,
  onMeetingInviteAction,
  onMeetingInviteDeclined,
} from "./preload-meeting";
import { setToken, getRefreshToken, setRefreshToken, onTokenRequest } from "./preload-auth";
import { onWsEvent, onWsStatus, rtc } from "./preload-realtime";
import {
  onInviteDeepLink,
  onMeetingDeepLink,
  onNotificationClick,
  onTaskChatOpen,
  onOpenSettings,
} from "./preload-navigation";
import { windowControlsSide, setTitleBarTheme, syncTitleBarZoom } from "./preload-window-chrome";
import { openExternal, openBillingHandover, openAttachment } from "./preload-shell";
import {
  hasPreciseLocation,
  openLocationSettings,
  osActivityTracking,
  drainActivitySpans,
  setActivityCapture,
  readOsInput,
  activityPlatform,
  openCameraSettings,
  openMicrophoneSettings,
} from "./preload-permissions";
import { appVersion, checkForUpdates, onUpdateCheckFailed, locale } from "./preload-app-info";
import { onBeforeQuit, notifyQuitReady, onBeforeWindowClose, notifyWindowCloseReady } from "./preload-lifecycle";
import { onScreenshotBlocked, screenshotProtection } from "./preload-security";
import { fileSink, hash } from "./preload-file-transfer";
import { pinTask, listPinned } from "./preload-task-pin";
import { notifications } from "./preload-notifications";
import "./preload-chat-sticky";

export type { ChatStickyBridge } from "./preload-chat-sticky";

/**
 * Main-window preload. Exposes a fixed, typed surface on window.taskboard.
 * The renderer's event source is fed from the utilityProcess via "ws:event".
 *
 * Each domain lives in its own sibling preload-*.ts module and is composed
 * here; this file only assembles the public shape and registers it.
 */
const api = {
  isMeetingWindow,
  openMeetingWindow,
  pushMeetingWindowStatus,
  onMeetingWindowStatus,
  onMeetingWindowClosed,
  hangUpMeetingWindow,

  setToken,

  pinTask,
  listPinned,

  onWsEvent,
  onWsStatus,

  getRefreshToken,
  setRefreshToken,
  onTokenRequest,

  onInviteDeepLink,
  onMeetingDeepLink,
  onNotificationClick,
  onTaskChatOpen,
  onOpenSettings,

  windowControlsSide,
  setTitleBarTheme,
  syncTitleBarZoom,

  openExternal,
  openBillingHandover,
  openAttachment,

  hasPreciseLocation,
  openLocationSettings,

  osActivityTracking,
  drainActivitySpans,
  setActivityCapture,
  readOsInput,
  activityPlatform,

  openCameraSettings,
  openMicrophoneSettings,

  onBeforeQuit,
  notifyQuitReady,

  onBeforeWindowClose,
  notifyWindowCloseReady,

  onScreenshotBlocked,

  showMeetingInvitePopup,
  dismissMeetingInvitePopup,
  onMeetingInviteAction,
  onMeetingInviteDeclined,

  rtc,
  fileSink,

  appVersion,
  checkForUpdates,
  onUpdateCheckFailed,

  locale,
  notifications,
  screenshotProtection,
  hash,
};

contextBridge.exposeInMainWorld("taskboard", api);
export type TaskboardBridge = typeof api;
