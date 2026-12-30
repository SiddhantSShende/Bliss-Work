# BlissWork mobile (React Native)

The Android/iOS client. It talks to the same backend services as the web and desktop apps and shares the API client and
types with them through `packages/shared` (and some logic through `packages/app`).

## Run

From `Bliss-Work/apps/mobile` (install dependencies from the repository root first):

| Command | What it does |
|---|---|
| `npm start` | Start Metro (`react-native start`) |
| `npm run android` | Build and run on an Android device/emulator (`expo run:android`) |
| `npm run ios` | Build and run on an iOS simulator/device (`expo run:ios`; macOS only) |
| `npm run typecheck` · `npm run lint` · `npm test` | `tsc --noEmit`, ESLint, Jest |

`./build-apk.sh` / `build-apk.bat` build an Android **debug** APK in one command; `eas.json` defines the EAS `development`, `preview` and `production` build profiles. The `postinstall` step
runs `scripts/patch-native-deps.js`.

Pointing the app at a backend: the default endpoints are development values that only resolve on an emulator running on
the same machine as the stack. A physical device needs either the hosted backend or a stack reachable on the same LAN —
see the comment in `src/context/appRuntime.ts` and `src/constants/endpoints.ts` (the Android emulator reaches the host as `10.0.2.2`).

## Feature notes

| Note | Covers |
|---|---|
| [Push notifications](#push-notifications-android-fcm) | Android push notifications (FCM) |
| [iOS build notes](#ios-build-notes) | iOS build notes |
| [`src/calls/CALLING.md`](src/calls/CALLING.md) | In-app calling |
| [In-app meetings](#in-app-meetings) | In-app meetings |

Whole-repository documentation: [`../../docs/README.md`](../../docs/README.md). OTA/EAS Update configuration: [`../../docs/mobile-ota/`](../../docs/mobile-ota/).

**Last verified:** 2026-12-30 against the tree: `package.json` scripts and `engines.node >=22.13.0`, `app.json` package id, the source files cited below, notification-svc device endpoints/migration `007_device_tokens.sql`, and the FCM env names in `.env.prod.example`. Nothing was run on a device or emulator; the Android push test matrix and the meeting behaviour below are **Unverified** here.

## Push notifications (Android FCM)

Merged on 2026-11-05 from `apps/mobile/PUSH_NOTIFICATIONS.md`.

Provider: **Firebase Cloud Messaging, sent directly by notification-svc** (HTTP v1). The app does
*not* use Expo Push; `getDevicePushTokenAsync()` returns the raw FCM token.

```
message saved → messaging-svc event (Kafka) → notification-svc consumer
  → notification row committed → push.Dispatcher (async, 4 workers, 1 retry)
  → FCM v1 → Google Play services on the phone → system tray (app may be dead)
```

### One-time setup (both halves must come from the SAME Firebase project)

1. Firebase console → add an Android app with package `com.mayank2109.blissworkmobile`.
2. Download **google-services.json** → `apps/mobile/android/app/google-services.json`
   (public client config; the Gradle build applies the Google Services plugin only if it exists and
   prints a warning if it does not). Without it `FirebaseApp` never initialises, the app cannot get a
   token and **nothing is registered** (the log shows `[push] token unavailable`).
3. Firebase console → Project settings → Service accounts → *Generate new private key*. Put it in
   `.env.prod` as `FCM_SERVICE_ACCOUNT_JSON=$(base64 -w0 key.json)` (or mount a file and set
   `FCM_SERVICE_ACCOUNT_FILE`). Never commit it or put it in the app. Enable the *Firebase Cloud
   Messaging API (V1)* for that project.
4. Deploy notification-svc (migration `007_device_tokens.sql` runs on startup). Startup log must say
   `mobile push enabled fcmProject=<id>`; `mobile push disabled` means the key is missing.
5. Rebuild the APK (`cd android && ./gradlew assembleRelease`).

### What is guaranteed vs. up to Android

* Heads-up banner, sound and lock-screen content are controlled by the **channel** (`messages`,
  HIGH, sound, vibration) and by the user's system settings. Android never lets an app raise an
  existing channel's importance: if a phone got a channel created low by an old build, use
  *Settings → Apps → BlissWork → Notifications → Messages* (or clear app data / reinstall). That is
  why `tasks` became `tasks-v2` and `general` became `general-v2`.
* **Force-stop**: after *Settings → Force stop* (or swiping away on some OEMs) Android blocks every
  FCM delivery to the app until the user opens it again. This is OS behaviour and cannot be fixed in
  code. A plain swipe from Recents on stock Android does *not* force-stop, so pushes still arrive.
* **Battery savers** (Xiaomi, Oppo/Realme, Vivo, Huawei, OnePlus, Samsung "sleeping apps") can kill
  the app and block FCM. Tell testers to set BlissWork to *Unrestricted* battery and enable autostart.
* Android 13+: notifications need the `POST_NOTIFICATIONS` runtime permission. If denied, the
  backend still accepts the push, FCM still reports success, and **the phone shows nothing**.
* A `200` from FCM means *Google accepted the message*, not that the phone showed it.

### Payload

`notification` block (title = sender name for DMs, `#channel` for channels; body = preview) +
`data` (`type=push`, `kind`, `conversationId`/`channelId`, `messageId`, `senderId`, `senderName`,
`channelName`), `android.priority=HIGH`, `channel_id`. Because a `notification` block is displayed
by the FCM SDK itself, it works with the process dead. In the foreground, `setNotificationHandler`
(`src/calls/notifications.ts`) suppresses chat/channel pushes that the websocket path already announces
and shows every other kind. Tapping routes through `src/push/pushNavigation.ts` (works from cold start).

### Not implemented (no such concept in the product today)

Per-conversation mute, blocked users and a notification-preview privacy toggle do not exist in
messaging-svc / the app settings, so the server cannot honour them. Recipients are always derived
server-side from the event (`Members`, `RecipientID`); the sender is never notified.

### Verifying on a device

```
adb logcat -s ReactNativeJS:V | grep "\[push\]"      # permission → token obtained → registered
psql notificationdb -c "select user_id, device_id, is_active, last_seen_at from device_tokens"
docker logs notification-svc | grep -E "push (sent|send failed)|removed unregistered"   # server → FCM
adb shell dumpsys notification --noredact | grep -A8 com.mayank2109.blissworkmobile       # on phone
```
Test matrix: foreground, background, swiped from Recents, locked screen, after reboot, offline →
online, tap-to-open (cold and warm), permission denied → granted. Record each stage separately.

### Channel rename

A rename writes **no message**. `RenameChannel` (messaging-svc) publishes one `channel.renamed`
event in the same transaction as the name change:

* ws-gateway routes it to the whole roster → every open client refetches the channel list (the
  header reads the live name).
* notification-svc pushes `Channel name updated` / `<actor> renamed "Old" to "New"` to every member
  **except the renamer**. It is *push-only*: no `notifications` row and no `notification.created`
  event, because the client's notification `kind` is a closed enum and an unknown stored kind would
  break the bell on older app builds. Redelivered events are de-duplicated per (event, member).
* Mute is stored per device, so the server cannot apply it. A muted channel's rename push is
  suppressed while the app is open; one that arrives while the app is closed is drawn by Android.
* Old "renamed channel" rows already in a history are left in the database and hidden in the app.

## iOS build notes

Merged on 2026-11-05 from `apps/mobile/ios/IOS.md`.

The iOS target is the same React Native app as Android (`../src`, one JS codebase, one
API client in `@taskboard/shared`). Only native config and three small native pieces are
iOS-specific. Nothing here talks to a different backend.

### First build (needs a Mac with Xcode)

```sh
cd apps/mobile
npm install            # repo root first if node_modules is missing
cd ios && pod install  # generates Pods/ (gitignored) and Podfile.lock (commit it)
cd .. && npx expo run:ios            # simulator
npx expo run:ios --device            # physical device (needed to test push, camera and microphone)
```

In Xcode, once: set **Signing & Capabilities → Team**, and add the **Push Notifications**
capability (the entitlement file already carries `aps-environment`).

### iOS-specific pieces

| File | Purpose |
| --- | --- |
| `BlissWorkMobile/Info.plist` | `blisswork://` URL scheme, `remote-notification` + `audio` background modes, portrait only, camera/mic/photos/location usage strings |
| `BlissWorkMobile/BlissWorkMobile.entitlements` | `aps-environment` (APNs) |
| `BlissWorkMobile/PrivacyInfo.xcprivacy` | App Store privacy manifest (restored from `../ios_backup`) |
| `BlissWorkMobile/ScreenSecurityModule.m` | Screenshot **detection** (see limits) → JS `screenSecurity.onAttempt` |
| `BlissWorkMobile/IncomingCallModule.m` | Foreground ring for incoming calls → JS `incomingCallNative.startRingtone` |
| `../App.tsx` | Mirrors the app's Light/Dark choice onto iOS system UI (alerts, pickers, keyboard) |

### Push notifications

**Corrected 2026-12-30 (the previous text was wrong on three counts):** device registration is `POST /api/v1/devices` on notification-svc (`registerDevice` in `packages/shared/src/api/client.ts`; handler `services/notification-svc/internal/httpapi/httpapi.go`), not `/api/v1/telemetry/devices`. `src/hooks/usePushRegistration.ts` returns early unless `Platform.OS === 'android'` and always registers `platform: 'android'`, using the raw device token (`getDevicePushTokenAsync`), not an Expo push token. notification-svc selects only `platform = 'android'` tokens (`internal/push/store.go`) and sends via FCM only, so **iOS server push is not implemented**: no iOS client registration and no APNs/Expo sender exist in this checkout (the backend source is in this checkout; the earlier "not in this checkout" remark was stale). Status: Not implemented.

### Known iOS limits (by design of the platform or of this change)

- **Screenshots cannot be blocked** on iOS; they are detected after the fact and reported into
  the open chat/channel the same way Android reports them. Screen recording is not detected.
- **Incoming calls** ring in-app while open, and as a normal notification (Accept/Decline) when
  backgrounded. A killed/suspended app cannot ring like a phone call: that needs CallKit + a
  server-sent VoIP (PushKit) push, which the backend does not send.
- **Meeting screen share** is off on iOS (needs a ReplayKit broadcast extension).
- **Meeting Picture-in-Picture** is Android-only.

## In-app meetings

Merged on 2026-11-05 from `apps/mobile/src/meetings/MEETINGS.md`.

A meeting joins the SAME LiveKit room web/desktop use (`POST /calls/:id/token`,
via `calls/roomController.ts`) and runs entirely inside the app. There is no
browser hand-off anywhere in the meeting path.

### Screens

- `screens/meetings/MeetingDetailScreen.tsx` — hero (title, time, participants, status), **Join Meeting**, meeting id + share-invite (`POST /calls/:id/invites` -> system share sheet), organizer, roster, Add member, Start / Leave / End / Cancel.
- `MeetingRoom.tsx` — the full-screen meeting (mounted by `calls/CallOverlay.tsx` for `joining | waiting | connected | reconnecting`).
- `MeetingStage.tsx` + `layout.ts` — stage (shared screen > pinned > active speaker), grid, 1/2/many participants, portrait/landscape. `layout.ts` is pure and tested.
- `MeetingPanel.tsx` — Chat / Participants / Notes tabs over the live stage.
- `FloatingCall.tsx` + `floatingWindow.ts` (minimized, draggable), `MeetingPip.tsx` (system PiP window), `MeetingOverlays.tsx` (menu, leave dialog), `Glass.tsx` (real blur).

### What each control does

| Control | Real effect |
| --- | --- |
| Mute / Camera | publishes/unpublishes the LiveKit mic/camera track (`roomController.toggleMic/toggleCam`) |
| Share (Android) | `setScreenShareEnabled` -> `getDisplayMedia` -> MediaProjection (consent dialog + foreground service), then `POST /calls/:id/share`; STOP or the system's stop both clean up |
| Members / Add Member | roster from the room; Add member uses `MemberPickerSheet` + `POST /calls/:id/participants` (server rings the newcomer) |
| Chat | data channel (web wire format, `roomData.ts`) + own room-wide messages saved with `saveCallChat`; history read with `callChat`; private messages stay on the wire |
| Notes | same channel; saved with `saveCallNote`, read with `callNotes` |
| End / Leave | `leaveCall` (all), `endCall` (host, "End for everyone") |

`meetingData.ts` (chat/notes store) and `meetingHub.ts` (one per live meeting) are pure and unit-tested with fake transports.

### Minimize and Picture-in-Picture

- Back, or the chevron (the "Minimize call" button on a 1:1 call), **minimizes** a live call in-app: the full screen gives way to `FloatingCall` and the rest of BlissWork is usable while the call continues. It is a different view of the SAME running call; nothing recreates the session, so mic, camera, participants and the elapsed time carry on.
- `FloatingCall` is a small window you can **drag anywhere**: a pill (name, time, mic) for audio, a small video card when someone is on camera or sharing. A tap returns to the full call; a drag (more than a few px) never taps. `floatingWindow.ts` keeps it below the status bar, inside the side insets and above the bottom tab bar, and it is re-fitted on rotation. It remembers where you left it for the session.
- It is **in-app only**. A React Native view cannot float over other apps, and BlissWork deliberately does not request "display over other apps".
- Leaving the app (Home, recents) shrinks the meeting into **Android PiP** (armed while connected: `pip.ts` -> `MeetingPipModule.kt`; API 31+ auto-enter, API 26-30 via `MainActivity.onUserLeaveHint`). A PiP activity keeps its microphone and connection. `meetingUi.ts` mirrors minimized/PiP state; returning restores the full meeting.
- Not done: a foreground service for microphone use when PiP is unavailable/disabled (Android 11+ silences a fully backgrounded app's mic); iOS PiP.

### Blur

Panels, the menu and the leave dialog blur the LIVE stage behind them: the stage
is an expo-blur `BlurTargetView`, each panel's `BlurView` points at it (`Glass.tsx`).
Text and buttons are siblings above the blur, so they stay sharp. Android cannot
capture a video surface in a blur, so video tiles behind a panel are not blurred
(avatars, gradient and tiles without video are).
