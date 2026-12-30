# Mobile OTA — EAS Update configuration, runtime compatibility and version management

Audience: release engineers and mobile developers deciding whether a change can ship over the air and how channels and
runtime versions are set up. Purpose: the as-built EAS Update configuration, the runtime-version policy and guard, the
classification of OTA-safe vs Store-build changes, the mandatory-update behaviour, and rollback mechanisms.

Status: **configured in source; never exercised against Expo.** No `eas` command was run, no update was published
(2026-12-07). Re-checked against the tree 2026-12-30: manifest/plist/`app.json`/`eas.json`/`package.json` values below still
match; behaviour against Expo remains **Unverified**.

## 1. What was changed (all under `apps/mobile`)

| File | Change |
|---|---|
| `package.json` / root `package-lock.json` | `expo-updates ~57.0.26`, `expo-application ~57.0.3` (lock resolves 57.0.29 / 57.0.3). Lock-only edit (`npm --package-lock-only`) on 2026-12-07; `node_modules/expo-updates` 57.0.29 is present at the monorepo root as of 2026-12-30 |
| `android/app/src/main/AndroidManifest.xml` | `expo.modules.updates.ENABLED=true`; `EXPO_UPDATE_URL=https://u.expo.dev/<projectId>`; `EXPO_RUNTIME_VERSION=string:1`. `EXPO_UPDATES_CHECK_ON_LAUNCH=ALWAYS` and `EXPO_UPDATES_LAUNCH_WAIT_MS=0` kept |
| `ios/BlissWorkMobile/Supporting/Expo.plist` | `EXUpdatesEnabled=true`; `EXUpdatesURL`; `EXUpdatesRuntimeVersion=1` |
| `app.json` | `runtimeVersion: "1"`, `updates.url`, `checkAutomatically: ON_LOAD`, `fallbackToCacheTimeout: 0`. Kept equal to the native files by a test (bare projects read native files at build time) |
| `eas.json` | `channel` on each build profile: `development`, `preview`, `production` |
| `ota/runtime-baseline.json`, `scripts/otaRuntimeGuard.js` | Native-change guard (§3) |

Android gradle plugin (`expo-updates-gradle-plugin`) and the iOS "Generate updates resources" build phase are applied by Expo
autolinking (`expo-module.config.json` of the package). **Not verified**: needs `pod install` (macOS) and a Gradle build.
Native update behaviour: checks at launch, applies a downloaded bundle on the next cold start, anti-bricking left enabled (a test
fails if it is disabled). In-app update manager and "Restart now" UX: `MOBILE_OTA_IMPLEMENTATION.md` §3.

## 2. Channels

| Channel | Build profile | Purpose |
|---|---|---|
| `development` | `development` (dev client, internal) | Engineers |
| `preview` | `preview` (internal distribution) | QA / testers. **Every release-candidate update goes here first** |
| `production` | `production` | Store builds. Only `eas update --channel production` reaches users; this was **never run** |

The channel is **not** hard-coded in native files (a test asserts no `requestHeaders`). EAS Build injects it from the profile,
so a binary can only ever listen to the channel of the profile it was built with. `production` is isolated from the other two
by construction and by `otaConfig.test.js`.

## 3. Runtime-version policy: explicit literal, guarded

Chosen: a **literal string** (`"1"`), identical in AndroidManifest, Expo.plist and `app.json`.

Why not `fingerprint`: it needs a native build to resolve and cannot be verified in this environment; a wrong policy fails
*silently in production*. Why a literal is acceptable: its weakness (forgetting to bump it after a native change) is closed by
`scripts/otaRuntimeGuard.js`, which records in `ota/runtime-baseline.json` the lock-resolved version of every native-impacting
dependency (24 `native`, 14 `jsOnly` recorded; verified 2026-12-30) plus a SHA-256 over the native project files
(`nativeFilesSha256`). `npx jest ota` fails when either drifts, naming the dependency. Every `dependency` of `apps/mobile` must be
classified `native` or `jsOnly` (unclassified fails; native is the safe default). A hash of native files is checked, **not** the
full Expo fingerprint — a deliberate, documented trade-off.

Operating rules:
1. Native change ⇒ bump the runtime string in all three files ⇒ new Store build ⇒ `node scripts/otaRuntimeGuard.js --write` ⇒ review the diff.
2. JS/asset-only change ⇒ nothing to bump; publish an update to `preview`.
3. Never reuse a runtime version for a binary that differs natively.
4. Regenerating the baseline *without* a bump is a deliberate, reviewable decision (e.g. a test-only dependency reclassified).

Runtime strings must match `^[A-Za-z0-9][A-Za-z0-9._-]{0,39}$` (also what the backend accepts).

**Runtime-bump procedure:** (1) make the native change; (2) `npx jest ota` fails and names what drifted; (3) bump `"1"` → `"2"`
in `AndroidManifest.xml` (`string:2`), `Expo.plist`, `app.json`; (4) `node scripts/otaRuntimeGuard.js --write`, review the baseline
diff; (5) build, test on devices, submit to the Stores; (6) publish updates for runtime `2` only to `preview` first; (7) keep
runtime `1` accepted until its users are gone, then optionally restrict it via the runtime allow-list.

What the unit tests prove: files are mutually consistent; channels isolated; no credentials in committed config; the guard
detects drift. They do **not** prove that `expo-updates` serves, downloads, verifies or applies an update, that Gradle/Xcode
produce the embedded manifest, or that a mismatched runtime is refused by the server. Those need the runbook checklist
(`MOBILE_OTA_OPERATIONS_RUNBOOK.md` §9).

## 4. Four different "versions" — never conflate them

| Name | What it identifies | Where it lives | Changes when | Used for |
|---|---|---|---|---|
| **Native app version** | The Store build users see (`versionName` 0.1.0 / `CFBundleShortVersionString` 0.1.0) | AndroidManifest/gradle, Info.plist | every Store release | Minimum/recommended **version policy**, "update the app" prompts. Sent as `?version=` |
| **Build number** | Store upload counter (`versionCode` / `CFBundleVersion`; `appVersionSource: remote` in EAS) | EAS remote / native | every upload | Store bookkeeping only. Never sent |
| **Runtime version** | "Which JS bundles can this binary run" — the native contract | `EXPO_RUNTIME_VERSION`, `EXUpdatesRuntimeVersion`, `app.json` (all `"1"`) | **only** when native code/config changes | EAS Update compatibility (Expo only serves an update whose runtime equals the binary's) and the optional **runtime allow-list**. Sent as `?runtime=` |
| **EAS update id** | One published JS bundle | Expo | every `eas update` | Nothing in BlissWork logic. Diagnostics only (`describe()`); never sent to the backend |
| **Config schema version** | Shape of the remote-config payload (`schemaVersion: 1`) | backend + client | rare, backwards-compatible | Client sends the highest it understands; an unsupported one is refused (400) / ignored by the client |

Rule of thumb: *EAS update id moves daily, runtime version moves with native changes, native version moves with Store releases.*

## 5. Which changes can ship over the air?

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
- Fonts or other assets linked natively rather than bundled by Metro (the theme notes Inter is "linked per-platform"): treat as native.
- `patch-native-deps.js` changes.
- Bundle identifiers, signing, `app.json` native-affecting fields.

**Gray areas — decide with the guard**
- A JS change that starts calling a *new method* of an existing native module that the installed binary does not have ⇒ treat as native (bump). An update that calls a missing native method crashes the screen; the server cannot know.
- JS that depends on a newer version of a native module's JS API than the binary's native half ⇒ bump.

## 6. Compatibility rules enforced

1. Expo serves an update only to binaries with an **equal runtime version** (library/server behaviour; configured here, not verified live).
2. The runtime guard fails CI/tests on undeclared native drift (`otaConfig.test.js`).
3. The backend can additionally list **accepted runtimes** per platform (`supportedRuntimeVersions`); a binary on an unlisted
   runtime is treated as below the minimum (`update_available`, or `update_required` when `restrict`). Use it to retire a
   runtime *after* its users have moved.
4. Unknown version/runtime ⇒ never restricted.

## 7. Mandatory Store update behaviour

| Situation | What the user sees | Can they keep working? |
|---|---|---|
| Version/runtime fine | nothing | yes |
| Below recommended | dismissible banner "A newer version is available in the app store" (+ store button if a valid https store URL is configured) | yes |
| Below minimum, `notify` | same banner | yes |
| Runtime not on allow-list, `notify` | same banner | yes |
| Below minimum or runtime not accepted, `restrict` | full-screen "Update BlissWork to continue": operator message, current version, **Open the store page**, *I've updated, check again*, **Sign out** | no, until updated; sign-out and re-check stay available |
| Version/runtime unknown or no config (offline, expired, corrupt cache) | nothing | yes (never lock out on missing data) |
| New EAS update downloaded | banner "An update is ready — Restart now / Later" | yes; restart refused with an explanation while a call/meeting/upload is active |

The gate is a UI control for a build the operator has chosen to retire. It is **not** a security boundary — an old binary or a
modified client can still call the API (`MOBILE_OTA_SECURITY.md` §3). Store host allow-list: Android Google Play only
(`play.google.com`); iOS App Store only (`apps.apple.com`, `itunes.apple.com`).

## 8. Rollback (Expo-supported mechanisms)

- Return a channel to a previous update: republish the last known-good update group to that channel (`eas update:republish`), or use `eas update:rollback`.
- Return a channel to the **embedded** bundle: `eas update:roll-back-to-embedded`. The client surfaces `isRollBackToEmbedded` (banner text "A fix is ready to install").
- **Command names and flags change between `eas-cli` versions and were not run here** — confirm with `eas update --help` for the installed CLI before an incident, and rehearse on `preview`.
- `expo-updates` also falls back automatically if a launch of a new update crashes (error recovery); library behaviour, not verified here.
- Config (flags, kill switches) rolls back separately, in the admin console, and **does not need an app update**. For an incident the fastest lever is a kill switch, then an EAS rollback.

## 9. Credentials

None are stored. EAS authentication (`eas login` / `EXPO_TOKEN`) belongs to the release engineer's environment or CI secrets,
never the repo (never place `EXPO_TOKEN` in committed `.env*` files). Store submission credentials were not touched.

## Related documentation

* `MOBILE_OTA_OPERATIONS_RUNBOOK.md` (procedures, checklist) · `MOBILE_OTA_IMPLEMENTATION.md` · `MOBILE_OTA_SECURITY.md` (§4 EAS risks,
  code signing) · `MOBILE_OTA_API_CONTRACT.md` (`runtime` parameter, version verdict).
* **Former documents** (tracked; `git show 275ae9a5:Bliss-Work/docs/mobile-ota/<name>`): `MOBILE_OTA_RUNTIME_COMPATIBILITY.md`
  (merged as §4–§7; `MOBILE_OTA_SECURITY.md` cites its "§2 gray areas" — now §5).

Last verified 2026-12-30 (manifest/plist/app.json/eas.json/package.json values and baseline counts against the tree).
