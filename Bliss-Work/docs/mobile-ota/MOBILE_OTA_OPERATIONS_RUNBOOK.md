# Mobile OTA — operations runbook

Audience: release engineer / on-call. Nothing here has been rehearsed on a device. **Rehearse every procedure on the `preview` channel and a test organisation first.**

## 0. Which lever, how fast?
| Need | Lever | Speed | Needs Store build |
|---|---|---|---|
| Hide a broken module now | Kill switch (platform or shared) | next config refresh (≤ TTL, default 15 min; foreground resume triggers a check) | no |
| Ship a JS fix | `eas update` → `preview` → verify → `production` | minutes; users get it at next launch / "Restart now" | no |
| Undo a bad JS update | EAS rollback/republish (see `EAS_CONFIGURATION.md` §5) | minutes + next launch | no |
| Retire an unsafe or ancient build | Version policy `restrict` and/or runtime allow-list | next refresh | no (the *fix* needs one) |
| Native bug | New Store build + runtime bump | days | yes |
| Tell users something | Announcement (optionally per platform) | next refresh | no |

## 1. Kill a feature (admin console → App controls)
1. Choose scope: **Global** (all orgs) or **Organisation**. Prefer the narrowest.
2. In the *Android* or *iOS* overrides table tick the kill switch for that platform only (or the Shared table for all apps).
3. Reason (required) → **Preview changes** → read "Effective changes by app" → confirm the high-impact prompt → **Publish**.
4. Verify with **Mobile build compatibility check** (org scope): the feature is off for the platform/build you care about.
5. Lift later the same way, or roll the revision back from *History*.
Remember: this hides the UI; it does not block the API.

## 2. Roll back a configuration change
*History* → **Roll back to vN** → reason → confirm. Creates a new revision (nothing is deleted). Revisions that no longer validate show disabled with a tooltip.

## 3. Publish a JS update (never straight to production)
1. Check: `npx jest` in `apps/mobile` (includes `ota/`), `npx tsc --noEmit`; `node scripts/otaRuntimeGuard.js --check`. If the guard fails, this is a **native** change — stop, bump the runtime, build, do not OTA.
2. `eas update --channel preview --message "<what/why>"` (CI robot token; not from a laptop session with personal rights).
3. Install a `preview` build of the **same runtime**; confirm it downloads, shows "An update is ready", restarts via *Restart now*, and survives a cold start (see `RELEASE_CHECKLIST.md`).
4. Soak, then promote to `production` per the release checklist, by a second person.

## 4. Bad update in production
1. If a specific module is crashing: kill-switch it (§1) — fastest.
2. Roll back the update (republish the last good group to `production`, or roll back to the embedded bundle). Command names differ between `eas-cli` versions; confirm with `eas update --help`.
3. Post an announcement if users are affected.
4. Record what happened; add a regression test; fix forward on `preview`.
Users already on the bad bundle receive the rollback at their next launch (or via "Restart now" once downloaded). A launch that crashes repeatedly triggers expo-updates' own recovery (library behaviour, unverified here).

## 5. Force an app upgrade
Global scope → *Android/iOS version policy*: set **Minimum supported version**, a valid store URL, a clear message; set **Enforcement = restrict** only after (a) the new build is live in the Stores, (b) you set `notify` first and watched adoption, (c) support is warned. Preview shows a high-impact warning. Builds that cannot report a version or runtime are never blocked.

## 6. Retire a runtime
Add the runtimes you still accept under **Supported runtime versions** (blank = any). Remove a runtime only when its users have updated; with `restrict` it blocks them (confirmation required).

## 7. Observability (current limits)
Client events (`featureControl:*`, `updates:*`) go to the app logger only; there is **no fleet-wide dashboard** for update adoption or config failures. Use Expo's dashboard for update/download counts, the audit log for config changes, and the compatibility check for single-build questions.

## 8. Access
`features:view` to read, `features:manage` to change; super-admin credential required. Every action is in the audit log with actor and reason.
