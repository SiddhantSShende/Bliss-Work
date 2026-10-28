# Android push notifications (FCM)

Provider: **Firebase Cloud Messaging, sent directly by notification-svc** (HTTP v1). The app does
*not* use Expo Push; `getDevicePushTokenAsync()` returns the raw FCM token.

```
message saved → messaging-svc event (Kafka) → notification-svc consumer
  → notification row committed → push.Dispatcher (async, 4 workers, 1 retry)
  → FCM v1 → Google Play services on the phone → system tray (app may be dead)
```

## One-time setup (both halves must come from the SAME Firebase project)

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

## What is guaranteed vs. up to Android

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

## Payload

`notification` block (title = sender name for DMs, `#channel` for channels; body = preview) +
`data` (`type=push`, `kind`, `conversationId`/`channelId`, `messageId`, `senderId`, `senderName`,
`channelName`), `android.priority=HIGH`, `channel_id`. Because a `notification` block is displayed
by the FCM SDK itself, it works with the process dead. In the foreground, `setNotificationHandler`
(`src/calls/notifications.ts`) suppresses chat/channel pushes that the websocket path already announces
and shows every other kind. Tapping routes through `src/push/pushNavigation.ts` (works from cold start).

## Not implemented (no such concept in the product today)

Per-conversation mute, blocked users and a notification-preview privacy toggle do not exist in
messaging-svc / the app settings, so the server cannot honour them. Recipients are always derived
server-side from the event (`Members`, `RecipientID`); the sender is never notified.

## Verifying on a device

```
adb logcat -s ReactNativeJS:V | grep "\[push\]"      # permission → token obtained → registered
psql notificationdb -c "select user_id, device_id, is_active, last_seen_at from device_tokens"
docker logs notification-svc | grep -E "push (sent|send failed)|removed unregistered"   # server → FCM
adb shell dumpsys notification --noredact | grep -A8 com.mayank2109.blissworkmobile       # on phone
```
Test matrix: foreground, background, swiped from Recents, locked screen, after reboot, offline →
online, tap-to-open (cold and warm), permission denied → granted. Record each stage separately.

## Channel rename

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
