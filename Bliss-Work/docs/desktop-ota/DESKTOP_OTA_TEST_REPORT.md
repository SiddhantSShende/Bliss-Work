# Desktop OTA — test report

Executed 2026-12-07 on the shared VM. **Only throwaway sandbox containers and unit/component runners were used; no production
service, database or credential was touched.** Counts are copied from runner output; "not executed" means exactly that.

## 1. Results

| # | Suite / command | Result |
|---|---|---|
| 1 | `tools/dev/python-svc-sandbox.sh auth-svc` (whole auth-svc suite; disposable Postgres 17 + Redis, isolated network, repo read-only) | **1679 passed · 7 skipped · 1 error** (`tests/integration/test_admin_success_paths.py::test_platform_breakdown_marks_android_unavailable_never_fabricates_zero` needs a Docker socket for testcontainers, which the sandbox withholds — unrelated to this work, not hidden) |
| 2 | — of which new: `tests/test_feature_control_logic.py` | 70 passed |
| 3 | — of which new: `tests/integration/test_feature_control.py` | 38 passed |
| 4 | `packages/app` `npx vitest run` | **261 files · 2946 tests passed · 0 failed** |
| 5 | — of which new/changed for this work | `lib/featureControl/*.test.*` 6 files/139 tests; `routes/Rail.featureControl.test.tsx` 4; `features/admin/featureControlModel.test.ts` 10; `features/admin/FeatureControlSection.test.tsx` 8; existing `Rail.billing.test.tsx` (10) still passes after the Rail change |
| 6 | `packages/shared` `npx vitest run` | 42 files · 302 passed |
| 7 | `npx tsc --noEmit` in `packages/app`, `packages/shared`, `apps/desktop` | all exit 0 |
| 8 | `apps/desktop` `npx vitest run --passWithNoTests` | 43 files · 562 passed · **3 files could not load** (`notifier*.test.ts`, `notification-*.test.ts`: the Electron binary is not installed on this host; I did not run the `electron/install.js` download). Fuses, IPC-sender, window-open hardening and external-URL suites are among the passing files |
| 9 | `node scripts/check-locales.mjs` | OK — 8 locales match English, 24 namespaces |
| 10 | `node scripts/check-migrations.mjs` | OK (9 directories) |
| 11 | `npx eslint` on every changed/new `packages/app`, `packages/shared` source file | 0 errors; one unused-directive warning found and fixed; re-linted `lib/featureControl` after the fix (clean). The two other touched Python files were not linted (no Python linter run) |
| 12 | `scripts/check-migration-backcompat.mjs` | **Not meaningfully executed** (no merge base on this branch; the migration is untracked). The migration is purely additive |

## 2. What the tests prove (by area)

**Backend logic (70):** catalogue integrity, strict-schema accept/reject (types, unknown keys, unregistered ids, markup,
bad store URL, out-of-range TTL), diff and high-impact classification, precedence incl. parent rule and kill switches,
payload shape/ETag stability, version matrix, **golden fixture** equality.
**Backend integration (38, real Postgres):** migration idempotency + rollback script; 401/403 matrix (no token, org user,
org admin, super-admin on the client route); org admin cannot write its own override; end-to-end publish→client sees it;
kill switch; **org isolation both ways**; RLS enforced by direct SQL; append-only trigger refuses UPDATE/DELETE; 422 paths;
stale/concurrent writers (exactly one wins); preview writes nothing; history, audit-chain link, rollback, ineligible
rollback; version-policy states; unsupported schema/platform; no leakage of other orgs' data; 503 on DB failure.
**Client (139+):** schema accepts the server golden and rejects 30+ malformed payloads; Python↔TS **version matrix**
agreement; cache (corrupt ×11, expired, identity mismatch, future timestamp, oversized, storage that throws, no tokens);
controller with fake timers (cache-first start, offline, invalid response keeps old config, unexpected 304, 304 renews,
exponential backoff + ceiling + Retry-After, expiry at start and while running, single-flight, resume rate limit, org
switch discards a late answer, sign-out stops everything, config change applied while running); effective rules
(fail-closed, parent, kill beats flag, golden); components (route guard incl. direct navigation and escape hatch,
landing page, rail entries incl. mobile variant and Settings never removable, update gate states, store-URL `noopener`,
server text rendered as text not markup, banner dismissal by notice id).
**Admin UI (18):** draft↔document round-trip, no-noise empty document, org scope never emits global-only sections, other-locale
text preserved; publish needs preview + reason + confirmation, any edit invalidates preview/confirmation, conflict and
validation errors displayed, rollback gating and high-impact confirmation.

## 3. Not executed (and therefore not claimed)

* Any run in a real Electron window, on Windows, or from a Microsoft Store package; any browser/Playwright check.
* The Admin UI against a real auth-svc (only against a fake `AdminApi`).
* auth-svc with the production database role / production data volume (see SECURITY F8).
* Load or soak testing of `/config/client`; multi-instance race tests beyond the two-writer test.
* Windows sleep/resume; real clock-change behaviour (simulated with fake timers).
* `check-migration-backcompat.mjs`; the three Electron-binary-dependent desktop suites; the Docker-socket test above.
* Real Jenkins, deployment, staging.
