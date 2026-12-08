# Mobile OTA — release checklist

Status legend: ☐ not done · ✅ done in this work (static/unit) · every ☐ below **must be done by a person before enabling OTA in production**.

## A. Before the first OTA-enabled Store build
- ✅ Native config, channels, runtime version in source; guard + tests pass (`apps/mobile`: `npx jest`).
- ☐ Review `package-lock.json` diff (expo-updates 57.0.29, 5 transitive expo packages, `@expo/plist` 0.8.2).
- ☐ On a **build host**: `npm ci`; `npx expo-updates` resources generate; Android `./gradlew assembleRelease`; iOS `pod install` (updates `Podfile.lock`) + archive.
- ☐ Confirm the embedded manifest/fingerprint was produced in both binaries and the runtime reads `1`.
- ☐ Decide on **update code signing** (recommended; it is a native change — do it in this build).
- ☐ Auth-svc: resolve migration `0043` start-up blocker; verify `0044` under the real production DB role (FORCE RLS + `app.bypass_rls`); deploy auth-svc **before** the app starts calling `?platform=android|ios` (older servers return 400 → the app keeps defaults, harmless but unconfigured).
- ☐ Decide Store URLs per platform (policy fields stay empty until then).
- ☐ Owner confirms Apple/Google OTA policy is satisfied for the intended use.

## B. Per-update checklist (`preview` first)
- ☐ `node scripts/otaRuntimeGuard.js --check` passes (else it is a native change).
- ☐ `npx jest`, `npx tsc --noEmit` in `apps/mobile`; admin/app tests if shared code changed.
- ☐ `eas update --channel preview` (robot token, CI) — **never** `--channel production` from a laptop.
- ☐ Android device: preview build of the same runtime launches embedded → downloads update → banner "An update is ready" → *Restart now* applies → version/update id changes → cold start OK → airplane-mode launch OK.
- ☐ iOS device: same.
- ☐ Busy guard: start a call/meeting or an attachment upload, tap *Restart now*: refused with the explanation; finish, then it applies.
- ☐ Rollback rehearsal on `preview` (republish previous; embedded rollback).
- ☐ Second person promotes to `production`; record update group id, runtime, commit, approver.

## C. Config verification (staging organisation)
- ☐ Kill switch for each controllable module on Android and iOS: Home tile/action, More row, Chats segment, tab screen and a **deep link** (`blisswork://…`) to a disabled screen show "temporarily unavailable"; Back to home works; VoiceOver/TalkBack read the alert.
- ☐ Disabling all three of Chats/Channels/Mail shows the unavailable state, not a blank tab.
- ☐ Switch organisation / sign out and in as another user: previous configuration never shown.
- ☐ Airplane mode with cache, expired cache, corrupted cache (Android: edit AsyncStorage) ⇒ app fully usable.
- ☐ `restrict` with minimum above the installed build ⇒ update screen; Open store page opens the right store; Sign out works; lifting the policy + *check again* releases the app.
- ☐ Runtime allow-list excluding the test build ⇒ same behaviour as below-minimum.
- ☐ Desktop regression: Windows build still receives the unchanged payload (golden fixture + one live fetch).

## D. Go / no-go (production)
Go only if: A all done, B done for this update, C done once per runtime, rollback rehearsed, on-call knows `RUNBOOK` §0.
