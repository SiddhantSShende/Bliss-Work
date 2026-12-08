# Mobile OTA — completion report

Date: 2026-12-07 · Branch `Prod-Sid` @ `aa98ba6f` · nothing committed, pushed, deployed or published.

## A. Verdict
**IMPLEMENTED BUT PARTIALLY VERIFIED**

Everything in scope is implemented in source and covered by automated tests that pass (see K). Nothing has been run on a device, simulator, native build or against Expo's servers, so the EAS Update runtime behaviour itself is **not verified** (see L, N).

## B. Mobile architecture findings
- Bare React Native (committed `android/`, `ios/`), Expo SDK 57, RN 0.86.3, Hermes. Before this work `expo-updates` was absent and updates were not wired in either native project.
- The mobile app already had the auth-svc client stack but no feature-control/config consumer; desktop had one (`packages/app/src/lib/featureControl`). Its framework-free parts (schema, cache, controller, effective, version) are reused through path mapping in Metro/tsconfig/Jest rather than copied.
- Navigation is per-stack (Chats/Tasks/Meetings/More + Home); several entry points (tab buttons, 1:1 call from a chat, call-link join, QuickRoot) are not individually gated (N).
- Pre-existing defect found and fixed in passing: `i18n.test.ts` failed at HEAD because `activityMeasurement`, `extmail`, `subscription` catalogues were not registered.

## C. EAS implementation
`expo-updates ~57.0.26` + `expo-application ~57.0.3` declared (`package.json`, lock-file edit only). Android manifest and iOS `Expo.plist` enable updates with the project URL; runtime version is the literal `"1"` (Android uses `string:1`); launch wait 0 ms, check on launch, native applies a downloaded bundle on next cold start; anti-bricking left enabled; `eas.json` sets `channel` development/preview/production per build profile (not hard-coded natively). `otaRuntimeGuard.js` + `ota/runtime-baseline.json` fail CI if native files or native dependency versions change without a runtime-version bump. In-app `UpdateManager`: check → download → *ready*; applies only on user action and only when no call/meeting/upload is active; throttled; back-off; rollback directive surfaced. **No EAS command was run.** Details: `MOBILE_OTA_EAS_CONFIGURATION.md`.

## D. Backend integration
auth-svc feature control extended in place: `platforms.android|ios` layers, `mobile.android|ios` version/runtime policies, notice platform targeting, `GET /config/client?platform=&version=&runtime=&schema=`, admin read/write/validate/rollback/audit. Precedence: default → global → global platform → org → org platform → kill switches → parent module. Desktop payload is byte-identical (golden unchanged). **No new migration** — documents live in the existing revision tables from `0044`. Contract: `MOBILE_OTA_API_CONTRACT.md`, goldens in `contracts/mobile-ota/`. **Server-side enforcement of a disabled module is not implemented**: controls are presentation-level (as for desktop).

## E. Android
Manifest wired (enabled, URL, runtime). No Gradle build, no emulator run, no embedded-manifest check. Store host allow-list: Google Play only.

## F. iOS
`Expo.plist` wired. `pod install` / `Podfile.lock` not run, no Xcode build or simulator run. Store host allow-list: App Store only.

## G. Runtime compatibility
Four independent notions kept apart: native app version (Store), runtime version (OTA compatibility, `"1"`), EAS update id (opaque, Expo-side), config schema version (1). Runtime bump rules and the mandatory-Store-update behaviour table are in `MOBILE_OTA_RUNTIME_COMPATIBILITY.md`. The guard enforces classification of every dependency as native or JS-only (24 native, 14 JS-only recorded). A hash of native files is checked, not the full Expo fingerprint — a deliberate, documented trade-off.

## H. Security
No secrets in config, logs or tests (asserted). Kill switches cannot disable auth/session/security/account screens (tested at catalogue and navigation level). Config is signed-in-user scoped; the cache is bound to `userId:orgId` and platform, discarded on identity change/sign-out/corruption; a payload for another platform or unsupported schema is refused; failure ⇒ everything stays on (fail-open for availability, never for security). Store links must be `https` on allow-listed hosts; announcement text is rendered as plain text. **EAS update code signing is not configured** (N). Details: `MOBILE_OTA_SECURITY.md`.

## I. Changed files (uncommitted)
New: `apps/mobile/ota/**`, `apps/mobile/scripts/otaRuntimeGuard.js`, `apps/mobile/src/updates/**`, `apps/mobile/src/featureControl/**`, `contracts/mobile-ota/**`, `docs/mobile-ota/**`, `services/auth-svc/tests/test_feature_control_mobile_logic.py`, `services/auth-svc/tests/integration/test_feature_control_mobile.py`, `packages/app/src/features/admin/{featureControlModel,FeatureControlSection}*.ts(x)` (extended), locale `featureControl.json` ×9 (extended).
Edited by this work: `apps/mobile/{app.json,eas.json,package.json,metro.config.js,tsconfig.json,jest.config.js}`, Android manifest, iOS `Expo.plist`, `src/context/AppProviders.tsx`, `src/hooks/useChatAttachments.ts`, `src/i18n/index.ts`, the four stack navigators + `stacks.test.tsx`, `ChatsListScreen.tsx`, `MoreMenuScreen.tsx`, `HomeDashboardScreen.tsx`, `package-lock.json`, `auth-svc/app/feature_control/*`, `packages/shared/src/api/featureControlClient.ts`, `packages/app/src/lib/featureControl/*`, `packages/app/src/features/admin/AdminPanel.tsx` (nav label only).
**Shared-file hunks to split before committing:** `AdminPanel.tsx` label; `i18n/index.ts` also registers three unrelated catalogues; `stacks.test.tsx` regex; `useChatAttachments.ts` busy hook; `package-lock.json` (expo-updates, expo-application, `@expo/plist` 0.8.1→0.8.2). 
**Not mine, untouched:** `apps/mobile/src/screens/chats/ChatConversationScreen.tsx`, `screens/mail/MailBox.tsx`, `apps/desktop/*`, and the other auth-svc / packages edits in the working tree.

## J. Database changes
None. No migration added; no database touched. (Open from the desktop work: auth `0043` start-up blocker and verifying `0044` under the real production DB role.)

## K. Tests
See `MOBILE_OTA_TEST_REPORT.md`. Headline: mobile jest 132 suites / 1969 passed / 1 todo; packages/app 2999 passed; packages/shared 302 passed; auth-svc feature-control suites 182 passed; all `tsc` clean; locale parity OK; guard negative control works. Full auth-svc run: 1773 passed, 7 skipped, 0 failed, 1 docker-socket environment error (not re-run elsewhere).

## L. Device / simulator verification
**None performed.** No Android device/emulator, no iOS device/simulator, no EAS build, no preview update.

## M. EAS release readiness
Not ready to publish. Preview rehearsal is the next step, after `RELEASE_CHECKLIST.md` items (install deps, build preview binaries for both platforms, publish a preview update to the `preview` channel, verify download/apply/rollback and runtime-mismatch refusal). No production update may be published until that passes.

## N. Blockers / known gaps
1. No device, simulator or native build; EAS runtime behaviour unverified.
2. `expo-updates`/`expo-application` are not in `node_modules` (root-owned; only the lock-file was edited). `npm ci` is required; Metro would fail to resolve `expo-updates` until then.
3. Server-side enforcement of kill switches/flags is not implemented; a modified client or old build can still call the APIs.
4. EAS update code signing not configured.
5. Not gated: bottom-tab buttons themselves, 1:1 call from chat, call-link join, QuickRoot.
6. No fleet telemetry (version/runtime distribution, update adoption).
7. Lock-file change needs review on a build host; iOS `Podfile.lock` not regenerated.
8. Concurrent sessions edit the same tree; shared hunks must be split (I).
9. Production DB role / `0043` blocker for the backend (J).
10. Accessibility of new screens/banner checked in tests only, not with TalkBack/VoiceOver.

## O. Desktop OTA regression assessment
Desktop payload golden unchanged; desktop controller/cache tests and the whole `packages/app` suite (2999) pass; `apps/desktop` untouched by this work (its three modified files predate it). Desktop-visible changes: the admin screen is now titled "App controls — Desktop, Android, iOS" (nav label "App controls"); the desktop admin round-trip tests are unchanged and green. Low regression risk; not exercised in Electron.

## P. Operational confirmations
Not committed · not pushed · not deployed · no EAS update published (production or otherwise) · no Store submission · no production database, migration, service restart or environment change · no secrets generated or exposed · no new environment files · nothing reset, cleaned or discarded · no native build on this host · other sessions' changes preserved.

## Q. Recommendation
Treat as a reviewed source change. Order: (1) split and commit the mobile-OTA hunks on a branch; (2) on a build host `npm ci`, run the runtime guard and full suites; (3) build preview binaries, publish a **preview** update and walk `RELEASE_CHECKLIST.md` on one Android and one iOS device; (4) decide on update code signing and server-side enforcement; (5) only then plan a production binary carrying runtime `"1"`. Do not publish a production update before step 3.
