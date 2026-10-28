# iOS build notes

The iOS target is the same React Native app as Android (`../src`, one JS codebase, one
API client in `@taskboard/shared`). Only native config and three small native pieces are
iOS-specific. Nothing here talks to a different backend.

## First build (needs a Mac with Xcode)

```sh
cd apps/mobile
npm install            # repo root first if node_modules is missing
cd ios && pod install  # generates Pods/ (gitignored) and Podfile.lock (commit it)
cd .. && npx expo run:ios            # simulator
npx expo run:ios --device            # physical device (needed to test push, camera and microphone)
```

In Xcode, once: set **Signing & Capabilities → Team**, and add the **Push Notifications**
capability (the entitlement file already carries `aps-environment`).

## iOS-specific pieces

| File | Purpose |
| --- | --- |
| `BlissWorkMobile/Info.plist` | `blisswork://` URL scheme, `remote-notification` + `audio` background modes, portrait only, camera/mic/photos/location usage strings |
| `BlissWorkMobile/BlissWorkMobile.entitlements` | `aps-environment` (APNs) |
| `BlissWorkMobile/PrivacyInfo.xcprivacy` | App Store privacy manifest (restored from `../ios_backup`) |
| `BlissWorkMobile/ScreenSecurityModule.m` | Screenshot **detection** (see limits) → JS `screenSecurity.onAttempt` |
| `BlissWorkMobile/IncomingCallModule.m` | Foreground ring for incoming calls → JS `incomingCallNative.startRingtone` |
| `../App.tsx` | Mirrors the app's Light/Dark choice onto iOS system UI (alerts, pickers, keyboard) |

## Push notifications

The app registers an **Expo push token** with `platform: "ios"` at
`POST {telemetryBase}/api/v1/telemetry/devices` (same call Android makes). For iOS delivery,
the Expo project (`extra.eas.projectId` in `app.json`) needs an APNs key uploaded
(`eas credentials`), and the backend's sender must deliver to that token through Expo's push
service. The backend source is not in this checkout, so this has not been confirmed.

## Known iOS limits (by design of the platform or of this change)

- **Screenshots cannot be blocked** on iOS; they are detected after the fact and reported into
  the open chat/channel the same way Android reports them. Screen recording is not detected.
- **Incoming calls** ring in-app while open, and as a normal notification (Accept/Decline) when
  backgrounded. A killed/suspended app cannot ring like a phone call: that needs CallKit + a
  server-sent VoIP (PushKit) push, which the backend does not send.
- **Meeting screen share** is off on iOS (needs a ReplayKit broadcast extension).
- **Meeting Picture-in-Picture** is Android-only.
