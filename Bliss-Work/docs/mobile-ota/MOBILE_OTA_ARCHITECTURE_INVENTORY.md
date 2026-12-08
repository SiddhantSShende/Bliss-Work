# Mobile OTA — architecture inventory (Phase 0)

Scope: `apps/mobile` (React Native, Android + iOS). Read-only findings as of 2026-12-07, taken **before** the changes in `MOBILE_OTA_IMPLEMENTATION.md`. Desktop OTA (`docs/desktop-ota/`) is the reference design; `apps/desktop` was not modified.

## 1. Mobile application structure
| Item | Finding |
|---|---|
| Workflow | **Bare** React Native: `android/` and `ios/` are committed and hand-maintained (no managed prebuild). `app.json` carries only name, slug, scheme, EAS project id, bundle ids. |
| Stack | Expo SDK 57, React Native 0.86.3, React 19.2.3, Hermes, New Architecture defaults of RN 0.86. |
| Entry | `index.js` → `App.tsx` → `context/AppProviders.tsx` (theme → React Query → `RuntimeProvider` → session bootstrap → call layer) → `navigation/RootNavigator.tsx`. |
| Navigation | React Navigation: bottom tabs **Home, Chats, Tasks, Meetings, More**; each tab is a native stack. More hosts Mail, Channels, Members, Org, Settings, Account. Deep links `blisswork://…`. |
| Shared code | `@taskboard/app` (lib, store, i18n) and `@taskboard/shared` (ApiClient, types) are consumed by path. Metro, `tsconfig.json` and both Jest projects carry explicit path/alias rules for the few `@taskboard/app/lib/*` helpers mobile uses. |
| i18n | English only (`AVAILABLE_LOCALES = ['en']`); catalogues listed explicitly in `src/i18n/index.ts`, enforced by a test. |
| Persistence | Refresh token in Keychain/Keystore (`react-native-keychain`) plus native cookie jar; non-secret preferences in AsyncStorage. |

## 2. Native layer (before)
| Item | Finding |
|---|---|
| Package ids | `com.mayank2109.blissworkmobile` (Android and iOS). |
| Versions | Android `versionName 0.1.0` / `versionCode 1`; iOS `CFBundleShortVersionString 0.1.0` (Info.plist) — note `MARKETING_VERSION = 1.0` in the Xcode project does not match; Info.plist literal wins. Not changed. |
| `expo-updates` | **Not installed.** `AndroidManifest.xml` and `Expo.plist` held generated *disabled* stubs (`ENABLED=false`, no URL, **no runtime version**). |
| `eas.json` | Profiles `development`, `preview`, `production`; **no `channel` on any profile**; `appVersionSource: remote`; empty `submit.production`. |
| Existing update mechanism | None. Updates reach users only via Store builds. |
| Native modules | LiveKit + WebRTC, cookie manager, async-storage, keychain, notifications, task-manager, quick-actions, location, image/document pickers, svg, webview, screens, safe-area, blur/gradient, expo core. Full classified list: `apps/mobile/ota/runtime-baseline.json`. |
| Permissions / entitlements | Camera, microphone, location, notifications, foreground service (media projection), full-screen intent, exact alarm, system alert window (see `AndroidManifest.xml`). Any change = Store build. |

## 3. Backend remote-config capability (before)
auth-svc `app/feature_control/` (Desktop OTA, migration `0044`): append-only revisions per scope (`global`, `organization`) holding a validated JSON document; hash-chained audit; optimistic concurrency; high-impact confirmation; RLS. Client `GET /config/client` returned **desktop only** (`platform` ≠ desktop → 400). The catalogue marked every feature `platforms=("desktop",)`.

## 4. Gaps this work closes
1. No runtime version → no safe way to target an update at a compatible binary.
2. No channels → nothing separates development, preview and production updates.
3. No in-app update flow.
4. Backend, client schema and admin UI were desktop-only.
5. Mobile had no kill switches, no version policy, no announcements.

## 5. Constraints that shaped the design
- Production VM: no builds, no `npm install` into root-owned `node_modules` (EACCES) → dependency change recorded via `package-lock.json` only; native build/install deferred to a build host.
- Other sessions edit shared files (`packages/shared`, `App.tsx`, `Rail.tsx`, auth `main.py`, two mobile screens): their hunks were left untouched.
- Restrictions §15: no commit/push/deploy/EAS production publish/Store submission/production DB or config change.

## 6. Out of scope (unchanged)
`apps/desktop`, the Electron security architecture, unrelated mobile features, production environment files, any credential.
