# Mobile OTA — implementation

Two independent mechanisms, deliberately kept apart:

| Mechanism | Changes | Delivered by | Needs a Store build |
|---|---|---|---|
| **EAS Update** | the app's JavaScript bundle and JS-referenced assets | Expo (`eas update`), per channel + runtime | No — but only for runtime-compatible binaries |
| **Remote configuration** | which features are on, kill switches, supported builds, announcements | auth-svc `GET /config/client` | No |

Publishing configuration **never** publishes an EAS update, and an EAS update never changes configuration.

## 1. Backend (`services/auth-svc/app/feature_control/`)
No schema migration: configuration is the JSON document already stored by migration `0044` (Desktop OTA, uncommitted/undeployed). The document gained optional keys, validated by strict pydantic models:

- `platforms.android|ios` → `{features, killSwitches}` (a *platform layer*; ids must be registered for that platform)
- `mobile.android|ios` → version policy (`recommendedVersion`, `minimumSupportedVersion`, `enforcement`, `storeUrl`, `message`, `supportedRuntimeVersions`) — global scope only
- `ui.notice.platforms` → announcement targeting

**Precedence** for one feature on one platform:
`catalogue default → global (shared) → global platform → organisation (shared) → organisation platform → kill switches (global, global platform, org, org platform; always OFF) → parent module off ⇒ sub-feature off`.

**Compatibility:** the desktop payload is byte-identical to before (golden fixture `contracts/desktop-ota/client-config.v1.golden.json` unchanged; the `platform` key appears only in mobile bodies). Mobile fixtures: `contracts/mobile-ota/client-config.{android,ios}.v1.golden.json`, consumed by both the Python and TypeScript suites.

**Safe defaults / never disable security:** the catalogue contains only product modules (mail, meetings, chats, tasks, channels, members, analytics and sub-features). There is no id for sign-in, MFA, session, sign-out, settings or organisation management, so they cannot be switched off remotely. An unknown, missing or malformed answer means *all features on*. An unreported/unparseable version or runtime never restricts.

**Audit/rollback:** every publish, kill switch and rollback is an append-only revision with actor, reason, diff and hash-chained audit entry; rollback creates a new revision; high-impact changes (activating a kill switch, disabling a module, enabling `restrict`, changing the minimum/runtime list while restricting) need explicit confirmation.

## 2. Shared client (`packages/app/src/lib/featureControl`, `packages/shared/src/api/featureControlClient.ts`)
Strict zod schema per platform (a payload for another platform is refused), cache validated on every read, controller with single-flight/back-off/expiry/identity-drop (unchanged for desktop). `ApiClient.clientConfig` takes `platform` (`desktop|android|ios`) and optional `runtime`. Version verdict is recomputed locally (`version.ts`), including the runtime allow-list.

## 3. Mobile app (`apps/mobile/src`)
| Module | Role |
|---|---|
| `updates/updatesAdapter.ts` | Only file touching `expo-updates` / `expo-application`; lazy `require` in try/catch → "cannot update" when the module is absent, disabled or `__DEV__`. |
| `updates/updateManager.ts` | check → download → `ready`; `apply()` refuses while busy; throttle 15 min; failure back-off 5 min → 6 h; rollback directive surfaced; failures quiet. |
| `updates/busyRegistry.ts`, `UpdateProvider.tsx` | "Busy" = active call, meeting (room), or chat attachment upload/send. No check while busy. **Never reloads by itself.** |
| `featureControl/hydratedStore.ts` | Sync `KeyValueStore` over AsyncStorage (hydrate once, write-through). |
| `featureControl/context.tsx`, `MobileFeatureControlProvider.tsx` | Context/hooks (cheap to import) and the provider (fetch, cache, resume on foreground, identity = `userId:orgId`). |
| `featureControl/gates.tsx` | `gated(Screen, feature)` HOC (memoised), `FeatureGate`, `FeatureUnavailable`. |
| `featureControl/UpdateRequiredGate.tsx` | Mandatory store-update screen. |
| `featureControl/ConfigBanner.tsx` | Announcement, "newer store version", "update ready / Restart now". |

**Update UX:** native `expo-updates` checks at launch (launch wait 0 ms) and applies a downloaded bundle on the *next cold start*. In-session, the manager checks on start and each return to foreground (throttled), downloads in the background and shows "An update is ready — Restart now / Later". "Restart now" is refused with an explanation while a call/meeting/upload is active. No forced restart; no mid-workflow reload.

**Gating (presentation only):** every screen of a controllable module is registered through `gated()` in the Chats/Tasks/Meetings/More stacks (so deep links, notifications and stale back-stacks land on a calm "temporarily unavailable" screen with *Back to home*); Chats segments, Home tiles/quick actions/sections and More rows disappear. Account, Settings, MFA, sessions, About, Org are never gated (a test enforces this). `navigationGating.test.ts` fails if a module screen is registered ungated.

**Not gated (known):** the tab-bar buttons themselves (tab stays, content shows the unavailable state); starting a 1:1 call from a chat header; joining a meeting via a call link; push notification content. See `MOBILE_OTA_SECURITY.md`.

## 4. Admin console (`packages/app/src/features/admin/FeatureControlSection.tsx`)
Section renamed **App controls — Desktop, Android, iOS**. Shared features stay as before; added: per-platform override tables (setting + kill switch, only features registered for that platform; "not wired in the mobile app" badge), Android/iOS version policies (min/recommended/enforcement/store URL/message/**supported runtime versions**, validated like the server), announcement targeting, per-app effect in *Preview*, and a **Mobile build compatibility check** (platform + native version + runtime → verdict, against a chosen organisation). A fixed note states that publishing here is *not* an EAS update or Store release. History/rollback are shared by all targets.

## 5. Files
See `MOBILE_OTA_COMPLETION_REPORT.md` §I.
