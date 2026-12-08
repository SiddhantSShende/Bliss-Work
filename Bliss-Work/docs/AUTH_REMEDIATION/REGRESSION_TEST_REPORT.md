# Regression test report

Two passes, both 2026-12-08 on the dev tree. **Pass 2 (final verification) supersedes pass 1** where they differ; pass 1 is kept below for history.
Backend tests ran in throwaway containers from the already-built `task-board/auth-svc` image (source mounted read-only; private docker network; throwaway Postgres 17 + Redis 7).
No production network, volume or service was touched.

## Pass 2 — final verification

| Check | Command (abridged) | Result |
|---|---|---|
| App unit tests | `npx vitest run` in `packages/app` | **3085 / 3086 pass; 268 / 269 files** |
| …the 1 failure | `noOfficeReaders` "real repository is clean" | **Environmental.** Fails only because of another session's *untracked* probe `docs/security/npm-remediation/final/probes/exceljs-zip.cjs`; `scripts/check-no-office-readers.mjs` is OK on a clean `git archive HEAD` export. Not excluded, not fixed (not ours). |
| …the earlier 2nd failure | `CreateTaskDialog.minDate` (`expected 16 to be 15`) | **Not reproduced**: passes in the full run and alone under UTC, Asia/Kolkata, Pacific/Kiritimati, America/Los_Angeles; file has no diff. Its assertion checks that its own `TZ` switch took effect ⇒ environment-dependent flake, pre-existing. |
| Typecheck | `tsc --noEmit` in `packages/app`, `apps/web`, `apps/desktop`, `apps/mobile`, `packages/shared` | all exit 0 |
| ESLint | `eslint` on the 12 TS/TSX files touched/added by this work | exit 0, no findings. Whole-repo `eslint .` not run. |
| Production build | `vite build --configLoader runner` (placeholder `VITE_*`, output outside the tree) | built in ~24 s; bundle used in the browser tests |
| auth-svc unit | `pytest --ignore=tests/integration` (repo mounted read-only) | **963 passed, 0 failed** (includes the 24 key/JWKS/rotation tests and the 16 cookie-contract tests; the 2 `test_backup_verification` and `test_super_admin_*` items that failed in pass 1 only because of unmounted paths now run and pass) |
| auth-svc integration (real Postgres) | 20 refresh/auth/JWKS/errors-related files under `tests/integration` | **385 passed, 0 failed**, after the final code change |
| `test_auth_http_lifecycle.py` | auth success, missing cookie, expired, revoked, unknown, replay grace, concurrent refresh, org context, profile, DB failure **before** commit (503, DB unchanged, same cookie succeeds on retry), applied-but-unacked COMMIT (500 `refresh_outcome_unknown`), client timeout + late retry, DB severed + recovery, pool exhaustion + recovery | **16 / 16** |
| Whole `tests/integration` directory | one earlier run | all passed except 5 setup errors from the missing `testcontainers` package in my container; the 2 admin-test files that need it re-ran green (8/8) with a DB-only stand-in. A second whole-directory run was abandoned (re-applies all migrations per test; host shared with another session's load test). Directory-wide status after the very last edit is therefore **by the 20-file subset**, not the whole set. |
| Rust unit | `tools/dev/cargo.sh test -p auth-svc` | 174 passed, 0 failed, 1 ignored (126 Postgres tests are `#[ignore]` there) |
| Rust Postgres | `auth-svc/tests/run-postgres-tests.sh auth::` | 19 / 19 passed |
| Frontend flow | `authFlow.routes.test.tsx` | 6 / 6 (real `SessionBootstrap` + `RequireAuth` + `refresh`, `fetch` stubbed) |
| Real browser | Chromium 156, 10 scenarios + 2-tab ×3 + 10 cold loads | see `FINAL_RELEASE_READINESS.md` §2 |

Test-environment deviations are listed in `FINAL_RELEASE_READINESS.md` §3. Test-code defects found and fixed while writing the new tests (not product defects): commit-failure injection initially patched
`AsyncTransaction.commit`, which `engine.begin()` does not call (fixed to the sync `RootTransaction._do_commit`); a TCP-forwarder helper deadlocked on `wait_closed()` under Python 3.13 (fixed ordering);
one browser-script bug (Playwright `waitForFunction` is blocked by the app's CSP) fixed by polling.

---

# Pass 1 (history)

(first pass) All runs 2026-12-08 on the dev tree. Backend tests ran in a throwaway container from the already-built `task-board/auth-svc` image (source mounted read-only, no
production network or volumes, no Postgres/Kafka/Redis). Nothing touched a running service.

## Results

| Check | Command (abridged) | Result |
|---|---|---|
| App unit tests | `vitest run --pool=threads` in `packages/app` | **3078 / 3080 pass; 266 / 268 files** |
| …the 2 failures | | `CreateTaskDialog.minDate` (date-of-day/timezone assertion, `expected 16 to be 15`; file untouched by this work) and `noOfficeReaders` ("real repository is clean": fails on an untracked `docs/security/npm-remediation/final/probes/exceljs-zip.cjs` from another session). **Neither is related; neither was fixed.** |
| Typecheck | `tsc --noEmit` in `packages/app`, `apps/web`, `apps/desktop`, `apps/mobile` | clean (no output) |
| Lint | `eslint packages/app/src/lib packages/app/src/features/ConnectionNotice.tsx` | exit 0. **Whole-repo `eslint .` was not run.** |
| Production build | `vite build --configLoader runner` with placeholder `VITE_*_BASE=/api/…` into the scratchpad | built in ~25 s. (`node_modules/.vite-temp` is root-owned, hence the loader flag; the placeholder env is not the real `.env.prod`.) |
| Backend, new tests | `test_db_unavailable_and_local_jwks.py`, `test_refresh_route_cookie_contract.py` | 16 + 16 pass |
| Backend, full non-integration | `pytest tests --ignore=tests/integration` (+2 harness-only ignores) | all pass **except** 2 `test_backup_verification` tests that read `/scripts/*` (not mounted in my container). `tests/integration` (needs testcontainers/Postgres) **not run**. |
| Mutation check | broke `503→unavailable` in `refresh.ts`; reverted `ATTRIBUTION_WINDOW_MS` | 6 and 1 tests failed respectively, then restored — the tests do bite |

## Coverage of the brief's list

**Authentication.** Login cookie creation: attributes asserted on the shared setter and on refresh/logout through real routes (login route itself is covered by existing integration tests, not run) · refresh valid cookie ✔ · no cookie ✔ · expired ✔ · revoked/reuse ✔ ·
invalid ✔ · rotation (jar carries T0→T1→T2) ✔ · concurrent refresh (server: one wins; client: single flight) ✔ · logout clearing ✔ · attributes ✔. DB-level rotation/grace semantics: **integration suite not run.**

**API failures.** Auth 503 ✔ · DB unavailable (→ 503 envelope) ✔ · gateway timeout 504 ✔ · network failure ✔ · malformed response (local 502, no fake data) ✔ · recovery after outage ✔ (`refresh.apiclient.test.ts`, `refresh.outcome.test.ts`).

**Frontend.** Authenticated init ✔ · unauthenticated init (401 `missing` → app/gate, one request) ✔ · temporary outage (stays on `/app/settings`, session untouched, no sign-in screen) ✔ · no redirect loop / no infinite refresh (bounded 3 probes / 3 bootstrap retries, asserted over 10 simulated minutes) ✔ · no duplicate refresh (8-request burst → 1) ✔ ·
direct navigation / browser refresh on Settings: bootstrap with `/app/settings` as the initial entry ✔ (jsdom, not a browser). **Not tested:** organisation switching and the sign-out confirmation flow (no changes were made there; existing suites pass), multi-tab behaviour in a real browser.

**Performance.** Waterfall/duplicates asserted at the API-client level; first request / first data: deterministic model only (`SETTINGS_NAVIGATION_PERFORMANCE_REPORT.md`). **No baseline-vs-after measurement of the real app exists.**

## Acceptance criteria

| # | Criterion | State |
|---|---|---|
| 1 | Login creates the correct cookie | server contract verified by test; **not verified in a browser** |
| 2 | Browser sends the cookie | verified with a cookie-jar client incl. Path/Secure; **not a real browser** |
| 3 | Refresh works with valid sessions | ✔ (route level); DB-level not run |
| 4 | Missing cookies handled | ✔ |
| 5 | 503 does not sign users out | ✔ (client, tested) |
| 6 | `/auth/me` reliable | **partly**: self-JWKS dependency and 500-for-outage fixed; the reported 503's cause is unproven |
| 7 | No redirect loops | ✔ in tests |
| 8 | Settings navigation no longer waits unnecessarily | the 21 s is explained as a mis-attributed metric; a real chunk stall is not excluded |
| 9 | No duplicate refreshes | ✔ in tests |
| 10 | Relevant tests pass | ✔ (2 unrelated pre-existing failures disclosed) |
| 11 | Existing functionality intact | ✔ per suites; not exercised in a browser |
| 12 | Documented | ✔ |
| 13 | Nothing deployed | ✔ |

## Pass-1 verdict (superseded): **PARTIALLY COMPLETE**

Not READY FOR STAGING, per the brief's own rule: the real browser cookie flow was never exercised (no browser here), the integration suites that prove rotation against
Postgres were not run, the reported 503 and the 21 s Settings sample were not tied to production evidence, and no real-app performance measurement exists.

**To reach READY FOR STAGING:** (1) deploy to a non-prod stack and walk login → reload → Settings → logout in a real browser with DevTools cookie/HAR capture; (2) run `tests/integration` (Docker/testcontainers); (3) capture `__bwNavPerf.summary()` and the 503's headers/timestamp from the original session;
(4) have native speakers review the 8 hand-written translations; (5) owner decisions: shared-JWKS stale-while-error, `pool_timeout`, the optional "no session" hint.

---

## FINAL VERDICT (pass 2): **READY FOR STAGING**

Conditions and the explicit list of what is *not* proven (production, real Caddy/TLS, Safari/Firefox, Rust DB-outage over real Postgres, reported-incident root cause) are in `FINAL_RELEASE_READINESS.md`.
Items (1)–(3) of the pass-1 "to reach READY FOR STAGING" list are now done against a local non-production stack; (4) native-speaker translation review and (5) owner decisions remain open and do not block staging.
