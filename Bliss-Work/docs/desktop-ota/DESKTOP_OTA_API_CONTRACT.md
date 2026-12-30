# Desktop OTA — API contract (schema version 1)

Audience: backend, desktop-client and admin-UI engineers. This is the base contract; `docs/mobile-ota/MOBILE_OTA_API_CONTRACT.md` extends it for `platform=android|ios` and everything here still holds for `platform=desktop`.

Machine-readable fixtures shared by the Python and TypeScript test suites:
`contracts/desktop-ota/client-config.v1.golden.json` (inputs → exact expected body) and `version-policy.matrix.json`.

## 1. Client endpoint

`GET /api/auth/config/client?platform=desktop&version=<semver>&schema=1`  (Caddy strips `/api/auth`; auth-svc route `/config/client`)

| Aspect | Contract |
|---|---|
| Auth | Normal org session bearer token. The organisation is taken **only** from the verified token — never from a parameter |
| `platform` | `desktop` (others rejected: 400). Default `desktop` |
| `version` | Optional, ≤ 40 chars; 3–4 numeric parts with optional suffix. Absent/unparseable ⇒ state `unknown` (never restricted) |
| `schema` | Highest schema the client understands. Unsupported ⇒ 400 `{code:"unsupported_schema", supportedSchemas:[1]}` |
| Conditional | `If-None-Match: "<etag>"` ⇒ `304` with the same headers |
| Response headers | `ETag`, `Cache-Control: private, no-cache`, `Vary: Authorization`, `X-Config-Version` |

Statuses: `200`, `304`, `400` (platform/schema), `401` (no/invalid token), `403` (super-admin credential, which has no
organisation — it uses the admin API), `503 {code:"service_unavailable"}` (DB error; the client keeps its last config).

### Body (`200`)

```json
{
  "schemaVersion": 1,
  "configVersion": 9,                      // globalVersion + orgVersion; changes whenever either scope changes
  "sources": {"global": 7, "organization": 2},
  "updatedAt": "2026-12-07T10:00:00Z",
  "ttlSeconds": 900,                       // 300..86400
  "maxStaleSeconds": 604800,               // 3600..2592000: how long an unconfirmed config may be used
  "features": {"module.mail": false, "...": true},   // COMPLETE: every registered id, final boolean
  "killSwitches": ["module.chats"],
  "ui": {
    "dashboardWidgets": {"order": ["statusFlow", "..."], "hidden": ["activityPulse"]},
    "notice": {"id": "maint-1", "severity": "warning", "text": {"en": "…"}, "expiresAt": "2026-12-31T00:00:00Z"} // or null
  },
  "version": {"state": "update_available", "minimum": "0.3.0", "recommended": "0.4.0",
              "enforcement": "restrict", "storeUrl": "https://apps.microsoft.com/detail/…", "message": {"en": "…"}} // or null
  ,"etag": "\"fc1-…\""                     // also in the header; computed over the body without this field
}
```

`version.state` ∈ `ok | update_available | update_required | unknown`. `update_required` only when `enforcement == "restrict"`
and the client is below `minimum`. The client recomputes the verdict locally against its own version (a cached policy must
not lock out a user who has since updated).

Precedence for one feature: catalogue default → global setting → organisation setting → global kill switch → organisation
kill switch (always off) → **parent module off ⇒ sub-feature off**.

Client acceptance rules: strict schema; ≤ 64 KB; every key checked; unknown but well-formed feature ids are ignored;
malformed ids, non-boolean values, markup characters in text, non-allowlisted store URL ⇒ the **whole payload is rejected**
and the previous valid config stays in force.

## 2. Admin endpoints (`/admin/v1/feature-control/…`)

Super-admin credential **and** a role permission: `features:view` (reads) / `features:manage` (writes).

| Method + path | Purpose |
|---|---|
| `GET /catalogue` | Registered features (id, kind, default, parent, `wiredIn`), widgets, limits |
| `GET /config?scope=global\|organization[&orgId]` | Current document + version (0 = nothing published) |
| `GET /effective?orgId[&platform&version]` | Exactly what that org is served + per-feature reason |
| `GET /history?scope[&orgId&limit&before]` | Revisions, with `rollbackEligible` |
| `GET /overrides` | Organisations that have overrides |
| `POST /preview` | Validate + diff + impact + effective before/after. **Writes nothing** |
| `POST /publish` | `{scope, orgId?, document, baseVersion, reason, confirmHighImpact}` |
| `POST /kill-switch` | `{scope, orgId?, feature, active, baseVersion, reason, confirmHighImpact}` |
| `POST /rollback` | `{scope, orgId?, targetVersion, baseVersion, reason, confirmHighImpact}` → **new** revision |

Errors: `422 invalid_configuration {errors:[{path,message}]}` (never echoes values) · `409 stale_base_version {currentVersion}` ·
`409 confirmation_required {highImpact:[…]}` · `409 no_change` · `404` unknown org / revision · `422 rollback_target_invalid`.

High-impact (needs `confirmHighImpact:true`): activating a kill switch, disabling a `module.*`, switching enforcement to
`restrict`, changing the minimum version while `restrict` is on. `reason` is mandatory (1–500 chars) and recorded.

## 3. Compatibility

* **Additive.** No existing route, table or column changes. Old servers return 404 for `/config/client`; the client treats
  that as an ordinary failure and keeps defaults.
* **Schema evolution.** Adding an optional field or a new feature id is non-breaking (clients ignore unknown ids). Changing
  meaning or removing a field requires `schemaVersion` 2; the server can serve v1 and v2 side by side (`SUPPORTED_SCHEMAS`).
* **Clients older than this feature** never call the endpoint (see `DESKTOP_OTA_IMPLEMENTATION.md` §8).

Note (2026-12-30): `features` carries the final boolean for every registered id at its catalogue default; `feature.mail.external`
is registered **default false** (External Mail deferral), so a client with no explicit "on" receives `false` for it.

## Related documentation

* `DESKTOP_OTA_IMPLEMENTATION.md` · `DESKTOP_OTA_SECURITY.md` · `DESKTOP_OTA_OPERATIONS_RUNBOOK.md`. Referenced by code
  (`services/auth-svc/app/feature_control/resolve.py`) and by the mobile contract — keep the path.
* Fixtures: `../../contracts/desktop-ota/client-config.v1.golden.json`, `../../contracts/desktop-ota/version-policy.matrix.json`.
* **Former documents:** none merged into this file.

Last verified 2026-12-30 (endpoint paths and router prefix against `admin_routes.py`; request/response details are the 2026-12-07 record).
