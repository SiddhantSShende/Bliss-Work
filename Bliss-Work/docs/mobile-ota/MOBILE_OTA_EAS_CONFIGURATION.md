# Mobile OTA — EAS Update configuration

Status: **configured in source; never exercised against Expo.** No `eas` command was run, no update was published (see `MOBILE_OTA_COMPLETION_REPORT.md` §M).

## 1. What was changed (all under `apps/mobile`)
| File | Change |
|---|---|
| `package.json` / root `package-lock.json` | `expo-updates ~57.0.26`, `expo-application ~57.0.3` (lock resolves 57.0.29 / 57.0.3). Lock-only edit (`npm --package-lock-only`); `node_modules` was not touched. |
| `android/app/src/main/AndroidManifest.xml` | `expo.modules.updates.ENABLED=true`; `EXPO_UPDATE_URL=https://u.expo.dev/<projectId>`; `EXPO_RUNTIME_VERSION=string:1`. `CHECK_ON_LAUNCH=ALWAYS` and `LAUNCH_WAIT_MS=0` kept. |
| `ios/BlissWorkMobile/Supporting/Expo.plist` | `EXUpdatesEnabled=true`; `EXUpdatesURL`; `EXUpdatesRuntimeVersion=1`. |
| `app.json` | `runtimeVersion: "1"`, `updates.url`, `checkAutomatically: ON_LOAD`, `fallbackToCacheTimeout: 0`. Kept equal to the native files by a test (bare projects read native files at build time). |
| `eas.json` | `channel` on each build profile: `development`, `preview`, `production`. |
| `ota/runtime-baseline.json`, `scripts/otaRuntimeGuard.js` | Native-change guard (§3). |

Android gradle plugin (`expo-updates-gradle-plugin`) and the iOS "Generate updates resources" build phase are applied by Expo autolinking (`expo-module.config.json` of the package). **Not verified**: needs `pod install` (macOS) and a Gradle build.

## 2. Channels
| Channel | Build profile | Purpose |
|---|---|---|
| `development` | `development` (dev client, internal) | Engineers. |
| `preview` | `preview` (internal distribution) | QA / testers. **Every release candidate update goes here first.** |
| `production` | `production` | Store builds. Only `eas update --channel production` reaches users; this was **never run**. |

The channel is **not** hard-coded in native files (a test asserts no `requestHeaders`). EAS Build injects it from the profile, so a binary can only ever listen to the channel of the profile it was built with. `production` is isolated from the other two by construction and by `otaConfig.test.js`.

## 3. Runtime-version policy: explicit literal, guarded
Chosen: a **literal string** (`"1"`), identical in AndroidManifest, Expo.plist and app.json.

Why not `fingerprint`: it needs a native build to resolve and cannot be verified in this environment; a wrong policy fails *silently in production*. Why a literal is acceptable: its weakness (forgetting to bump it after a native change) is closed by `scripts/otaRuntimeGuard.js`, which records in `ota/runtime-baseline.json` the lock-resolved version of every native-impacting dependency plus a SHA-256 over the native project files. `npx jest ota` fails when either drifts, naming the dependency. Every `dependency` of `apps/mobile` must be classified `native` or `jsOnly` (unclassified fails; native is the safe default).

Operating rules:
1. Native change ⇒ bump the runtime string in all three files ⇒ new Store build ⇒ `node scripts/otaRuntimeGuard.js --write` ⇒ review the diff.
2. JS/asset-only change ⇒ nothing to bump; publish an update to `preview`.
3. Never reuse a runtime version for a binary that differs natively.
4. Regenerating the baseline *without* a bump is a deliberate, reviewable decision (e.g. a test-only dependency reclassified).
Runtime strings must match `^[A-Za-z0-9][A-Za-z0-9._-]{0,39}$` (also what the backend accepts).

## 4. What the unit tests prove — and do not
Prove: files are mutually consistent; channels isolated; no credentials in committed config; the guard detects drift.
Do **not** prove: that `expo-updates` serves, downloads, verifies or applies an update; that Gradle/Xcode produce the embedded manifest; that a mismatched runtime is refused by the server. Those need the checklist in `MOBILE_OTA_RELEASE_CHECKLIST.md`.

## 5. Rollback (Expo-supported mechanisms)
- Return a channel to a previous update: republish the last known-good update group to that channel (`eas update:republish`), or use `eas update:rollback`.
- Return a channel to the **embedded** bundle: `eas update:roll-back-to-embedded`. The client surfaces `isRollBackToEmbedded` (banner text "A fix is ready to install").
- **Command names and flags change between `eas-cli` versions and were not run here** — confirm with `eas update --help` for the installed CLI before an incident, and rehearse on `preview`.
- `expo-updates` also falls back automatically if a launch of a new update crashes (error recovery); this is library behaviour, not verified here.
- Config (flags, kill switches) rolls back separately, in the admin console, and **does not need an app update**. For an incident the fastest lever is a kill switch, then an EAS rollback.
See `MOBILE_OTA_OPERATIONS_RUNBOOK.md`.

## 6. Credentials
None are stored. EAS authentication (`eas login` / `EXPO_TOKEN`) belongs to the release engineer's environment or CI secrets, never the repo. Store submission credentials were not touched.
