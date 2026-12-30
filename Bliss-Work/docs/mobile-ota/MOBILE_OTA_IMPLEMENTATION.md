# Mobile OTA — implementation, architecture inventory and verification record

Audience: mobile, backend and release engineers; architects and reviewers deciding whether mobile OTA may be enabled.
Purpose: how the two mobile update mechanisms are built, what the app looked like before, what was verified (2026-12-07),
and what is not done. Extends the desktop design: `../desktop-ota/DESKTOP_OTA_IMPLEMENTATION.md` (client fallback policy,
data model) and `../desktop-ota/DESKTOP_OTA_API_CONTRACT.md` (which `MOBILE_OTA_API_CONTRACT.md` extends).

Status: **IMPLEMENTED BUT PARTIALLY VERIFIED** (2026-12-07 verdict, vocabulary preserved). Covered by automated tests that
pass; **nothing was run on a device, simulator, native build or against Expo's servers**, so EAS Update runtime behaviour is
**not verified**. Branch/commit then: `Prod-Sid` @ `aa98ba6f`; nothing committed, pushed, deployed or published. Current
state (2026-12-30): the files are tracked in git at `275ae9a5`; deployment and EAS publication status is **Unverified**.

Two independent mechanisms, deliberately kept apart:

| Mechanism | Changes | Delivered by | Needs a Store build |
|---|---|---|---|
| **EAS Update** | the app's JavaScript bundle and JS-referenced assets | Expo (`eas update`), per channel + runtime | No — but only for runtime-compatible binaries |
| **Remote configuration** | which features are on, kill switches, supported builds, announcements | auth-svc `GET /config/client` | No |

Publishing configuration **never** publishes an EAS update, and an EAS update never changes configuration.

## 1. Backend (`services/auth-svc/app/feature_control/`)

No schema migration: configuration is the JSON document already stored by migration `0044` (Desktop OTA). The document
gained optional keys, validated by strict pydantic models:

- `platforms.android|ios` → `{features, killSwitches}` (a *platform layer*; ids must be registered for that platform)
- `mobile.android|ios` → version policy (`recommendedVersion`, `minimumSupportedVersion`, `enforcement`, `storeUrl`, `message`, `supportedRuntimeVersions`) — global scope only
- `ui.notice.platforms` → announcement targeting

**Precedence** for one feature on one platform:
`catalogue default → global (shared) → global platform → organisation (shared) → organisation platform → kill switches (global, global platform, org, org platform; always OFF) → parent module off ⇒ sub-feature off`.

**Platform ids** (`catalogue.py`, verified 2026-12-30): `PLATFORMS = ("desktop","web","mobile","android","ios")`; `android`/`ios`
are the mobile clients. Mobile reuses the same ids for the modules the mobile app has (`module.chats`, `module.tasks`,
`module.meetings`, `module.mail`, `module.channels`, `module.members`). `module.analytics`, the sub-features and the dashboard
widgets are desktop-only (mobile Home is a fixed tile overview). `feature.mail.external` is registered **default OFF**
(External Mail deferral, 2026-12-08; added after this work was written). Each feature carries `wired_in_mobile`
(exposed as `wiredInMobile` in `GET /catalogue`).

**Compatibility:** the desktop payload is byte-identical to before (golden fixture `contracts/desktop-ota/client-config.v1.golden.json`
unchanged; the `platform` key appears only in mobile bodies). Mobile fixtures: `contracts/mobile-ota/client-config.{android,ios}.v1.golden.json`,
consumed by both the Python and TypeScript suites.

**Safe defaults / never disable security:** the catalogue contains only product modules and sub-features. There is no id for
sign-in, MFA, session, sign-out, settings or organisation management, so they cannot be switched off remotely. An unknown,
missing or malformed answer means *all features at their default (on)*. An unreported/unparseable version or runtime never restricts.

**Audit/rollback:** every publish, kill switch and rollback is an append-only revision with actor, reason, diff and
hash-chained audit entry; rollback creates a new revision; high-impact changes (activating a kill switch, disabling a module,
enabling `restrict`, changing the minimum/runtime list while restricting) need explicit confirmation.

## 2. Shared client (`packages/app/src/lib/featureControl`, `packages/shared/src/api/featureControlClient.ts`)

Strict zod schema per platform (a payload for another platform is refused), cache validated on every read, controller with
single-flight/back-off/expiry/identity-drop (unchanged for desktop; fallback policy in `../desktop-ota/DESKTOP_OTA_IMPLEMENTATION.md` §6).
`ApiClient.clientConfig` takes `platform` (`desktop|android|ios`) and optional `runtime`. Version verdict is recomputed locally
(`version.ts`), including the runtime allow-list. The framework-free parts (schema, cache, controller, effective, version) are
reused by mobile through path mapping in Metro/tsconfig/Jest, not copied.

## 3. Mobile app (`apps/mobile/src`)

| Module | Role |
|---|---|
| `updates/updatesAdapter.ts` | Only file touching `expo-updates` / `expo-application`; lazy `require` in try/catch → "cannot update" when the module is absent, disabled or `__DEV__`. |
| `updates/updateManager.ts` | check → download → `ready`; `apply()` refuses while busy; throttle 15 min; failure back-off 5 min → 6 h; rollback directive surfaced; failures quiet. |
| `updates/busyRegistry.ts`, `UpdateProvider.tsx` | "Busy" = active call, meeting (room), or chat attachment upload/send (`hooks/useChatAttachments.ts`). No check while busy. **Never reloads by itself.** |
| `featureControl/hydratedStore.ts` | Sync `KeyValueStore` over AsyncStorage (hydrate once, write-through). |
| `featureControl/context.tsx`, `MobileFeatureControlProvider.tsx` | Context/hooks (cheap to import) and the provider (fetch, cache, resume on foreground, identity = `userId:orgId`). |
| `featureControl/gates.tsx` | `gated(Screen, feature)` HOC (memoised), `FeatureGate`, `FeatureUnavailable`. |
| `featureControl/UpdateRequiredGate.tsx` | Mandatory store-update screen. |
| `featureControl/ConfigBanner.tsx` | Announcement, "newer store version", "update ready / Restart now". |

**Update UX:** native `expo-updates` checks at launch (launch wait 0 ms) and applies a downloaded bundle on the *next cold start*.
In-session, the manager checks on start and each return to foreground (throttled), downloads in the background and shows
"An update is ready — Restart now / Later". "Restart now" is refused with an explanation while a call/meeting/upload is active.
No forced restart; no mid-workflow reload.

**Gating (presentation only):** every screen of a controllable module is registered through `gated()` in the Chats/Tasks/Meetings/More
stacks (so deep links, notifications and stale back-stacks land on a calm "temporarily unavailable" screen with *Back to home*);
Chats segments, Home tiles/quick actions/sections and More rows disappear. Account, Settings, MFA, sessions, About, Org are never
gated (a test enforces this). `navigationGating.test.ts` fails if a module screen is registered ungated.

**Not gated (known):** the tab-bar buttons themselves (tab stays, content shows the unavailable state); starting a 1:1 call from a
chat header; joining a meeting via a call link; QuickRoot; push notification content. See `MOBILE_OTA_SECURITY.md` §3.

## 4. Admin console (`packages/app/src/features/admin/FeatureControlSection.tsx`)

Section renamed **App controls — Desktop, Android, iOS** (nav label "App controls"). Shared features stay as before; added:
per-platform override tables (setting + kill switch, only features registered for that platform; "not wired in the mobile app"
badge), Android/iOS version policies (min/recommended/enforcement/store URL/message/**supported runtime versions**, validated like
the server), announcement targeting, per-app effect in *Preview*, and a **Mobile build compatibility check** (platform + native
version + runtime → verdict, against a chosen organisation). A fixed note states that publishing here is *not* an EAS update or
Store release. History/rollback are shared by all targets.

## 5. Pre-existing architecture (inventory, read-only, 2026-12-07, before this work)

Scope `apps/mobile` (React Native, Android + iOS). Desktop OTA is the reference design; `apps/desktop` was not modified.

| Item | Finding (2026-12-07; items re-checked 2026-12-30 marked ✓) |
|---|---|
| Workflow | **Bare** React Native: `android/` and `ios/` committed and hand-maintained (no managed prebuild). `app.json` carries name, slug, scheme, EAS project id, bundle ids |
| Stack | Expo SDK 57, React Native 0.86.3 ✓ (`package.json`), React 19.2.3, Hermes, RN 0.86 New Architecture defaults |
| Entry | `index.js` → `App.tsx` → `context/AppProviders.tsx` (theme → React Query → `RuntimeProvider` → session bootstrap → call layer) → `navigation/RootNavigator.tsx` |
| Navigation | React Navigation: bottom tabs **Home, Chats, Tasks, Meetings, More**; each tab a native stack. More hosts Mail, Channels, Members, Org, Settings, Account. Deep links `blisswork://…` |
| Shared code | `@taskboard/app` (lib, store, i18n) and `@taskboard/shared` (ApiClient, types) consumed by path; Metro, `tsconfig.json` and both Jest projects carry explicit path/alias rules for the few `@taskboard/app/lib/*` helpers mobile uses |
| i18n | English only (`AVAILABLE_LOCALES = ['en']`); catalogues listed explicitly in `src/i18n/index.ts`, enforced by a test |
| Persistence | Refresh token in Keychain/Keystore (`react-native-keychain`) plus native cookie jar; non-secret preferences in AsyncStorage |
| Package ids | `com.mayank2109.blissworkmobile` (Android and iOS) |
| Versions | Android `versionName 0.1.0` / `versionCode 1` ✓; iOS `CFBundleShortVersionString 0.1.0` ✓ (Info.plist) — `MARKETING_VERSION = 1.0` in the Xcode project does not match; Info.plist literal wins. Not changed |
| `expo-updates` (before) | **Not installed**; `AndroidManifest.xml` and `Expo.plist` held generated *disabled* stubs (`ENABLED=false`, no URL, **no runtime version**) |
| `eas.json` (before) | Profiles `development`, `preview`, `production`; **no `channel`**; `appVersionSource: remote`; empty `submit.production` |
| Existing update mechanism (before) | None; updates reached users only via Store builds |
| Native modules | LiveKit + WebRTC, cookie manager, async-storage, keychain, notifications, task-manager, quick-actions, location, image/document pickers, svg, webview, screens, safe-area, blur/gradient, expo core — classified list: `apps/mobile/ota/runtime-baseline.json` |
| Permissions | Camera, microphone, location, notifications, foreground service (media projection), full-screen intent, exact alarm, system alert window (`AndroidManifest.xml`). Any change = Store build |
| Backend (before) | `GET /config/client` returned **desktop only** (`platform` ≠ desktop → 400); catalogue marked every feature `platforms=("desktop",)` |

**Gaps this work closed:** (1) no runtime version → no safe way to target an update at a compatible binary; (2) no channels;
(3) no in-app update flow; (4) backend, client schema and admin UI were desktop-only; (5) no mobile kill switches, version policy
or announcements.

**Constraints that shaped the design:** production VM with no builds and no `npm install` into root-owned `node_modules`
(EACCES) → dependency change recorded via `package-lock.json` only, native build/install deferred to a build host; other
sessions' edits in shared files left untouched; no commit/push/deploy/EAS production publish/Store submission/production DB or
config change. **Out of scope:** `apps/desktop`, the Electron security architecture, unrelated mobile features, production
environment files, any credential.

**Pre-existing defect found and fixed in passing:** `i18n.test.ts` failed at HEAD because the `activityMeasurement`, `extmail`
and `subscription` catalogues were not registered in `src/i18n/index.ts`.

## 6. Verification record (executed 2026-12-07)

Host: the production VM, so **no native build, no emulator/simulator, no Expo network access**; one heavy job at a time;
Python via the sandbox runner (disposable Postgres 17 + Redis 7.4 on an internal network, repo mounted read-only).

> **Not covered by any test:** `expo-updates` downloading/applying a real update, Gradle/Xcode generating the embedded
> manifest, Expo refusing a runtime-mismatched update, gesture/screen-reader behaviour on a device, Store behaviour.

| Area | Command (cwd) | Result |
|---|---|---|
| Backend feature-control unit + integration | `tools/dev/python-svc-sandbox.sh auth-svc tests/test_feature_control_logic.py tests/test_feature_control_mobile_logic.py tests/integration/test_feature_control.py tests/integration/test_feature_control_mobile.py` | **182 passed** (desktop golden unchanged; mobile golden android + ios) |
| Backend mutation control | same files with `resolve.py` temporarily altered (restored byte-identical, verified) | mobile tests **failed** as expected; restored ⇒ pass |
| Whole auth-svc suite | `tools/dev/python-svc-sandbox.sh auth-svc -q -p no:cacheprovider` | **1773 passed, 7 skipped, 1 error, 0 failed** (counted from progress lines; the `-q -q` run printed no totals line). The one error is `test_admin_success_paths.py::test_platform_breakdown_marks_android_unavailable_never_fabricates_zero`, a testcontainers/docker-socket failure (`FileNotFoundError` on the docker socket inside the sandbox) — environment error, **not re-run in a working environment** |
| Admin UI + model | `packages/app`: `npx vitest run src/features/admin` | 37 passed (7 new model tests, 7 new section tests) |
| Whole `packages/app` | `npx vitest run` | **262 files, 2999 passed**; `npx tsc --noEmit -p .` clean |
| `packages/shared` | `npx vitest run`; `npx tsc --noEmit` | 302 passed; clean |
| Mobile, whole | `apps/mobile`: `npx jest` | **132 suites, 1969 passed, 1 todo, 0 failed**; `npx tsc --noEmit` clean |
| Mobile lint | `npx eslint` on touched dirs | 0 errors, 33 `no-void` warnings (repo's existing style) |
| Locale parity | `node scripts/check-locales.mjs` | OK — 8 locales, 24 namespaces |
| Runtime guard CLI | `node scripts/otaRuntimeGuard.js --check` | OK; with `ios/Podfile.properties.json` touched ⇒ exit 1 naming "native project files changed"; restored ⇒ OK |
| Desktop regression | `git status apps/desktop` vs pre-task snapshot; golden fixture test | no desktop file changed by this work (3 files were already modified by other sessions) |

**New mobile tests (all green):** `ota/__tests__/otaConfig.test.js` 19 (config consistency, channel isolation, secrets, guard) ·
`updates/__tests__/updateManager.test.ts` 13 · `updatesAdapter.test.ts` 6 · `UpdateProvider.test.tsx` 7 ·
`featureControl/__tests__/provider.test.tsx` 10 · `gates.test.tsx` 20 · `hydratedStore.test.ts` 6 · `segments.test.ts` 5 ·
`navigationGating.test.ts` 9 (negative control: removing one `gated()` fails it). Existing suites touched: `i18n.test.ts`
(see §5), `stacks.test.tsx` (regex accepts `gated(...)`).

**Backend coverage:** precedence (default → global → global platform → org → org platform → kill switches → parent); platform
isolation (android layer never affects ios/desktop); desktop byte stability; notice targeting; version verdicts for native
version × runtime allow-list (unknown/absent never restricts); store host allow-lists per platform; validation errors by path;
high-impact confirmation for mobile changes; platform in kill-switch diff labels; org RLS/isolation; ETag/304 for mobile;
rollback; audit; `runtime` param validation.

**Client coverage:** schema per platform incl. cross-platform refusal and desktop-field rejection; cache (hydrate-once,
write-through, unreadable storage, corrupt entry discarded, another identity's entry deleted, restart offline uses cache);
controller behaviours (as desktop); provider (request params `{platform, version, runtime, schema, etag}`, org switch,
sign-out, other platform's payload refused, unknown version/runtime never restricts, verdict recomputed locally); update manager
(single-flight, throttle, back-off, busy refusal, rollback, failure reason sanitised, no-op when unsupported); gates and banner
(unavailable state, Back to home, https-only store link, sign-out from the update screen, announcement as plain text, busy
explanation); navigation coverage (every module screen gated with the right module; account/security screens never).

**Negative controls:** backend precedence altered ⇒ failures ⇒ restored; one `gated()` removed ⇒ `navigationGating` failed ⇒
restored; real native file touched ⇒ guard failed ⇒ restored.

**Not verified (must be done on devices/CI; see `MOBILE_OTA_OPERATIONS_RUNBOOK.md` §9):**

1. `npm ci` + Gradle/Pod resolution of `expo-updates`. (2026-12-07: absent from `node_modules` because it was root-owned and the
   change was lockfile-only. **Corrected 2026-12-30:** `node_modules/expo-updates` 57.0.29 and `expo-application` are now present
   at the monorepo root; a native build/pod resolution is still **Unverified**.)
2. Embedded manifest/fingerprint generation, update download/launch/rollback on Android and iOS.
3. Runtime-mismatch refusal by Expo; channel routing by the EAS build profile.
4. TalkBack/VoiceOver, dynamic type, small screens, tablet layouts for the new screens/banner.
5. Real deep-link behaviour for a disabled module.
6. Whole-fleet behaviour, Store review behaviour.
7. Backend against the real production DB role (`FORCE RLS`) and the `0043` start-up blocker (now `0043_remove_donation_schema.sql`; re-assess).

## 7. Changed files (as recorded 2026-12-07)

New: `apps/mobile/ota/**`, `apps/mobile/scripts/otaRuntimeGuard.js`, `apps/mobile/src/updates/**`, `apps/mobile/src/featureControl/**`,
`contracts/mobile-ota/**`, `docs/mobile-ota/**`, `services/auth-svc/tests/test_feature_control_mobile_logic.py`,
`services/auth-svc/tests/integration/test_feature_control_mobile.py`; extended: `packages/app/src/features/admin/{featureControlModel,FeatureControlSection}*.ts(x)`,
locale `featureControl.json` ×9.
Edited: `apps/mobile/{app.json,eas.json,package.json,metro.config.js,tsconfig.json,jest.config.js}`, Android manifest, iOS `Expo.plist`,
`src/context/AppProviders.tsx`, `src/hooks/useChatAttachments.ts`, `src/i18n/index.ts`, the four stack navigators + `stacks.test.tsx`,
`ChatsListScreen.tsx`, `MoreMenuScreen.tsx`, `HomeDashboardScreen.tsx`, root `package-lock.json`, `auth-svc/app/feature_control/*`,
`packages/shared/src/api/featureControlClient.ts`, `packages/app/src/lib/featureControl/*`, `packages/app/src/features/admin/AdminPanel.tsx` (nav label only).
Shared-file hunks that had to be split before committing: `AdminPanel.tsx` label; `i18n/index.ts` (also registers three unrelated
catalogues); `stacks.test.tsx` regex; `useChatAttachments.ts` busy hook; `package-lock.json` (expo-updates, expo-application,
`@expo/plist` 0.8.1→0.8.2). Not touched: `ChatConversationScreen.tsx`, `screens/mail/MailBox.tsx`, `apps/desktop/*`.

## 8. Blockers and known gaps (2026-12-07; none confirmed closed)

1. No device, simulator or native build; EAS runtime behaviour unverified.
2. `expo-updates`/`expo-application` lock-file-only edit (installation since observed, see §6 item 1); `npm ci` on a build host
   still required for a real build; iOS `Podfile.lock` not regenerated.
3. Server-side enforcement of kill switches/flags **not implemented**; a modified client or old build can still call the APIs.
4. EAS update code signing **not configured**.
5. Not gated: bottom-tab buttons, 1:1 call from chat, call-link join, QuickRoot.
6. No fleet telemetry (version/runtime distribution, update adoption).
7. Production DB role / `0043` blocker for the backend; no migration added by this work.
8. Accessibility of new screens/banner checked in tests only, not with TalkBack/VoiceOver.

**Desktop regression assessment:** desktop payload golden unchanged; desktop controller/cache tests and the whole `packages/app`
suite pass; the admin screen is now titled "App controls — Desktop, Android, iOS". Low regression risk; not exercised in Electron.

**Recommendation (2026-12-07):** treat as a reviewed source change. (1) split/commit the mobile-OTA hunks on a branch;
(2) on a build host `npm ci`, run the runtime guard and full suites; (3) build preview binaries, publish a **preview** update and
walk the runbook checklist on one Android and one iOS device; (4) decide on update code signing and server-side enforcement;
(5) only then plan a production binary carrying runtime `"1"`. Not ready to publish; **no production update before step 3.**
**Operational confirmations (2026-12-07):** no EAS command run, no update published, no Store submission, no production DB,
migration, restart or environment change, no secrets generated or exposed, no new env files, no native build on the host.

## Related documentation

* `MOBILE_OTA_API_CONTRACT.md` · `MOBILE_OTA_EAS_CONFIGURATION.md` (EAS setup, channels, runtime policy and compatibility) ·
  `MOBILE_OTA_SECURITY.md` · `MOBILE_OTA_OPERATIONS_RUNBOOK.md` (runbook + release checklist).
* Desktop base: `../desktop-ota/DESKTOP_OTA_IMPLEMENTATION.md`, `../desktop-ota/DESKTOP_OTA_API_CONTRACT.md`.
* Source comments cite `docs/mobile-ota/SECURITY.md` (`apps/mobile/src/featureControl/gates.tsx`) and
  `docs/mobile-ota/RELEASE_CHECKLIST.md` (`apps/mobile/ota/__tests__/otaConfig.test.js`); those paths never existed — they mean
  `MOBILE_OTA_SECURITY.md` and `MOBILE_OTA_OPERATIONS_RUNBOOK.md` §9. Code comments were not edited.
* **Former documents** (tracked; `git show 275ae9a5:Bliss-Work/docs/mobile-ota/<name>`): `MOBILE_OTA_ARCHITECTURE_INVENTORY.md`
  (§5), `MOBILE_OTA_TEST_REPORT.md` (§6), `MOBILE_OTA_COMPLETION_REPORT.md` (status header, §7, §8).

Last verified 2026-12-30 (paths, package versions, catalogue platform ids; test counts are 2026-12-07 figures, not re-run).
