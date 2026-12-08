# Desktop OTA — implementation completion report

Date: 2026-12-07 · Branch: `Prod-Sid` (HEAD `aa98ba6f`, unchanged) · Companion documents: ARCHITECTURE_INVENTORY, IMPLEMENTATION,
API_CONTRACT, SECURITY, OPERATIONS_RUNBOOK, TEST_REPORT, RELEASE_CHECKLIST (same folder).

## A. Verdict

**IMPLEMENTED BUT PARTIALLY VERIFIED**

All eight phases are implemented in the working tree and pass automated tests, typechecks and static checks. The change has
**not** been run in a real Electron window, on Windows, from a Store package, against a staging or production database
role, or through a browser; it is uncommitted and undeployed. It is not claimed production-ready.

## B. Implementation summary

* **Backend (auth-svc, migration 0044):** append-only, hash-audited, RLS-protected revisions of a strictly validated
  configuration document (global + per-organisation); client endpoint `GET /config/client` with ETag/304; admin API with
  preview, publish, kill switch, rollback, history, effective view; optimistic concurrency; confirmation for high-impact
  changes; permissions `features:view` / `features:manage`.
* **Desktop client:** strict re-validation, validated identity-bound cache, refresh controller (backoff, jitter, expiry,
  resume), route/nav/dashboard gating, update-required gate, announcement/update banners, 9-language strings. Active only in
  the Electron build; web/mobile/sticky windows unchanged.
* **Admin UI:** "Desktop controls" section with preview-before-publish, mandatory reason, forced confirmation, history and rollback.
* **Not built, by design:** remote code, bundles, CSS, HTML, arbitrary layouts, push delivery, server-side enforcement.

## C. Changed files

Paths relative to `Bliss-Work/`. **New** unless marked *edited*. "Tests" names the covering suite.

| File | Purpose / change | Tests |
|---|---|---|
| `services/auth-svc/migrations/0044_desktop_feature_control.sql` | revisions table, append-only trigger, forced RLS, indexes | integration (migration, trigger, RLS) |
| `services/auth-svc/rollback/0044_desktop_feature_control_down.sql` | manual rollback (drops history) | integration (rollback script) |
| `services/auth-svc/app/feature_control/{__init__,catalogue,versions,schema,resolve,store}.py` | catalogue, version compare, strict schema/diff/impact, precedence + payload + ETag, persistence + audit | `test_feature_control_logic.py`, integration |
| `…/feature_control/client_routes.py`, `admin_routes.py` | org-session client endpoint; admin API | integration |
| `services/auth-svc/app/main.py` *(edited, +4 lines)* | include the two routers | integration |
| `services/auth-svc/app/admin/routes.py` *(edited, 2 permission names)* | `features:view`, `features:manage` | integration (403 matrix) |
| `services/auth-svc/tests/test_feature_control_logic.py`, `tests/integration/test_feature_control.py` | 70 + 38 tests | — |
| `contracts/desktop-ota/client-config.v1.golden.json`, `version-policy.matrix.json` | cross-language fixtures | Python + TS |
| `packages/shared/src/api/featureControlClient.ts`; `client.ts` *(edited)*; `index.ts` *(edited)* | typed client (`clientConfig`, 304 handling, 64 KB cap) | app controller tests via fake fetcher |
| `packages/app/src/lib/featureControl/*` (catalogue, version, schema, effective, cache, controller, Provider, FeatureRoute, UpdateGate, ConfigBanner, testSupport, index + 6 test files) | client library and components | 139 tests |
| `packages/app/src/App.tsx` *(edited)* | provider, update gate, module routes wrapped, default landing | components + full suite |
| `routes/Rail.tsx`, `routes/AppShell.tsx`, `features/TopNavbar.tsx`, `routes/Tasks.tsx`, `features/WorkspaceOverview.tsx` *(edited)* | nav filtering, list-pane suppression, landing, export gating, widget layout | `Rail.featureControl.test.tsx`, `Rail.billing.test.tsx`, full suite |
| `packages/app/src/features/admin/{FeatureControlSection.tsx,featureControlModel.ts}` + 2 test files; `AdminPanel.tsx` *(edited)* | admin UI | 18 tests |
| `packages/app/src/i18n/locales/{en,de,es,fr,hi,ja,ko,pt,zh}/featureControl.json` | user-facing strings | `check-locales.mjs` |
| `docs/desktop-ota/*.md` (8) | documentation | — |

Imports in `Rail`/`AppShell`/`Tasks`/`WorkspaceOverview`/`TopNavbar` deliberately target narrow modules, not the barrel,
to avoid pulling `signOut`→telemetry into every test and shell module (this broke `Rail.billing.test.tsx` once and was fixed).
Other sessions' hunks in the edited shared files were preserved; see INVENTORY §4.

## D. Architecture

See IMPLEMENTATION.md. In short: `Admin UI → /admin/v1/feature-control → revisions (RLS, append-only) → /config/client (org
from JWT) → validated cache + controller → hooks → gated routes/nav/widgets`. Config is data validated at both ends.

## E. API contract

See API_CONTRACT.md (schema v1, ETag/304, error codes, precedence, compatibility). Golden fixtures keep Python and
TypeScript in lock-step.

## F. Security assessment

See SECURITY.md. Electron security architecture **unchanged** (no OTA edits under `apps/desktop`). No critical/high findings.
Open: F1 UI-level enforcement only (Medium, by design); F2 operator-credential impact mitigated not eliminated; F4 admin client
signs out on any 403 (pre-existing); F7 migration-order blocker (0043) and F8 prod DB role **unverified**.

## G. Testing evidence

Commands (from `Bliss-Work/`): `tools/dev/python-svc-sandbox.sh auth-svc` · `cd packages/app && npx vitest run` ·
`cd packages/shared && npx vitest run` · `npx tsc --noEmit` (app, shared, apps/desktop) · `cd apps/desktop && npx vitest run
--passWithNoTests` · `node scripts/check-locales.mjs` · `node scripts/check-migrations.mjs` · `npx eslint <changed files>`.

| Suite | Passed | Failed | Skipped | Not executed / errored |
|---|---|---|---|---|
| auth-svc (whole) | 1679 | 0 | 7 | 1 error (testcontainers needs Docker socket) |
| — new logic / integration | 70 / 38 | 0 | 0 | — |
| packages/app | 2946 (261 files) | 0 | 0 | — |
| packages/shared | 302 (42 files) | 0 | 0 | — |
| apps/desktop | 562 (43 files) | 0 | 0 | 3 files could not load (no Electron binary) |
| typecheck ×3, locales, migrations policy | pass | 0 | — | — |
| `check-migration-backcompat.mjs` | — | — | — | not meaningfully run |
| Electron/Windows/Store/browser/staging/prod | — | — | — | **not executed** |

Detail and limits: TEST_REPORT.md.

## H. Compatibility

* **Older desktop builds** (pre-OTA): never call the endpoint; unaffected and **not controllable**. This is the main limit
  of version enforcement.
* **New client, old server:** 404 → ordinary failure → defaults (everything on). **New server, old clients:** inert.
* **Web / mobile / sticky windows:** provider inert; no request, no gating.
* **Schema:** v1; additive evolution via ignored unknown ids; breaking change ⇒ v2 served alongside.
* **Legacy domains** (`communication.rnrtechs.com` era, IPv6-only VPS, unreachable from this VM): not tested. Builds from that
  origin work only if their API base serves an auth-svc with 0044 — verify per origin before relying on it.

## I. Microsoft Store readiness

* Remote **code** is not downloaded or executed; the payload is data, the Store link is allow-listed. This should be compatible
  with Store policy on code delivery, but that is my reading, not a certification outcome.
* `appx` identity/publisher present in `package.json`; **not verified** against Partner Center. Store builds already skip
  `electron-updater` (`process.windowsStore`).
* No new permissions, capabilities, native modules, network origins or preload APIs were added.
* Not done: building the Store package, WACK, a Windows smoke test, submission **[APPROVAL]**.

## J. Outstanding work

| Item | Priority |
|---|---|
| Resolve `0043`/donation start-up blocker; verify `0044` under the real prod DB role in staging (F7/F8) | **Blocker** for deploy |
| Windows/Electron smoke test of all RUNBOOK scenarios; build Store package on a build host | High |
| Server-side enforcement: client-version/feature header + per-service checks | Medium (closes F1) |
| Gate sticky windows, notification toasts, incoming-call UI behind module flags | Medium |
| Admin client: don't treat 403-for-permission as session expiry (F4) | Low |
| Push/short-poll for emergency kills; dashboard/AppShell component tests with the real widgets | Low |
| Split other sessions' hunks from shared files before any commit | Before commit |

## K. Operational status confirmations

* Nothing committed (HEAD still `aa98ba6f`; nothing staged) · nothing pushed · nothing deployed.
* No production container or service restarted; no production infrastructure or configuration changed; no production secret read or modified.
* No production database touched; no production migration run. All DB work used disposable, network-isolated sandbox containers that were removed on exit.
* No new environment file, microservice, or dependency.
* No other session's work overwritten, reverted, staged or discarded; unrelated diffs observed (`ipc-sender.ts`, Caddy, compose, `.env*.example`, desktop test comments, shared-client deletions) were left exactly as found.
* One sandbox-container listing during final checks belonged to another session's run; nothing was removed.

## L. Final recommendation

Treat as **ready for owner review and staging validation, not for production**. Next steps in order: (1) owner reviews and
separates other sessions' hunks; (2) resolve F7/F8 in staging with the real role; (3) Windows smoke test of the RUNBOOK
scenarios from a Store-style build; (4) only then approve a deploy and a Store submission. Until a Store build containing
this client is live, nothing published through the Admin Panel changes what existing users see.
