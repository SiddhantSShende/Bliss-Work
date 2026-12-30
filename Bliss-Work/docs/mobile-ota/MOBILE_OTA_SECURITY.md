# Mobile OTA — security assessment

Audience: security reviewers, release managers and on-call. Extends `../desktop-ota/DESKTOP_OTA_SECURITY.md` (remote-config path, trust boundaries, findings F1–F9) with the EAS Update trust surface. Assessment is the 2026-12-07 record; re-checked for references 2026-12-30.

Honest scope: static design review + unit/integration tests. No penetration test, no device test, no live Expo test.

## 1. Two trust surfaces
| Surface | What an attacker/mistake could do | Primary controls |
|---|---|---|
| **EAS Update** (code delivery) | Ship arbitrary JS to every compatible install — the highest-impact capability in this design | Expo account/robot access, CI-only publishing, `preview` before `production`, rollback, HTTPS to `u.expo.dev`, embedded-bundle fallback, anti-bricking left **enabled** (a test fails if it is disabled) |
| **Remote configuration** (data) | Hide product modules, show a banner, block builds below a minimum | Super-admin credential **and** `features:manage`, mandatory reason, confirmation for high-impact changes, append-only history + hash-chained audit, one-click rollback, strict schema, safe defaults |

## 2. Controls in the remote-config path
- **No remote code.** Payload is booleans, version strings, plain text. Markup characters in text are rejected server-side; the app renders text as plain `<Text>`.
- **Identity binding.** Organisation comes only from the verified bearer token. The cache is keyed `userId:orgId` and **platform**; a different user/org (or a cache written for another platform) is never read — it is deleted. Sign-out deletes it. Tested (`provider.test.tsx`).
- **Cache integrity/expiry.** Re-validated by the same strict schema on every read; oversized, non-JSON, wrong-version or future-dated entries are discarded as corrupt; hard expiry (`maxStaleSeconds`, 1 h–30 d) ⇒ defaults. Stored in AsyncStorage (not encrypted). It contains **no secret**; a rooted device can edit it, but the schema check applies and the worst case is the user altering *their own* UI — the server is unaffected.
- **Fail-safe direction.** Missing/invalid/expired/offline ⇒ everything **on**, never a lock-out; unknown version/runtime ⇒ never restricted. (Contrast: a hypothetical `failClosed` feature would be off; none are defined today.)
- **Cannot disable security features.** No catalogue id exists for authentication, MFA, sessions, sign-out, settings, organisation management; navigation tests assert those screens are never gated.
- **Store links.** https only; per-platform host allow-list on the server (Play / App Store); the app re-checks `https://` before `Linking.openURL`. Nothing else in a payload is ever opened.
- **Privacy of telemetry.** Controller/manager log event names and counts only (never payloads, tokens, identities, URLs); update failure reasons are reduced to a short code (`ERR_UPDATES_*` or `ERR_UPDATE`).
- **Schema evolution.** Client sends the highest schema it knows; an unsupported server answer is refused and the last valid config stays.

## 3. What remote controls are NOT
They are **presentation controls**. Hiding a module does not stop an authenticated client (old binary, modified app, script) from calling its API. Server-side enforcement of a disabled module is **not implemented**; it would require each owning service (messaging, task, meetings, members) to read the same configuration. Until then do not describe a kill switch as "access control" — the admin console says so too. Also not gated: the tab-bar buttons, starting a 1:1 call from a chat header, joining a call via link, push-notification content.

## 4. EAS Update risks and recommendations
1. **Update code signing is not configured.** Without it, the trust anchor is Expo's TLS endpoint and account security. Recommended before first production use: enable EAS Update code signing (certificate embedded in the binary — a runtime-bump change), restrict who can publish, enforce MFA on the Expo org, publish only from CI with a robot token held in CI secrets.
2. **Blast radius.** One production update reaches every binary on that runtime. Mitigate: preview first; staged rollout where the CLI supports it (verify); keep the previous good update ready to republish.
3. **Native/JS skew.** A JS update calling native methods missing from the installed binary can crash screens. Mitigate: runtime guard, review rule in `MOBILE_OTA_EAS_CONFIGURATION.md` §5 (gray areas).
4. **Store policy.** Apple and Google allow interpreted-code updates only within their rules (no change of the app's primary purpose, no circumvention of review/security). The owner/release manager must confirm current policy before relying on OTA for anything beyond fixes and small changes. Not assessed here.
5. **Credentials.** None in the repo (tests scan committed config for tokens/keys). Never place `EXPO_TOKEN` in `.env*` files that are committed.
6. **Supply chain.** `expo-updates` and `expo-application` were added by lockfile edit only; `package-lock.json` also bumped `@expo/plist` 0.8.1→0.8.2 transitively. Review the lock diff; install on a build host with `npm ci`.

## 5. Residual risks / open items
- Server-side enforcement of kill switches (above) — **open**.
- Update code signing — **open (recommended)**.
- No remote telemetry of client update/config failures (events go to the local logger) — operators cannot see fleet-wide failures yet.
- `AsyncStorage` is unencrypted (acceptable for non-secret config; stated for completeness).
- Device-clock manipulation: expiry uses the device clock; a clock moved back can extend use of a cached config up to its own bounded age; a future `fetchedAt` is treated as corrupt.
- Org admins cannot change platform layers from this UI beyond what `features:manage` allows; there is no per-user/per-device targeting or percentage rollout of configuration.

## Related documentation

* `MOBILE_OTA_IMPLEMENTATION.md` · `MOBILE_OTA_EAS_CONFIGURATION.md` · `MOBILE_OTA_OPERATIONS_RUNBOOK.md` · `MOBILE_OTA_API_CONTRACT.md`;
  desktop base `../desktop-ota/DESKTOP_OTA_SECURITY.md`.
* Cited from source (`apps/mobile/src/featureControl/gates.tsx`, as `docs/mobile-ota/SECURITY.md`; the real path is this file).
* Status 2026-12-30: the `expo-updates` supply-chain note in §4.6 describes the 2026-12-07 lock-only edit; `node_modules/expo-updates`
  57.0.29 is now present at the monorepo root, but the lock diff review and a build-host `npm ci` remain **Unverified**.
* **Former documents:** none merged into this file.

Last verified 2026-12-30 (references only; no re-assessment).
