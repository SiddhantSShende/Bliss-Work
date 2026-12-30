# Desktop OTA — completion report and verification record

Audience: owner/reviewer deciding on merge, staging and Store submission; QA planning the Windows smoke test.
Purpose: dated record (2026-12-07) of the verdict, changed files, compatibility, test evidence and outstanding work.
Design is in `DESKTOP_OTA_IMPLEMENTATION.md`; this file is the historical/verification record and is on
`infra/policy/retired-domains.allow` (it names a retired host in §3 as evidence; keep that wording or update the allow-list).

Date of record: 2026-12-07 · Branch `Prod-Sid` (HEAD then `aa98ba6f`). Current HEAD at consolidation: `275ae9a5`; the
files below are tracked in git as of that commit, i.e. they have since been committed — **whether they were deployed is
Unverified** (check before relying on it).

## 1. Verdict

**IMPLEMENTED BUT PARTIALLY VERIFIED** (status vocabulary preserved from 2026-12-07).

All eight phases were implemented in the working tree and pass automated tests, typechecks and static checks. The change
was **not** run in a real Electron window, on Windows, from a Store package, against a staging or production database
role, or through a browser. It was uncommitted and undeployed when written. It is not claimed production-ready.
Recommendation then: ready for owner review and staging validation, **not** production. Order: (1) owner reviews and
separates other sessions' hunks; (2) resolve F7/F8 in staging with the real role; (3) Windows smoke test of the
`DESKTOP_OTA_OPERATIONS_RUNBOOK.md` scenarios from a Store-style build; (4) only then approve a deploy and a Store
submission. Until a Store build containing this client is live, nothing published through the Admin Panel changes what
existing users see.

## 2. What was built (summary)

* **Backend (auth-svc, migration `0044`):** append-only, hash-audited, RLS-protected revisions of a strictly validated
  configuration document (global + per-organisation); `GET /config/client` with ETag/304; admin API with preview, publish,
  kill switch, rollback, history, effective view; optimistic concurrency; confirmation for high-impact changes; permissions
  `features:view` / `features:manage`.
* **Desktop client:** strict re-validation, validated identity-bound cache, refresh controller (backoff, jitter, expiry,
  resume), route/nav/dashboard gating, update-required gate, announcement/update banners, 9-language strings. Active only
  in the Electron build.
* **Admin UI:** "Desktop controls" with preview-before-publish, mandatory reason, forced confirmation, history, rollback.
* **Not built, by design:** remote code, bundles, CSS, HTML, arbitrary layouts, push delivery, server-side enforcement.
* Electron security architecture unchanged (no OTA edits under `apps/desktop`); no new env file, microservice,
  dependency, permission, capability, native module, network origin or preload API.

## 3. Compatibility

* **Older desktop builds** (pre-OTA): never call the endpoint; unaffected and **not controllable**. Main limit of version enforcement.
* **New client, old server:** 404 → ordinary failure → defaults. **New server, old clients:** inert.
* **Web / mobile / sticky windows:** provider inert (the mobile app has its own provider; see `docs/mobile-ota/`).
* **Schema:** v1; additive evolution via ignored unknown ids; breaking change ⇒ v2 served alongside.
* **Legacy domains** (the `communication.rnrtechs.com` era, an IPv6-only VPS unreachable from the build VM; retired
  2026-12-29): not tested. Builds from that origin work only if their API base serves an auth-svc with `0044`; verify per
  origin before relying on it (now largely moot after the retirement; **Unverified**).

## 4. Microsoft Store readiness (as assessed 2026-12-07)

* Remote **code** is not downloaded or executed; the payload is data, the Store link is allow-listed. Believed compatible
  with Store policy on code delivery — the author's reading, **not** a certification outcome.
* `appx` identity/publisher present in `apps/desktop/package.json` (`SiddhantSShende.BlissWork`); **not verified** against
  Partner Center. Store builds already skip `electron-updater` (`process.windowsStore`).
* Not done: building the Store package, WACK, a Windows smoke test, submission **[APPROVAL]**.
  Broader Store readiness: `../operations/MICROSOFT_STORE_READINESS.md`.

## 5. Changed files

Paths relative to `Bliss-Work/`. All new unless marked *edited*.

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
| `packages/app/src/i18n/locales/{en,de,es,fr,hi,ja,ko,pt,zh}/featureControl.json` | user-facing strings | `scripts/check-locales.mjs` |

Other sessions' hunks in the edited shared files were preserved at the time (they had to be split before commit).
Pre-existing, unrelated diffs observed and left alone then: `apps/desktop/src/main/ipc-sender.ts` (lint-comment removal),
`apps/desktop/build/notarize.test.mjs` and `main-window-lifecycle.test.ts` (doc references), `infra/caddy/*`,
`docker-compose*.yml`, `.env*.example`.

## 6. Verification record (executed 2026-12-07)

Method: shared prod-class VM, **only throwaway sandbox containers and unit/component runners**; no production service,
database or credential touched. Counts copied from runner output. Commands (from `Bliss-Work/`):
`tools/dev/python-svc-sandbox.sh auth-svc` (disposable Postgres 17 + Redis, isolated network, repo read-only) ·
`cd packages/app && npx vitest run` · `cd packages/shared && npx vitest run` · `npx tsc --noEmit` (app, shared,
apps/desktop) · `cd apps/desktop && npx vitest run --passWithNoTests` · `node scripts/check-locales.mjs` ·
`node scripts/check-migrations.mjs` · `npx eslint <changed files>`.

| Suite | Passed | Failed | Skipped | Not executed / errored |
|---|---|---|---|---|
| auth-svc (whole) | 1679 | 0 | 7 | 1 error: `tests/integration/test_admin_success_paths.py::test_platform_breakdown_marks_android_unavailable_never_fabricates_zero` needs a Docker socket (testcontainers) the sandbox withholds; unrelated, not hidden |
| — new logic / integration | 70 / 38 | 0 | 0 | — |
| packages/app | 2946 (261 files) | 0 | 0 | — |
| packages/shared | 302 (42 files) | 0 | 0 | — |
| apps/desktop | 562 (43 files) | 0 | 0 | 3 files could not load (`notifier*.test.ts`, `notification-*.test.ts`): Electron binary not installed on the host (`electron/install.js` not run). Fuses, IPC-sender, window-open hardening and external-URL suites are among the passing files |
| `tsc --noEmit` ×3, locales (8 locales match English, 24 namespaces), migrations policy (9 directories) | pass | 0 | — | — |
| `npx eslint` on changed `packages/app`/`packages/shared` sources | 0 errors (one unused-directive warning fixed, re-linted clean) | — | — | The two touched Python files were not linted |
| `scripts/check-migration-backcompat.mjs` | — | — | — | **Not meaningfully executed** (no merge base on the branch; migration was untracked). Migration is purely additive |

What the tests prove:

* **Backend logic (70):** catalogue integrity, strict-schema accept/reject (types, unknown keys, unregistered ids, markup,
  bad store URL, out-of-range TTL), diff and high-impact classification, precedence incl. parent rule and kill switches,
  payload shape/ETag stability, version matrix, **golden fixture** equality.
* **Backend integration (38, real Postgres):** migration idempotency + rollback script; 401/403 matrix (no token, org user,
  org admin, super-admin on the client route); org admin cannot write its own override; end-to-end publish→client sees it;
  kill switch; **org isolation both ways**; RLS enforced by direct SQL; append-only trigger refuses UPDATE/DELETE; 422
  paths; stale/concurrent writers (exactly one wins); preview writes nothing; history, audit-chain link, rollback,
  ineligible rollback; version-policy states; unsupported schema/platform; no leakage of other orgs' data; 503 on DB failure.
* **Client (139+):** schema accepts the golden and rejects 30+ malformed payloads; Python↔TS **version matrix** agreement;
  cache (corrupt ×11, expired, identity mismatch, future timestamp, oversized, throwing storage, no tokens); controller
  with fake timers (cache-first start, offline, invalid response keeps old config, unexpected 304, 304 renews,
  exponential backoff + ceiling + Retry-After, expiry at start and while running, single-flight, resume rate limit, org
  switch discards a late answer, sign-out stops everything, config change applied while running); effective rules
  (fail-closed, parent, kill beats flag, golden); components (route guard incl. direct navigation and escape hatch,
  landing page, rail entries incl. mobile variant and Settings never removable, update gate states, store-URL
  `noopener`, server text rendered as text not markup, banner dismissal by notice id).
* **Admin UI (18):** draft↔document round-trip, no-noise empty document, org scope never emits global-only sections,
  other-locale text preserved; publish needs preview + reason + confirmation, any edit invalidates preview/confirmation,
  conflict and validation errors displayed, rollback gating and high-impact confirmation.

**Not executed (and therefore not claimed):**

* Any run in a real Electron window, on Windows, or from a Microsoft Store package; any browser/Playwright check.
* The Admin UI against a real auth-svc (only against a fake `AdminApi`).
* auth-svc with the production database role / production data volume (see `DESKTOP_OTA_SECURITY.md` F8).
* Load or soak testing of `/config/client`; multi-instance race tests beyond the two-writer test.
* Windows sleep/resume; real clock-change behaviour (simulated with fake timers).
* `check-migration-backcompat.mjs`; the three Electron-binary-dependent desktop suites; the Docker-socket test above.
* Real Jenkins, deployment, staging.

Later mobile work re-ran the whole `packages/app` suite (2999 passed) and the desktop golden fixture unchanged
(`docs/mobile-ota/MOBILE_OTA_IMPLEMENTATION.md`, Verification record).

## 7. Security status (details in `DESKTOP_OTA_SECURITY.md`)

No critical/high findings. Open: F1 UI-level enforcement only (Medium, by design); F2 operator-credential impact
mitigated not eliminated; F4 admin client signs out on any 403 (pre-existing); F7 migration-order blocker (`0043`) and F8
prod DB role **Unverified**.

## 8. Outstanding work (as of 2026-12-07; none re-confirmed as done)

| Item | Priority |
|---|---|
| Resolve the `0043`/donation start-up blocker; verify `0044` under the real prod DB role in staging (F7/F8). Note: `0043` is now `0043_remove_donation_schema.sql` and migrations `0045`–`0048` exist after `0044` — re-assess **Unverified** | **Blocker** for deploy |
| Windows/Electron smoke test of all runbook scenarios; build Store package on a build host | High |
| Server-side enforcement: client-version/feature header + per-service checks | Medium (closes F1) |
| Gate sticky windows, notification toasts, incoming-call UI behind module flags | Medium |
| Admin client: don't treat 403-for-permission as session expiry (F4) | Low |
| Push/short-poll for emergency kills; dashboard/AppShell component tests with the real widgets | Low |
| Split other sessions' hunks from shared files before any commit | Before commit (commit has since happened; **Unverified** whether split) |

## 9. Operational status at 2026-12-07

Not committed (HEAD `aa98ba6f`, nothing staged) · not pushed · not deployed · no production container/service restarted ·
no production infrastructure, configuration, secret or database touched; no production migration run · all DB work used
disposable, network-isolated sandbox containers removed on exit · no new environment file, microservice or dependency ·
no other session's work overwritten, reverted, staged or discarded.

## Related documentation

* `DESKTOP_OTA_IMPLEMENTATION.md` · `DESKTOP_OTA_API_CONTRACT.md` · `DESKTOP_OTA_SECURITY.md` ·
  `DESKTOP_OTA_OPERATIONS_RUNBOOK.md` (includes the release checklist).
* **Former documents** (tracked; `git show 275ae9a5:Bliss-Work/docs/desktop-ota/<name>`): `DESKTOP_OTA_TEST_REPORT.md`
  (merged as §6). Duplicate summaries of architecture, API, security and runbook sections (old §B/D/E/F/H–L) were dropped
  in favour of the owning documents.

Last verified 2026-12-30 (file paths, migration names; test counts are the 2026-12-07 figures, not re-run).
