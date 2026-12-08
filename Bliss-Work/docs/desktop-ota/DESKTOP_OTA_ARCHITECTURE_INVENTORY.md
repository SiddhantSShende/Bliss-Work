# Desktop OTA — architecture inventory (Phase 0)

Status: complete for the repository as inspected on 2026-12-07. Nothing here was observed on a running production system
or on a real Windows / Microsoft Store install; those are called out as **unverified**.

## 1. What the desktop app is

| Layer | Fact | Where |
|---|---|---|
| Shell | Electron 42, main/preload/renderer separated, `contextIsolation`, sandbox, CSP, IPC sender validation (`ipc-sender.ts`), single external-URL gate (`shared/external-url.ts`, `main/harden.ts`) | `apps/desktop/src/**` |
| Renderer | The **same React app as the website**, packaged **locally** and loaded from the app bundle (`file://`, `HashRouter`). Not a remote page | `packages/app`, `apps/desktop/src/renderer` |
| API client | One shared client; org session token + refresh | `packages/shared/src/api/client.ts` |
| Backend | auth-svc (FastAPI, async SQLAlchemy, Postgres with RLS), reached through Caddy `/api/auth/*` (prefix stripped) | `services/auth-svc`, `infra/caddy/Caddyfile` |
| Version | Renderer can read the build version through the existing `app:version` IPC (`preload-app-info.ts` → `platform-config.ts` `appVersion()`); no preload change was needed | `apps/desktop/src/preload` |
| Store packaging | `appx` identity `SiddhantSShende.BlissWork`, `npm run package:store` target; Store builds skip `electron-updater` (`process.windowsStore`) | `apps/desktop/package.json`, `src/main/updater.ts` |

There was **no** remote-configuration mechanism of any kind before this work: no feature flags, no kill switch, no
minimum-version policy, no server-driven navigation. Navigation (`Rail.tsx`) and dashboard layout (`WorkspaceOverview.tsx`)
were hard-coded; module routes were unconditional in `App.tsx`.

## 2. Classification of requested capabilities

Legend — **A** already supported · **B** needs backend only · **D** needs desktop client only · **BD** needs both · **X** not safely achievable (and deliberately not done).

| # | Capability | Class | Outcome |
|---|---|---|---|
| 1 | Remote feature flags | BD | Done. Registered catalogue only; unknown ids ignored client-side |
| 2 | Global kill switch | BD | Done (UI-level; see §3) |
| 3 | Organisation kill switch / override | BD | Done; org comes only from the verified JWT; RLS as defence in depth |
| 4 | Versioned config delivery | BD | Done. Append-only revisions; `configVersion = global + org`; ETag / 304 |
| 5 | Cache + offline fallback | D | Done. Validated cache, hard expiry, identity-bound |
| 6 | Minimum-supported-version enforcement | BD | Done as **UI gate**; cannot reach builds that predate this client (§3) |
| 7 | Data-driven dashboard / nav | BD | Done for module visibility, landing page, Analytics widget order/visibility. Not arbitrary layouts |
| 8 | Notice / announcement | BD | Plain text only |
| 9 | Audit history + rollback | B | Done. Hash-chained `admin_audit_log`, same transaction; rollback = new revision |
| 10 | Admin UI | D (+B) | Done: "Desktop controls" section in the Admin Panel |
| 11 | Remote JS / React bundles / CSS / HTML | X | **Not implemented, by design** (see DESKTOP_OTA_SECURITY.md §2) |
| 12 | Server-side enforcement of a disabled module | BD | **Not done.** Needs a client-version/feature header and per-service checks; listed as outstanding work |
| 13 | Gating sticky windows, notification toasts, incoming-call UI | D | **Not done**: they are separate entry points that never mount the provider |
| 14 | Pushing config to already-open clients | BD | Not done: clients poll (TTL 5 min–24 h, default 15 min) and refresh on focus/online/resume |
| 15 | Translating operator-supplied text | — | Only through the `text` locale map the operator fills in; nothing machine-translated |

## 3. Honest limits (read before relying on any control)

1. **Presentation only.** A disabled module is hidden and its routes show an explanation. The module's API, the WebSocket
   gateway, notifications and incoming calls are unchanged. Frontend visibility is not authorization; RBAC and tenant
   isolation remain the enforcement layer.
2. **Version restriction is a UI gate.** It blocks the signed-in UI of a build that fetches the configuration. Builds that
   predate this client never call the endpoint and are unaffected. An old build that is blocked can still be driven by a
   modified client against the API.
3. **Failure is open.** With no valid configuration (first run offline, expired cache, malformed response) the app behaves
   exactly as it did before this feature: every registered feature at its default (on). Per-feature `failClosed` exists in
   the catalogue but no v1 feature uses it.
4. An unknown/unreadable client version is **never restricted** (a bad version string must not lock users out).
5. The first Store package that contains this client is the earliest build that can be controlled.

## 4. Files that carry other sessions' uncommitted work (not touched by this change beyond the listed hunks)

`App.tsx`, `routes/Rail.tsx`, `routes/AppShell.tsx`, `routes/Tasks.tsx`, `features/WorkspaceOverview.tsx`,
`features/TopNavbar.tsx`, `packages/shared/src/api/client.ts`, `services/auth-svc/app/main.py`,
`services/auth-svc/app/admin/routes.py` — edited surgically (see COMPLETION_REPORT §C). Pre-existing diffs observed and left
alone: `apps/desktop/src/main/ipc-sender.ts` (lint-comment removal only), `apps/desktop/build/notarize.test.mjs` and
`main-window-lifecycle.test.ts` (doc references), `infra/caddy/*`, `docker-compose*.yml`, `.env*.example`.
