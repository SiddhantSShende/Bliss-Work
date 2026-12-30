# Mobile OTA — operations runbook and release checklist

Audience: release engineer / on-call. Nothing here has been rehearsed on a device (2026-12-07). **Rehearse every procedure
on the `preview` channel and a test organisation first.** Marks: **[WRITE]** publishes configuration or an update;
**[AUTH]** needs credentials (Expo robot token / super-admin + `features:manage`); **[APPROVAL]** needs owner approval.
Desktop counterpart: `../desktop-ota/DESKTOP_OTA_OPERATIONS_RUNBOOK.md`.

## 0. Which lever, how fast?

| Need | Lever | Speed | Needs Store build |
|---|---|---|---|
| Hide a broken module now | Kill switch (platform or shared) | next config refresh (≤ TTL, default 15 min; foreground resume triggers a check) | no |
| Ship a JS fix | `eas update` → `preview` → verify → `production` | minutes; users get it at next launch / "Restart now" | no |
| Undo a bad JS update | EAS rollback/republish (`MOBILE_OTA_EAS_CONFIGURATION.md` §8) | minutes + next launch | no |
| Retire an unsafe or ancient build | Version policy `restrict` and/or runtime allow-list | next refresh | no (the *fix* needs one) |
| Native bug | New Store build + runtime bump | days | yes |
| Tell users something | Announcement (optionally per platform) | next refresh | no |

## 1. Kill a feature (admin console → App controls) **[WRITE] [AUTH]**

1. Choose scope: **Global** (all orgs) or **Organisation**. Prefer the narrowest.
2. In the *Android* or *iOS* overrides table tick the kill switch for that platform only (or the Shared table for all apps).
3. Reason (required) → **Preview changes** → read "Effective changes by app" → confirm the high-impact prompt → **Publish**.
4. Verify with **Mobile build compatibility check** (org scope): the feature is off for the platform/build you care about.
5. Lift later the same way, or roll the revision back from *History*.

Remember: this hides the UI; it does not block the API.

## 2. Roll back a configuration change **[WRITE] [AUTH]**

*History* → **Roll back to vN** → reason → confirm. Creates a new revision (nothing is deleted). Revisions that no longer
validate show disabled with a tooltip.

## 3. Publish a JS update (never straight to production) **[WRITE] [AUTH]**

1. Check: `npx jest` in `apps/mobile` (includes `ota/`), `npx tsc --noEmit`; `node scripts/otaRuntimeGuard.js --check`. If the
   guard fails, this is a **native** change — stop, bump the runtime, build, do not OTA.
2. `eas update --channel preview --message "<what/why>"` (CI robot token; not from a laptop session with personal rights).
3. Install a `preview` build of the **same runtime**; confirm it downloads, shows "An update is ready", restarts via *Restart now*,
   and survives a cold start (checklist §9.B).
4. Soak, then promote to `production` per the checklist, by a second person.

## 4. Bad update in production **[WRITE] [AUTH]**

1. If a specific module is crashing: kill-switch it (§1) — fastest.
2. Roll back the update (republish the last good group to `production`, or roll back to the embedded bundle). Command names
   differ between `eas-cli` versions; confirm with `eas update --help`.
3. Post an announcement if users are affected.
4. Record what happened; add a regression test; fix forward on `preview`.

Users already on the bad bundle receive the rollback at their next launch (or via "Restart now" once downloaded). A launch that
crashes repeatedly triggers expo-updates' own recovery (library behaviour, unverified here).

## 5. Force an app upgrade **[WRITE] [AUTH]**

Global scope → *Android/iOS version policy*: set **Minimum supported version**, a valid store URL, a clear message; set
**Enforcement = restrict** only after (a) the new build is live in the Stores, (b) you set `notify` first and watched adoption,
(c) support is warned. Preview shows a high-impact warning. Builds that cannot report a version or runtime are never blocked.

## 6. Retire a runtime **[WRITE] [AUTH]**

Add the runtimes you still accept under **Supported runtime versions** (blank = any). Remove a runtime only when its users have
updated; with `restrict` it blocks them (confirmation required).

## 7. Observability (current limits)

Client events (`featureControl:*`, `updates:*`) go to the app logger only; there is **no fleet-wide dashboard** for update
adoption or config failures. Use Expo's dashboard for update/download counts, the audit log for config changes, and the
compatibility check for single-build questions.

## 8. Access

`features:view` to read, `features:manage` to change; super-admin credential required. Every action is in the audit log with
actor and reason.

## 9. Release checklist

Legend: ☐ not done · ✅ done in this work (static/unit, 2026-12-07). Every ☐ **must be done by a person before enabling OTA in
production**.

### A. Before the first OTA-enabled Store build
- ✅ Native config, channels, runtime version in source; guard + tests pass (`apps/mobile`: `npx jest`).
- ☐ Review `package-lock.json` diff (expo-updates 57.0.29, 5 transitive expo packages, `@expo/plist` 0.8.2).
- ☐ On a **build host**: `npm ci`; `npx expo-updates` resources generate; Android `./gradlew assembleRelease`; iOS `pod install` (updates `Podfile.lock`) + archive.
- ☐ Confirm the embedded manifest/fingerprint was produced in both binaries and the runtime reads `1`.
- ☐ Decide on **update code signing** (recommended; it is a native change — do it in this build).
- ☐ Auth-svc: resolve migration `0043` start-up blocker (now `0043_remove_donation_schema.sql`; re-assess, **Unverified**); verify `0044` under the real production DB role (FORCE RLS + `app.bypass_rls`); deploy auth-svc **before** the app starts calling `?platform=android|ios` (older servers return 400 → the app keeps defaults, harmless but unconfigured).
- ☐ Decide Store URLs per platform (policy fields stay empty until then).
- ☐ **[APPROVAL]** Owner confirms Apple/Google OTA policy is satisfied for the intended use.

### B. Per-update checklist (`preview` first)
- ☐ `node scripts/otaRuntimeGuard.js --check` passes (else it is a native change).
- ☐ `npx jest`, `npx tsc --noEmit` in `apps/mobile`; admin/app tests if shared code changed.
- ☐ `eas update --channel preview` (robot token, CI) — **never** `--channel production` from a laptop.
- ☐ Android device: preview build of the same runtime launches embedded → downloads update → banner "An update is ready" → *Restart now* applies → version/update id changes → cold start OK → airplane-mode launch OK.
- ☐ iOS device: same.
- ☐ Busy guard: start a call/meeting or an attachment upload, tap *Restart now*: refused with the explanation; finish, then it applies.
- ☐ Rollback rehearsal on `preview` (republish previous; embedded rollback).
- ☐ **[APPROVAL]** Second person promotes to `production`; record update group id, runtime, commit, approver.

### C. Config verification (staging organisation)
- ☐ Kill switch for each controllable module on Android and iOS: Home tile/action, More row, Chats segment, tab screen and a **deep link** (`blisswork://…`) to a disabled screen show "temporarily unavailable"; Back to home works; VoiceOver/TalkBack read the alert.
- ☐ Disabling all three of Chats/Channels/Mail shows the unavailable state, not a blank tab.
- ☐ Switch organisation / sign out and in as another user: previous configuration never shown.
- ☐ Airplane mode with cache, expired cache, corrupted cache (Android: edit AsyncStorage) ⇒ app fully usable.
- ☐ `restrict` with minimum above the installed build ⇒ update screen; Open store page opens the right store; Sign out works; lifting the policy + *check again* releases the app.
- ☐ Runtime allow-list excluding the test build ⇒ same behaviour as below-minimum.
- ☐ Desktop regression: Windows build still receives the unchanged payload (golden fixture + one live fetch).

### D. Go / no-go (production)
Go only if: A all done, B done for this update, C done once per runtime, rollback rehearsed, on-call knows §0.

## Related documentation

* `MOBILE_OTA_EAS_CONFIGURATION.md` · `MOBILE_OTA_IMPLEMENTATION.md` · `MOBILE_OTA_SECURITY.md` · `MOBILE_OTA_API_CONTRACT.md`.
* **Former documents** (tracked; `git show 275ae9a5:Bliss-Work/docs/mobile-ota/<name>`): `MOBILE_OTA_RELEASE_CHECKLIST.md`
  (merged as §9; source code comments cite it as `docs/mobile-ota/RELEASE_CHECKLIST.md`, a path that never existed).

Last verified 2026-12-30 (script/file names against the tree; procedures not exercised).
