import type { ChatStickyHost, FileSink, MeetingWindowStatus, RtcTransport, ServerEvent } from "@taskboard/app";
import type { PinResult, WsEventMeta, WsStatus } from "@taskboard/shared";

declare global {
  interface Window {
    taskboard: {
      isMeetingWindow: boolean;
      openMeetingWindow: (callId: string, media?: "video" | "voice") => void;
      pushMeetingWindowStatus: (status: MeetingWindowStatus) => void;
      onMeetingWindowStatus: (cb: (status: MeetingWindowStatus) => void) => () => void;
      onMeetingWindowClosed: (cb: (callId: string) => void) => () => void;
      hangUpMeetingWindow: (callId: string) => void;
      setToken: (t: string | null) => void;
      getRefreshToken: () => Promise<string | null>;
      setRefreshToken: (t: string | null) => void;
      pinTask: (taskId: string) => Promise<PinResult>;
      listPinned: () => Promise<string[]>;
      onWsEvent: (cb: (e: ServerEvent, meta?: WsEventMeta) => void) => () => void;
      onWsStatus: (cb: (status: WsStatus) => void) => () => void;
      onTokenRequest: (cb: () => void) => () => void;
      onInviteDeepLink: (cb: (token: string) => void) => () => void;
      onMeetingDeepLink: (cb: (token: string) => void) => () => void;
      onNotificationClick: (cb: (click: { notificationId: string; path: string | null }) => void) => () => void;
      onTaskChatOpen: (cb: (open: { taskId: string }) => void) => () => void;
      /** macOS-only: fires when the user picks "Preferences…" (Cmd+,) from the app menu. */
      onOpenSettings: (cb: () => void) => () => void;
      showMeetingInvitePopup: (
        callId: string,
        title: string,
        organizer: string,
        adhoc?: boolean,
        media?: "video" | "voice",
        ringing?: boolean,
      ) => void;
      dismissMeetingInvitePopup: (callId: string) => void;
      onMeetingInviteAction: (cb: (callId: string, media: "video" | "voice") => void) => () => void;
      windowControlsSide: "left" | "right";
      setTitleBarTheme: (theme: { color: string; symbolColor: string }) => void;
      syncTitleBarZoom: () => void;
      openExternal: (url: string) => void;
      openBillingHandover: (url: string) => void;
      openAttachment: (url: string, fileName: string) => Promise<{ ok: boolean; error?: string }>;
      hasPreciseLocation: () => Promise<boolean>;
      /** The main process owns idle/active accounting on this platform. */
      osActivityTracking: boolean;
      drainActivitySpans: (final?: boolean) => Promise<unknown>;
      setActivityCapture: (enabled: boolean) => Promise<void>;
      /** Absent where the OS idle counter is not trustworthy (Linux). */
      readOsInput?: () => Promise<unknown>;
      activityPlatform: "windows" | "macos" | "linux";
      /** Absent on platforms with no OS location-privacy page (Linux). */
      openLocationSettings?: () => Promise<boolean>;
      /** Absent on platforms with no OS camera/microphone-privacy page (Linux). */
      openCameraSettings?: () => Promise<boolean>;
      openMicrophoneSettings?: () => Promise<boolean>;
      /** Main is about to quit; call the returned unsubscribe or notifyQuitReady
       *  once cleanup is done. See PlatformConfig.onBeforeQuit. */
      onBeforeQuit: (cb: () => void) => () => void;
      notifyQuitReady: () => void;
      onBeforeWindowClose: (cb: () => void) => () => void;
      notifyWindowCloseReady: () => void;
      onScreenshotBlocked: (
        cb: (info: { chord: string; recorded: boolean }) => void,
      ) => () => void;
      appVersion: () => Promise<string>;
      checkForUpdates: () => Promise<{
        status: "checking" | "available" | "up-to-date" | "downloading" | "unsupported" | "error";
        version?: string;
        message?: string;
      }>;
      onUpdateCheckFailed: (cb: (message: string) => void) => () => void;
      locale: {
        setLocale: (locale: string) => Promise<void>;
      };
      notifications: {
        getDesktopEnabled: () => Promise<boolean>;
        setDesktopEnabled: (enabled: boolean) => Promise<void>;
        showIncomingCall: (caller: string, media: "audio" | "video") => void;
        closeIncomingCall: () => void;
        onIncomingCallAction: (cb: (action: "accept" | "reject") => void) => () => void;
      };
      screenshotProtection: {
        getEnabled: () => Promise<boolean>;
        setEnabled: (enabled: boolean) => Promise<void>;
      };
      rtc: RtcTransport;
      fileSink: FileSink;
      hash: {
        update: (id: string, data: ArrayBuffer) => Promise<void>;
        digest: (id: string) => Promise<string>;
      };
    };
    /** Pinned-chat bridge, exposed by the same preload. Surfaced to the shared
     *  app through PlatformConfig.chatSticky rather than read off window there. */
    chatSticky?: ChatStickyHost;
  }
}
