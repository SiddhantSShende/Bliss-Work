# Desktop OTA — implementation, architecture and limits

Audience: engineers and architects maintaining or extending the desktop remote-configuration channel (and, through
`docs/mobile-ota/`, its mobile extension). Purpose: what the feature is, how it is built, what existed before it, and
what it deliberately does not do.

Status (2026-12-07 record; re-checked against the tree 2026-12-30): **Implemented/verified by automated tests only; not
run in Electron, on Windows, from a Store package or against production** (see `DESKTOP_OTA_IMPLEMENTATION_COMPLETION_REPORT.md`).
This file's section numbers are cited from code (`§6` from `packages/app/src/lib/featureControl/controller.ts`,
whole file from `services/auth-svc/app/feature_control/__init__.py`); do not renumber.

Controlled, server-driven **configuration** for the Windows (Microsoft Store) desktop app. No remote code of any kind.

## 1. Data model (auth-svc migration `0044_desktop_feature_control.sql`)

One table, `feature_config_revisions`: an immutable revision of the whole document for one scope (`global` or
`organization`). Current = highest `version` for the scope. Rollback inserts a copy as a new revision. Enforced in the
database: append-only trigger (UPDATE/DELETE refused), unique `(scope, org, version)`, scope/org check, `reason` 1–500,
RLS enabled **and forced** (`feature_config_visibility`: read = global rows, or own org, or bypass; write = bypass only).
Idempotent. Rollback script (never run at startup): `services/auth-svc/rollback/0044_desktop_feature_control_down.sql`
(drops the history — export first).

## 2. Backend (`services/auth-svc/app/feature_control/`)

| Module | Responsibility |
|---|---|
| `catalogue.py` | The only place feature ids exist: 7 modules + 3 sub-features, 7 dashboard widgets, TTL/stale bounds. `wired_in` marks what the client actually honours |
| `schema.py` | Strict pydantic validation → canonical document; `diff`, `high_impact`; errors carry paths, never values |
| `resolve.py` | Pure precedence/explain/payload/ETag |
| `versions.py` | Version parse/compare |
| `store.py` | Reads; `publish` = per-scope advisory lock → base-version check → no-change check → confirmation check → **audit entry → insert** in one transaction |
| `client_routes.py` | `GET /config/client` (org session) |
| `admin_routes.py` | `/admin/v1/feature-control/*` (permissions `features:view`/`features:manage`) |

Both routers are included in `services/auth-svc/app/main.py`. Catalogue ids (verified 2026-12-30): modules
`module.analytics`, `module.mail`, `module.meetings`, `module.chats`, `module.tasks`, `module.channels`, `module.members`;
sub-features `feature.mail.external`, `feature.tasks.export`, `feature.members.activity`; widgets `kpis`,
`projectPerformance`, `personWorkload`, `workloadVsCompletion`, `statusDistribution`, `statusFlow`, `activityPulse`.
Bounds: `ttlSeconds` 300–86400 (default 900), `maxStaleSeconds` 3600–2592000 (default 604800), `SUPPORTED_SCHEMAS = (1,)`.
Feature-id pattern: `^[a-z][a-z0-9_]{0,24}(\.[a-z][a-z0-9_]{0,24}){1,3}$`.

**Catalogue drift since the 2026-12-07 write-up (corrected 2026-12-30):** `feature.mail.external` is registered with
**default OFF** (External Mail deferral, 2026-12-08; see `docs/architecture/DEFERRED_EXTERNAL_MAIL_V2.md`). Statements below
that "every feature defaults to on" therefore mean "every feature at its catalogue default"; all other v1 ids default on.
Not registrable on purpose: sign-in, session refresh, MFA, settings, organisation management, billing/subscription,
sign-out, audit logging.

## 3. Desktop client (`packages/app/src/lib/featureControl/`, `packages/shared/src/api/featureControlClient.ts`)

* `schema.ts` strict zod re-validation of every response and every cache read. `catalogue.ts` mirrors the server catalogue
  (a vitest drift test parses `catalogue.py` and fails if they differ).
* `controller.ts` (framework-free, fully unit-tested with fake timers): cache-first start, single-flight refresh, ETag
  revalidation (a `304` renews the cache timestamp), exponential backoff 30 s → 15 min honouring `Retry-After`, ±10 % jitter,
  refresh on focus/online/visibility, hard expiry at `maxStaleSeconds`, identity change (user **or org**) drops config and
  cache, sign-out clears the cache.
* `cache.ts`: `localStorage` key `tb.featureControl.v1`; envelope `{v, identity, fetchedAt, raw}`; contains no tokens;
  corrupt/oversized/future-dated/foreign-identity entries are deleted.
* `FeatureControlProvider.tsx`: active **only** for `config.kind === "electron"`. Web/mobile/tests/sticky windows get inert
  all-on defaults — the website is unchanged and independently deployable. (The mobile app has its own provider; see
  `docs/mobile-ota/MOBILE_OTA_IMPLEMENTATION.md`.)
* Gating: `FeatureRoute` wraps every module route in `App.tsx` (direct links, bookmarks, notification links land on a calm
  "not available" screen with a way out); `Rail`/`MoreTab` hide entries; `AppShell` drops the list pane; `/app` index lands on
  the first enabled module; `Tasks` hides Export; `WorkspaceOverview` renders widgets from the served order/visibility.
  The Settings and Organisation navigation entries are deliberately **not** remotely hideable, so a user can always reach sign-out and workspace switching.
* `UpdateGate.tsx` (exports `UpdateRequiredGate`) replaces the signed-in UI below the minimum version (Open Store · Check again · Sign out).
  `ConfigBanner.tsx` shows the announcement / "update available" strip (text only, session-dismissible by notice id).
* Store link: `window.open` → Electron's existing `setWindowOpenHandler` → `openExternalSafely` (https only) → system browser.
* Narrow imports: `Rail`/`AppShell`/`Tasks`/`WorkspaceOverview`/`TopNavbar` import narrow modules, not the barrel, to avoid
  pulling `signOut`→telemetry into every shell module (a barrel import once broke `Rail.billing.test.tsx`).
* Desktop shell: no change under `apps/desktop` was needed. The renderer reads its build version through the existing
  `app:version` IPC (`apps/desktop/src/preload/preload-app-info.ts`).

## 4. Admin UI (`features/admin/FeatureControlSection.tsx`, `featureControlModel.ts`)

Admin Panel → Product → **Desktop controls** (renamed "App controls — Desktop, Android, iOS" by the mobile work): scope
picker (global / organisation), per-feature inherit/on/off + kill switch,
widget order/visibility, announcement, version policy, refresh, mandatory reason, **Preview** (diff, impact, effective
before/after) before **Publish**, forced confirmation for high-impact changes, optimistic-concurrency conflict messages,
history with per-revision diff and **Roll back**. The effective-for-organisation table explains why each feature has its value.

## 5. Operational switches

No new environment variable, env file, container or service. The feature is live as soon as the migration is applied and
auth-svc is the new build; until an operator publishes something, every client receives all-defaults (behaviour unchanged).
Deployment state: **not deployed as of 2026-12-07** (the completion report's record); **Unverified** for 2026-12-30 — check
the deployed auth-svc build and migration table before assuming either way.

## 6. Client fallback policy (documented behaviour; implemented only in `controller.ts` and `effective.ts`)

Mirrors the header comment of `controller.ts` (re-read 2026-12-30). The fail direction is **open** (availability over
restriction) except for features flagged `failClosed`, of which v1 has none.

| Situation | Behaviour |
|---|---|
| Startup, cache fresh | Use the cache immediately; refresh in the background; never block the UI |
| Startup, cache stale but inside hard expiry | Use the cache while refreshing |
| Startup, no / expired / corrupt cache | Catalogue defaults (`failClosed` features OFF) while the first fetch runs |
| Refresh OK (200) | Replace config, save cache, next refresh in `ttlSeconds` ± 10 % jitter |
| Refresh 304 | Keep config, **renew the cache timestamp** (the server just re-confirmed it) |
| Refresh fails (offline, timeout, 5xx, 401/403, 429, invalid or unsupported response) | **Keep the last valid config**; back off 30 s → 15 min, honouring `Retry-After` |
| No successful contact for `maxStaleSeconds` | **Drop** the config: defaults apply (`failClosed` OFF), cache deleted |
| Identity change (user or org) | Drop everything, load that identity's cache, fetch immediately |
| Sign-out | Drop everything and delete the cache |

A response that fails validation is never applied: the previous valid configuration stays in force. An unknown or
unreadable client version is never restricted. The verdict (`ok | update_available | update_required | unknown`) is
recomputed locally from the cached policy and this build's version.

## 7. What existed before this work (inventory, 2026-12-07)

| Layer | Fact | Where |
|---|---|---|
| Shell | Electron 42, main/preload/renderer separated, `contextIsolation`, sandbox, CSP, IPC sender validation (`ipc-sender.ts`), single external-URL gate (`shared/external-url.ts`, `main/harden.ts`) | `apps/desktop/src/**` |
| Renderer | The **same React app as the website**, packaged **locally** and loaded from the app bundle (`file://`, `HashRouter`). Not a remote page | `packages/app`, `apps/desktop/src/renderer` |
| API client | One shared client; org session token + refresh | `packages/shared/src/api/client.ts` |
| Backend | auth-svc (FastAPI, async SQLAlchemy, Postgres with RLS), reached through Caddy `/api/auth/*` (prefix stripped; `handle_path /api/auth/*` confirmed in `infra/caddy/Caddyfile` 2026-12-30) | `services/auth-svc`, `infra/caddy/Caddyfile` |
| Version | Renderer reads the build version through the existing `app:version` IPC (`preload-app-info.ts` → `platform-config.ts` `appVersion()`) | `apps/desktop/src/preload` |
| Store packaging | `appx` identity `SiddhantSShende.BlissWork`, `npm run package:store`; Store builds skip `electron-updater` (`process.windowsStore`, `src/main/updater.ts`). Release process: `docs/DESKTOP_RELEASE.md` | `apps/desktop/package.json` |

There was **no** remote-configuration mechanism of any kind before this work: no feature flags, no kill switch, no
minimum-version policy, no server-driven navigation. Navigation (`Rail.tsx`) and dashboard layout (`WorkspaceOverview.tsx`)
were hard-coded; module routes were unconditional in `App.tsx`.

### 7.1 Capability classification

Legend — **A** already supported · **B** backend only · **D** desktop client only · **BD** both · **X** not safely achievable (deliberately not done).

| # | Capability | Class | Outcome |
|---|---|---|---|
| 1 | Remote feature flags | BD | Done. Registered catalogue only; unknown ids ignored client-side |
| 2 | Global kill switch | BD | Done (UI-level; see §8) |
| 3 | Organisation kill switch / override | BD | Done; org comes only from the verified JWT; RLS as defence in depth |
| 4 | Versioned config delivery | BD | Done. Append-only revisions; `configVersion = global + org`; ETag / 304 |
| 5 | Cache + offline fallback | D | Done. Validated cache, hard expiry, identity-bound |
| 6 | Minimum-supported-version enforcement | BD | Done as **UI gate**; cannot reach builds that predate this client (§8) |
| 7 | Data-driven dashboard / nav | BD | Module visibility, landing page, Analytics widget order/visibility. Not arbitrary layouts |
| 8 | Notice / announcement | BD | Plain text only |
| 9 | Audit history + rollback | B | Done. Hash-chained `admin_audit_log`, same transaction; rollback = new revision |
| 10 | Admin UI | D (+B) | Done: "Desktop controls" section in the Admin Panel |
| 11 | Remote JS / React bundles / CSS / HTML | X | **Not implemented, by design** (see `DESKTOP_OTA_SECURITY.md` §2) |
| 12 | Server-side enforcement of a disabled module | BD | **Not done.** Needs a client-version/feature header and per-service checks; outstanding |
| 13 | Gating sticky windows, notification toasts, incoming-call UI | D | **Not done**: separate entry points that never mount the provider |
| 14 | Pushing config to already-open clients | BD | Not done: clients poll (TTL 5 min–24 h, default 15 min) and refresh on focus/online/resume |
| 15 | Translating operator-supplied text | — | Only through the `text` locale map the operator fills in; nothing machine-translated |

## 8. Honest limits (read before relying on any control)

1. **Presentation only.** A disabled module is hidden and its routes show an explanation. The module's API, the WebSocket
   gateway, notifications and incoming calls are unchanged. Frontend visibility is not authorization; RBAC and tenant
   isolation remain the enforcement layer.
2. **Version restriction is a UI gate.** It blocks the signed-in UI of a build that fetches the configuration. Builds that
   predate this client never call the endpoint and are unaffected. An old build that is blocked can still be driven by a
   modified client against the API.
3. **Failure is open** (§6). With no valid configuration the app behaves as it did before this feature: every registered
   feature at its catalogue default. Per-feature `failClosed` exists in the catalogue but no v1 feature uses it.
4. An unknown/unreadable client version is **never restricted** (a bad version string must not lock users out).
5. The first Store package that contains this client is the earliest build that can be controlled.

## Related documentation

* `DESKTOP_OTA_API_CONTRACT.md` (endpoint, body, admin API, fixtures) · `DESKTOP_OTA_SECURITY.md` ·
  `DESKTOP_OTA_OPERATIONS_RUNBOOK.md` (runbook + release checklist) · `DESKTOP_OTA_IMPLEMENTATION_COMPLETION_REPORT.md`
  (verdict, changed files, verification record).
* Mobile extension of this design: `../mobile-ota/MOBILE_OTA_IMPLEMENTATION.md`.
* **Former documents** (tracked; recover with `git show 275ae9a5:Bliss-Work/docs/desktop-ota/<name>`):
  `DESKTOP_OTA_ARCHITECTURE_INVENTORY.md` (merged here as §7–§8; its "files carrying other sessions' uncommitted work"
  list was per-session narrative and is not carried forward).

Last verified 2026-12-30 (catalogue, endpoints, file paths, `controller.ts` policy, Caddy route against the tree; runtime
behaviour not re-tested).
