# Mobile OTA — runtime compatibility and version management

## 1. Four different "versions" — never conflate them
| Name | What it identifies | Where it lives | Changes when | Used for |
|---|---|---|---|---|
| **Native app version** | The Store build users see (`versionName` 0.1.0 / `CFBundleShortVersionString` 0.1.0) | AndroidManifest/gradle, Info.plist | every Store release | Minimum/recommended **version policy**, "update the app" prompts. Sent as `?version=`. |
| **Build number** | Store upload counter (`versionCode` / `CFBundleVersion`; `appVersionSource: remote` in EAS) | EAS remote / native | every upload | Store bookkeeping only. Never sent. |
| **Runtime version** | "Which JS bundles can this binary run" — the native contract | `EXPO_RUNTIME_VERSION`, `EXUpdatesRuntimeVersion`, `app.json` (all `"1"`) | **only** when native code/config changes | EAS Update compatibility (Expo only serves an update whose runtime equals the binary's) and the optional **runtime allow-list**. Sent as `?runtime=`. |
| **EAS update id** | One published JS bundle | Expo | every `eas update` | Nothing in BlissWork logic. Diagnostics only (`describe()`); never sent to the backend. |
| **Config schema version** | Shape of the remote-config payload (`schemaVersion: 1`) | backend + client | rare, backwards-compatible | Client sends the highest it understands; an unsupported one is refused (400) / ignored by the client. |

Rule of thumb: *EAS update id moves daily, runtime version moves with native changes, native version moves with Store releases.*

## 2. Which changes can ship over the air?
Classification uses the real dependency set (`apps/mobile/ota/runtime-baseline.json`).

**EAS-compatible (JS/asset only) — no runtime bump**
- Screens, navigation structure, hooks, React Query usage, strings, theme/colours, layout, business logic in `apps/mobile/src`.
- Changes in `@taskboard/app` / `@taskboard/shared` consumed by mobile.
- Pure-JS dependency changes: `@react-navigation/*`, `@tanstack/react-query`, `livekit-client` (**only** if it stays API-compatible with the installed `@livekit/react-native(-webrtc)` natives), `lucide-react-native`, `qrcode`, `uuid`, `buffer`, `react-native-image-viewing`, Metro/Babel config that changes JS output only.
- Images/other assets that are `require`d from JS (bundled by Metro).
- Remote configuration (flags, kill switches, announcements, version policy) — no app update at all.

**Requires a Store build — bump the runtime**
- Any dependency listed `native` in the baseline: `react`, `react-native`, `expo*` (incl. `expo-updates`), `@livekit/react-native`, `@livekit/react-native-webrtc`, `react-native-keychain`, `react-native-screens`, `react-native-safe-area-context`, `react-native-svg`, `react-native-webview`, `react-native-get-random-values`, async-storage, cookie-manager, notifications, task-manager, quick-actions, location, image/document pickers, blur, gradient, clipboard, application. **Adding** a package: native until proven otherwise (the guard forces the decision).
- Expo SDK / React Native / Hermes upgrade; New Architecture flags; Gradle/AGP/Podfile/`Podfile.properties.json` changes.
- `AndroidManifest.xml`, `Info.plist`, entitlements, permissions, intent filters / URL schemes (`blisswork://`), `google-services.json`/FCM setup, foreground-service types, app icon, splash, launcher shortcuts, notification icons/colours (`res/`), native sources (`MainApplication.kt`, `AppDelegate.swift`, `QuickActionActivity`, `IncomingCallReceiver`).
- Fonts or other assets that are linked natively rather than bundled by Metro (the theme notes Inter is "linked per-platform"): treat as native.
- `patch-native-deps.js` changes.
- Bundle identifiers, signing, `app.json` native-affecting fields.

**Gray areas — decide with the guard**
- A JS change that starts calling a *new method* of an existing native module that the installed binary does not have ⇒ treat as native (bump). An update that calls a missing native method crashes the screen; the server cannot know.
- JS that depends on a newer version of a native module's JS API than the binary's native half ⇒ bump.

## 3. Compatibility rules enforced
1. Expo serves an update only to binaries with an **equal runtime version** (library/server behaviour; configured here, not verified live).
2. The runtime guard fails CI/tests on undeclared native drift (`otaConfig.test.js`).
3. The backend can additionally list **accepted runtimes** per platform; a binary on an unlisted runtime is treated as below the minimum (`update_available`, or `update_required` when `restrict`). Use it to retire a runtime *after* its users have moved.
4. Unknown version/runtime ⇒ never restricted.

## 4. Mandatory Store update behaviour
| Situation | What the user sees | Can they keep working? |
|---|---|---|
| Version/runtime fine | nothing | yes |
| Below recommended | dismissible banner "A newer version is available in the app store" (+ store button if a valid https store URL is configured) | yes |
| Below minimum, `notify` | same banner | yes |
| Runtime not on allow-list, `notify` | same banner | yes |
| Below minimum or runtime not accepted, `restrict` | full-screen "Update BlissWork to continue": operator message, current version, **Open the store page**, *I've updated, check again*, **Sign out** | no, until updated; sign-out and re-check stay available |
| Version/runtime unknown or no config (offline, expired, corrupt cache) | nothing | yes (never lock out on missing data) |
| New EAS update downloaded | banner "An update is ready — Restart now / Later" | yes; restart refused with an explanation while a call/meeting/upload is active |
Remember: the gate is a UI control for a build the operator has chosen to retire. It is **not** a security boundary — an old binary or a modified client can still call the API (see `MOBILE_OTA_SECURITY.md`).

## 5. Runtime-bump procedure (summary)
1. Make the native change. 2. `npx jest ota` fails and names what drifted. 3. Bump `"1"` → `"2"` in `AndroidManifest.xml`, `Expo.plist`, `app.json`. 4. `node scripts/otaRuntimeGuard.js --write`, review the baseline diff. 5. Build, test on devices, submit to the Stores. 6. Publish updates for runtime `2` only to `preview` first. 7. Keep runtime `1` accepted until its users are gone; then optionally restrict it via the runtime allow-list.
