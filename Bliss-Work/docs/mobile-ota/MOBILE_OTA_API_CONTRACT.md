# Mobile OTA — API contract (schema version 1)

Audience: backend, mobile-client and admin-UI engineers. Extends `../desktop-ota/DESKTOP_OTA_API_CONTRACT.md` (same endpoint, ETag/304 semantics, admin API, error codes); everything there still holds for `platform=desktop`.
Fixtures: `contracts/mobile-ota/client-config.android.v1.golden.json`, `client-config.ios.v1.golden.json` (inputs → exact expected body + ETag).

## 1. Client endpoint
`GET /api/auth/config/client?platform=android|ios&version=<native>&runtime=<expo runtime>&schema=1`

| Param | Contract |
|---|---|
| `platform` | `desktop` (default), `android`, `ios`. `web` and `mobile` remain accepted legacy ids; they receive the shared settings only (no platform layer, no version policy) and no app uses them. Anything else ⇒ 400. |
| `version` | **Native** store version (`versionName` / `CFBundleShortVersionString`), ≤ 40 chars. Absent/unparseable ⇒ state `unknown`, never restricted. |
| `runtime` | Expo **runtime version** of the binary, `^[A-Za-z0-9][A-Za-z0-9._-]{0,39}$`. Absent/invalid ⇒ "not reported", never restricts. Ignored for desktop. |
| `schema` | highest schema the client understands (`1`). Unsupported ⇒ 400 `{code:"unsupported_schema"}`. |
| Auth / org | Org session bearer token; organisation only from the verified token. |
| Conditional | `If-None-Match` ⇒ `304`. Headers `ETag`, `Cache-Control: private, no-cache`, `Vary: Authorization`, `X-Config-Version`. |

An **EAS update id is never sent and never used**: it identifies a JS bundle, not a binary.

## 2. Body differences from desktop
```json
{ "platform": "ios",
  "features": {"module.chats": true, "module.mail": false, "…": true},
  "killSwitches": ["module.meetings"],
  "ui": {"notice": {"id":"…","severity":"warning","text":{"en":"…"},"expiresAt":"…"}},
  "version": {"state":"update_required","minimum":"1.1.0","recommended":"1.4.0","enforcement":"restrict",
              "storeUrl":"https://apps.apple.com/…","message":{"en":"…"},
              "supportedRuntimeVersions":["1","2"],"runtimeSupported":false} }
```
- `platform` is present **only** on mobile bodies; the desktop body and ETag are unchanged.
- `features` is complete and final for that platform (shared + platform layers + kills + parent rule already applied).
- `version.supportedRuntimeVersions` / `runtimeSupported` exist only on mobile. `runtimeSupported` is `null` when no allow-list is set or no runtime was reported.
- `ui.notice` is omitted (`null`) when `notice.platforms` excludes this platform; the `platforms` key itself is never sent.
- `storeUrl` host allow-list: Android `play.google.com`; iOS `apps.apple.com`, `itunes.apple.com`; https only, no credentials/port. Desktop: Microsoft hosts.

### Version verdict (`version.state`)
| Situation | State |
|---|---|
| no/unparseable native version | `unknown` (never restricts) |
| at/above recommended (or no policy) | `ok` |
| below recommended | `update_available` |
| below minimum **or** runtime not on allow-list, `enforcement=notify` | `update_available` |
| below minimum **or** runtime not on allow-list, `enforcement=restrict` | `update_required` |
Clients recompute the verdict locally from the policy values and their own version/runtime (a cached "required" never outlives the update that fixes it).

## 3. Client acceptance rules
Strict schema, ≤ 64 KB, every key checked; a payload whose `platform` differs from the client's ⇒ **rejected whole** (previous valid config stays); unknown feature ids ignored; malformed ids/values, markup in text, non-allow-listed store URL ⇒ rejected whole.

## 4. Admin endpoints (`/admin/v1/feature-control/…`, `features:view|manage`)
Unchanged paths. Changes: `GET /catalogue` → `platforms` includes `android`,`ios`; each feature adds `wiredInMobile`. `GET /effective?orgId=&platform=&version=&runtime=` → the served body for that platform/build plus per-feature `reason` (new: `global_platform`, `organization_platform`, `kill_switch_global_platform`, `kill_switch_organization_platform`). `POST /preview` adds `effectiveChangedByPlatform` (`{desktop,android,ios}` → feature ids flipped). `publish`, `kill-switch`, `rollback`, `history`, `overrides` unchanged (kill-switch endpoint toggles the **shared** list; platform kill switches are published in the document).

## 5. Which features need backend enforcement (not just a hidden screen)
All remote controls are presentation-level. If "off" must also stop API use, the owning service has to check the same configuration server-side: `module.mail` (messaging-svc mail routes), `module.meetings`, `module.chats`, `module.tasks` (task-svc), `module.channels`, `module.members`. **Not implemented** — see `MOBILE_OTA_SECURITY.md` §3.

## Related documentation

* `MOBILE_OTA_IMPLEMENTATION.md` · `MOBILE_OTA_EAS_CONFIGURATION.md` (runtime/version concepts) · `MOBILE_OTA_SECURITY.md` ·
  `MOBILE_OTA_OPERATIONS_RUNBOOK.md`; base contract `../desktop-ota/DESKTOP_OTA_API_CONTRACT.md`.
* Fixtures: `../../contracts/mobile-ota/client-config.android.v1.golden.json`, `client-config.ios.v1.golden.json`.
* **Former documents:** none merged into this file.

Last verified 2026-12-30 (platform ids and `wired_in_mobile` against `catalogue.py`; wire details are the 2026-12-07 record).
