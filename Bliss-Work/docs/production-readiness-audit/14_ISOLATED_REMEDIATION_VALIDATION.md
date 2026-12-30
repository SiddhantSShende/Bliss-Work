# 14 — Isolated Remediation Validation

_2026-12-07 · round 1 halted 04:52 UTC · round 2 05:21–07:41 UTC · patch `/home/blisswork/projects/Bliss-Work-remediation.patch` · raw evidence `/home/blisswork/projects/Bliss-Work-validation-logs/`_ **Audience:** engineers, security auditors and operators. **Purpose:** results of validating the remediation patch on an isolated stack (builds, tests, defects F1-F9, remaining blockers). **Point-in-time record, 2026-12-05/07 — historical; do not read as current state (see docs/README.md and the owning documents).** *(Corrected 2026-12-30: the patch is now `/home/blisswork/archive/projects/Bliss-Work-remediation.patch` and the raw evidence `/home/blisswork/archive/projects/Bliss-Work-validation-logs/`; the validation worktree `~/projects/Bliss-Work-validation` no longer exists.)*

## Decision

**2. PARTIALLY PASSED.**

The patch applies cleanly, builds where it was built, and the database-level behaviours that were tested (RLS on `task_discussions`, the migration runner, the billing 0014 two-row scenario, per-service env isolation) work as intended on an isolated stack. It is **not ready to progress**, for three reasons:

* **Verified defects (section 11):** 8 new defects introduced by the patch (F1–F8: 3 in product code or behaviour, 1 code-or-test mismatch, 4 in new or stale tests), plus 1 pre-existing problem that the new CI job will hit (F9). Four findings are marked FAILED VERIFICATION.
* **Deferred or not run:** the Rust workspace was deliberately not built (DEFERRED), and the security controls Kafka SASL/ACLs and RBAC/WebSocket authorization were not exercised, nor were Electron and mobile packaging.
* **Findings:** of 196 findings, only 1 is VERIFIED FIXED and 7 are PARTIALLY VERIFIED. 145 stay NOT VERIFIED.

Passing tests here does not authorize deployment. Nothing was committed, pushed, deployed or restarted, and the production database was never touched.

## 1. Host safety

* **Production on this VM:** compose project `task-board-prod`, 30 containers healthy, including the production PostgreSQL, Redis and Kafka.
* **Round 1 (04:21–04:52):** stopped by my own watchdog when load1 reached 34.4 on 32 CPUs (limit 22). It killed only containers labelled `com.bwval=1`. Evidence in `round1_evidence/` (STOP, `watchdog.log`).
* **Round 2:** resumed only after the stop condition was left unchanged. I did not raise limits. Measures taken: one workload at a time, 1–2 CPU quotas, `GOMAXPROCS=2`, `nice`, a second soft guard that aborts the test container at load1 > 16 (never triggered), memory guard of 9 GB free before each job, STOP-file checks between steps.
* **No stop condition tripped in round 2.** No soft stops. No tests were stopped by safety controls in round 2.
* **Production state at the end:** all 30 prod containers identical to the 04:38 baseline (restart count, status, health, StartedAt). The live HEAD is still `aa98ba6f`. The live working tree shows many modified files from other sessions that I did not create or inspect (per your instruction).
* **Process correction recorded:** my first prod-state template failed on a container without a healthcheck and printed a spurious "unchanged"; it was redone with a robust template before round 2. Two of my own harness bugs also cost time (a package-filter argument, a Python integration runner that mis-set exit codes) and were fixed with the evidence kept, see `*.INVALID-runner-bug.log`.

### Host-resource measurements (round 2, 679 samples, 10 s apart)

| Measure | Value |
|---|---|
| Minimum MemAvailable | 12.3 GB (baseline ~19 GB) |
| Peak load1 | **7.15** (round 1 peak: 34.4) |
| Peak memory PSI (some, avg10) | 2.36 |
| Peak I/O PSI (some, avg10) | **32.5** (limit 40; reached during the auth-svc integration suite) |
| Minimum free disk | 84 GB (limit 45) |
| Peak validation memory | 3.5 GB |
| Swap | none |

Before/after snapshots for every significant workload are in `snapshots.log` (CPU PSI, memory PSI, I/O PSI, vmstat, docker stats, prod container count).

## 2. Isolation verification

* Dedicated compose project `bwval` from its own file (`stack/compose.yml`), **not** `docker-compose.prod.yml`. The prod file publishes 80/443/5432, mounts the host `/` and `docker.sock`, mounts `/home/ubuntu/...` paths and has a fixed project name, so it was never started. Full-stack service-to-service behaviour was therefore **not tested**.
* Network `bwval-net` (`internal: true`), named volumes only, **no published host ports**, random throwaway passwords, no prod secrets or volumes. PG 2 CPU/3 GB, Redis 0.5 CPU/512 MB, Kafka 2 CPU/2 GB.
* Evidence: `bwval` containers sit on `bwval-net` only; 0 of them are members of the prod network; the patched Postgres init script created all 9 per-service roles, none superuser or BYPASSRLS.
* Database-backed tests ran on `bwval-net`. Build, typecheck, lint and JS/Go dependency steps ran in throwaway containers on the default bridge (for package downloads) with no secrets and only read-only or volume mounts of the worktrees. No container mounted `docker.sock`, and tests needing Docker-in-Docker (testcontainers) were **BLOCKED**, not worked around.

## 3. Patch application and worktrees

* Worktree `/home/blisswork/projects/Bliss-Work-validation`, branch `audit/remediation-validation`, **HEAD `aa98ba6f`**, patch applied, uncommitted: 394 modified, 18 deleted, 115 new files (unchanged since round 1; `diff -rq` against the remediation export showed no differences).
* Baseline worktree `/home/blisswork/projects/Bliss-Work-baseline`, detached at `aa98ba6f`, clean (0 changes). Neither worktree was modified during comparison; scratch copies were made outside both when a hypothesis needed a code change.
* Live tree: not used as a working directory, not modified, patch not applied to it.

## 4. Build results by service

| Component | Command | Result |
|---|---|---|
| Go, 11 modules (golang:1.26) | `go build ./... && go vet ./...` (readonly mod mode) | **PASSED** (round 1; exit 0) |
| TypeScript (tsc --noEmit), 7 workspaces | `npx tsc --noEmit` per workspace, Node 22.23 | **6 PASSED, 1 pre-existing failure**: apps/mobile has 1 error (TS2741 in MailBox.tsx), identical on the baseline |
| npm install | `npm ci --ignore-scripts` (patched and baseline) | PASSED; the lockfile agrees with the patched package.json |
| ESLint | `npx eslint .` | **PASSED** on patched (exit 0); baseline exits 1 |
| Repo checks | `check:migrations`, `i18n:check`, `check:office-readers` | PASSED (both trees) |
| Python 3.13.18 | venv per service, `pip install -r requirements.txt -r requirements-dev.txt` | 7/7 installed, both trees |
| Python ruff / format | not run | **NOT RUN** (ruff 0.8.6 not installed in this round) |
| Rust workspace | none | **DEFERRED** by instruction (see section 7-D) |
| Electron packaging, Android/iOS builds, `vite build` | none | **NOT RUN** (no packaging toolchains; heavy) |

## 5. Test results by suite (patched vs unpatched baseline)

Counts are lines or summary figures from the logs. Go counts include sub-tests.

### Go (real PG17/Redis/Kafka on `bwval-net`, one package at a time)

| Suite | Patched | Baseline | Note |
|---|---|---|---|
| messaging-svc, no DB env (as CI ran) | 784 pass, 667 **skipped** | n/a | skips reported as success (TEST-01) |
| notification-svc, no DB env | 87 pass, 58 **skipped** | n/a | |
| messaging-svc full | 1390 pass, **1 fail**, 111 skip | n/a | fail is F1 (below) |
| messaging-svc `internal/store` | 619 pass, **1 fail**, 2 skip | 609 pass, 0 fail, 2 skip | F1 |
| messaging-svc `internal/api`, fresh DB per test | 365 pass, 4 fail, 1 skip | 360 pass, 4 fail, 1 skip | same 4 failures on both (3 sandbox sub-tests, pre-existing); 5 new tests pass, incl. TEN-01 |
| messaging-svc `internal/api` on a shared DB | 83 fail | 82 fail | harness: fixture re-applies all migrations and 0049 is not idempotent (pre-existing, F9) |
| messaging-svc `internal/middleware` | ok | ok | |
| notification-svc full | **145 pass, 0 fail, 0 skip** | n/a | |

### Python (patched / baseline), unit = `-m "not integration"`, integration = `-m integration` against the isolated PG

| Service | Unit | Integration |
|---|---|---|
| auth-svc | 4 fail, 840 pass, 5 skip, 5 errors / 804 pass, 4 skip, 5 errors | **759 pass, 7 skip** / 759 pass, 7 skip |
| task-svc | 2 fail, 248 pass / 216 pass | 2 fail, 324 pass, 1 error / 323 pass, 1 error |
| billing-svc | 2 fail, 124 pass, 2 errors / 46 pass, 2 errors | 130 pass / 125 pass |
| email-worker | 1 fail, 296 pass / 291 pass | no integration tests (exit 5) |
| integrations-svc | 2 fail, 191 pass / 176 pass | 49 pass / 49 pass |
| sticky-svc | 2 fail, 67 pass / 58 pass | 50 pass / 50 pass |
| telemetry-svc | 2 fail, 226 pass, 23 skip / 216 pass, 23 skip | DB suite: 11 fail, 48 pass, 2 skip, 96 errors on **both** trees (harness cannot run it; `test_validation_e2e.py` also fails to collect on both) |

The "errors" listed in the unit columns are tests in `tests/integration` that lack the `integration` marker and need Docker-in-Docker (BLOCKED). The 7 auth-svc integration skips need backup artifacts (BLOCKED). In CI, `pytest` is invoked with extra arguments; with the patch that alone makes the two super-admin tests fail (F3).

### TypeScript, JavaScript (vitest, jest; 2 workers)

| Workspace | Patched | Baseline |
|---|---|---|
| packages/shared | 318 pass, **1 fail** (319) | 302 pass |
| packages/ui | 122 pass | 122 pass |
| packages/app | 2820 pass | 2789 pass |
| apps/web | 48 pass | 45 pass |
| services/graph-gw | 12 pass | 12 pass |
| apps/desktop | 690 pass, **1 fail** (691) | 610 pass |
| apps/mobile (jest) | 1879 pass, 1 fail, 1 todo | 1873 pass, 1 fail, 1 todo (i18n catalog test fails on both) |

### Infrastructure static tests
`infra/tests` (compose env isolation, role-script fail-loud): **31 passed**. The Go suites were run with the Kafka and Redis env vars pointing at the isolated brokers; I did not tally Kafka- or Redis-specific outcomes separately. `infra/tests/test_topics_created.py` was not run.

## 6. Previously skipped tests: actual status

* **Mechanism confirmed (TEST-01).** DB-backed Go tests call `t.Skip` when `*_TEST_DATABASE_URL` and friends are unset. Without them messaging-svc reports 784 passes and 667 skips with exit 0, and notification-svc 87 passes and 58 skips with exit 0. Skips are only visible with `-v`.
* **With the isolated DB:** messaging-svc skips fell to 111, notification-svc to 0.
* **The remaining messaging-svc skips:** S3 integration 9 (no object store), ClamAV 7 (no clamd), LiveKit 3, 0049 snapshot tests 2 (need a production-like snapshot; **BLOCKED**, never taken from prod), sandbox-preview sub-tests 3, and two DB-env groups (`MESSAGING_API_TEST_DATABASE_URL` 79 and `MESSAGING_MW_TEST_DATABASE_URL` 7) that I re-ran with their own databases; they pass except for the pre-existing 82 shared-DB failures described above.
* **The CI job that executed zero tests:** not run here (CI itself was not run). The tests behind it ran locally as listed above.
* **Rust `#[ignore]` suites, Python telemetry DB suites:** not executed; see sections 5 and 7-D.

## 7. High-risk validations

| Item | Result | Evidence |
|---|---|---|
| **A. Env isolation** | **PARTIALLY VERIFIED** | Rendered `docker-compose.prod.yml` (dummy env, `-p bwval-render`, no containers): no service uses `env_file`; graph-gw has **0** sensitive names; ws-gateway has no DB or data secrets; each service gets only its own `*_DATABASE_URL` (except auth-svc, which also gets `BILLING_DATABASE_URL` and `AUDIT_ARCHIVE_DATABASE_URL`, flagged for review). Throwaway containers with the exact rendered env for graph-gw, ws-gateway and task-svc confirmed it. A missing required var (`AUTH_DB_PASSWORD`) makes `compose config` fail with an explicit error. Services were **not started** with their env, so startup and preflight behaviour is untested. The baseline cannot be rendered without `.env.prod` (not touched). |
| **B. Migration 0053 (RLS, `task_discussions`)** | **VERIFIED (database level)** | All 57 messaging migrations applied as a NOSUPERUSER NOBYPASSRLS owner. RLS enabled and forced, one policy. With 3 synthetic rows in 2 orgs: no context sees 0; org A sees 2; org B sees 1; bypass sees 3; a cross-tenant INSERT is refused; cross-tenant UPDATE/DELETE touch 0 rows; context does not survive COMMIT on the same connection; a malformed org id raises an error (no data); re-applying 0053 is idempotent; disabling RLS works inside a transaction and rolls back. A superuser still sees everything (documented caveat). One existing test needs an org-scoped query (F1). Background workers were covered only by the Go suites. |
| **C. Migration runner** | **PARTIALLY VERIFIED** | Executed for billing-svc: 3 concurrent boots on an empty DB apply 14 files exactly once; a failing migration keeps earlier files and stops later ones; recovery after the fix; steady-state boot applies 0; strict mode refuses a tampered checksum and default mode logs drift; an upgrade from the baseline ledger works. Not exercised for the other 6 Python services, the Rust runner, the lock-wait bound, or the Go runner except through its test suite. The new runner unit tests fail in all 7 services (F2). |
| **D. Cargo.lock / Rust** | **DEFERRED** | By instruction no Rust build or test was run. Static only: the lock diff is one line (`tracing` added to `bliss-kafka`), consistent with its Cargo.toml; 416 packages, no unresolved dependency references; `rustfmt --check` shows the same 24 diffs in the same 2 files as the baseline. `cargo build --locked` and all Rust tests remain outstanding. |
| **E. TEN-01** | **PARTIALLY VERIFIED** | The messaging-side check (`TestInternalAddMembersRequireActorAuthorized`, real PG) passes; task-svc project unit and integration tests pass (20). The task-svc route test stubs the guard; the member-adds-self-to-locked-channel scenario was not run end to end across both services. |
| **F. Billing 0014, two-row scenario** | **VERIFIED for the Python runner** | Synthetic fixtures only (USD 1.00 on 2026-11-03 and USD 5.00 on 2026-11-20, both pending). Baseline runner builds 0001-0013; the deferred 0014 refuses with the 2 rows (the original crash-loop cause); the patched runner boots, applies 0015, does not apply 0014, keeps both rows; a second boot applies nothing; after the rows are removed 0014 applies and is recorded, and the patched runner (default and strict) accepts that ledger. `tools/donation-archive` and auth 0043 were **not run**. |

## 8. Security verification

| Check | Result |
|---|---|
| Secret isolation (container env names) | PARTIALLY VERIFIED (item A) |
| Tenant isolation / DB RLS | VERIFIED for `task_discussions` (item B); other tables only through the suites |
| pip-audit (7 services) | RUN; **identical** on both trees: auth-svc 69 vulnerabilities in 3 packages, task/billing/integrations/sticky/telemetry 15 in 1 package each, email-worker 0. Not remediated by the patch |
| npm audit | RUN; identical on both trees: 49 (1 critical, 5 high, 43 moderate) |
| govulncheck (messaging, notification, ws-gateway, sticky-relay) | RUN; identical counts on both trees: 20 / 18 / 16 / 2 |
| cargo-audit, trivy, gitleaks | **NOT RUN** (not installed; not pulled) |
| Kafka SASL/ACLs, RBAC, WebSocket authorization, container hardening | **NOT RUN** beyond what the suites cover |
| Destructive or production testing | none |

## 9. Regressions vs baseline

* **New failures introduced by the patch:** F1–F8 in section 11 (3 product-code or behaviour defects: F3, F4, F8; 1 code-or-test mismatch: F7; 4 test defects: F1, F2, F5, F6).
* **Unchanged (pre-existing):** mobile `tsc` error and i18n jest failure; 3 sandbox-preview Go sub-tests; telemetry DB suite harness errors; testcontainers errors; npm/pip/Go vulnerability counts; the shared-DB `internal/api` failures.
* **Improvements:** eslint is clean on patched (baseline fails); the patch adds tests, and the patched trees pass more tests than the baseline in every suite except where listed above.
* **Subscription functionality intact:** the AEIV and subscription suites in auth-svc pass (759 integration and 840 unit, same as the baseline plus new tests); the billing suites pass except the new runner tests.
* **Donation functionality remains removed:** the same three residual source files mention donations in both trees (a stale-event guard and Rust parity code), and no donation route or handler exists in either tree; no donation test was added.
* **Not compared:** API contracts and service-to-service behaviour at runtime (no full stack), frontend rendering.

## 10. Resource consumption

See section 1. Round 2 used one container at a time, 1–2 CPUs, up to 3.5 GB, about 2 h 20 min wall clock in total (the Python baseline and auth-svc integration are the longest at about 7.5 min each). Disk used by validation: about 11 MB logs plus the `bwval-*` volumes (Go and npm caches, 14 Python venvs, PG/Kafka data). No swap use. Production containers were unaffected throughout.

## 11. Findings requiring further remediation / remaining blockers

| ID | Where | Defect | Type |
|---|---|---|---|
| F1 | `messaging-svc/internal/store/task_discussions_db_test.go` | After 0053, the test's un-scoped `count(*)` returns 0 (RLS working). Passes with an org-scoped or bypass query (verified in a scratch copy). | Test needs update |
| F2 | all 7 Python services `tests/test_migration_runner.py` (new) | `test_steady_state_boot_runs_nothing...` and `test_strict_mode_refuses...` fail: the fake engine records the runner's `CREATE TABLE IF NOT EXISTS schema_migrations` as an `exec` and asserts none. 14 failures. The real runner works (section 7-C). | Test defect |
| F3 | `verify_super_admin_password.py` (SEC-A-11) | `from scripts.reset_super_admin import ...` needs the repo root on `sys.path`, and `parse_args(sys.argv[1:])` consumes pytest's own arguments. Both tests pass only with `PYTHONPATH` set and bare `pytest`; CI runs pytest with options. | **Code defect** |
| F4 | `task-svc/app/errors.py` (PY-12) | The new `DBAPIError` handler returns a 500 JSON response for every non-22P02 database error instead of letting it propagate; the existing test `test_create_task_propagates_an_unrelated_integrity_error...` fails. Either the handler or the test is wrong. | **Behaviour change** |
| F5 | `task-svc/tests/integration/test_schedule_worker_dead_channels.py` | `(await _q(...))[0].t` returns the whole SQLAlchemy `Row` (a column named `t` shadows `Row.t`), so the UPDATE gets a Row. | Test defect |
| F6 | `email-worker/tests/test_support_request.py` | Test does not set the now-required `SUPPORT_REQUEST_RECIPIENT`; the worker logs `support_request_no_recipient` and sends nothing. | Test needs update |
| F7 | `packages/shared` WsClient (FE-04) | The client POSTs `/ws-ticket` even when no `ticketUrl` is configured; the new test says it must not. | Code or test mismatch |
| F8 | `apps/desktop/src/shared/secret-storage.ts` (APP-08) | `canPersistSecret(true, "", "linux")` returns true because `typeof "" === "string"`; the test expects false. | **Code defect** |
| F9 | messaging-svc `internal/api` DB tests | Fixtures re-apply every migration per test and 0049 lacks `IF NOT EXISTS`; on a shared DB 82 tests fail (baseline too). The CI `test-go-pg` job needs a fresh DB per test or an idempotent 0049. | Pre-existing, hits the new CI job |

Further items for follow-up: auth-svc is handed `BILLING_DATABASE_URL` and `AUDIT_ARCHIVE_DATABASE_URL` (cross-service credentials); telemetry-svc DB tests do not run in this harness on either tree; Python lint/format, Rust build and tests, cargo-audit/trivy/gitleaks, Kafka SASL/ACL checks, a full-stack start, Electron/Android packaging and `vite build` are outstanding; 25 findings still need an owner decision; the donation-archive tool and auth 0043 were never exercised; the remediation patch edits root `INFRASTRUCTURE.md`, which another session is planning to move (path in the patch would need changing).

## 12. Next steps

1. Fix F1–F8 (small, each local), re-run the failing suites on the patched tree and the baseline, and regenerate the patch.
2. Decide F4 and F7 (code or test).
3. Run Rust (`cargo build --locked`, `fmt`, `clippy`, `test`) on a build host or in a separate window with the VM's history of power-offs in mind; then cargo-audit.
4. Run the Python lint, the remaining runner checks (auth, task, others), the donation-archive tool against disposable fixtures, and a staged full-stack start including Kafka SASL.
5. Re-validate on a staging-level host before any release review. This report does not authorize deployment.

## Per-finding verification table

States: VERIFIED FIXED, PARTIALLY VERIFIED, FAILED VERIFICATION, DEFERRED (Rust), REQUIRES OWNER DECISION, NOT VERIFIED (not run). No finding was converted to "fixed" on the basis of compilation alone.

| ID | Original severity | Remediation status | Verification method | Verification result | Remaining risk |
|---|---|---|---|---|---|
| ARCH-01 | P1 | RESOLVED-SRC | Same render and container-env checks as SEC-A-01 | PARTIALLY VERIFIED | As SEC-A-01 |
| ARCH-02 | P1 | PREPARED | None; needs a human host step | NOT VERIFIED | Host step not performed |
| DB-01 | P1 | PREPARED | None; needs a human host step | NOT VERIFIED | Host step not performed |
| OPS-01 | P1 | PREPARED | None; needs a human host step | NOT VERIFIED | Host step not performed |
| OPS-02 | P1 | PREPARED | None; needs a human host step | NOT VERIFIED | Host step not performed |
| OPS-03 | P1 | MITIGATED | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| OPS-04 | P1 | MITIGATED | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| OPS-05 | P1 | MITIGATED | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| PY-01 | P1 | MITIGATED | Disposable PG: baseline runner builds 0001-0013, 2 synthetic donation rows added, deferred 0014 refuses, patched billing runner boots (0015 applied, 0014 not, rows kept), idempotent re-boot, strict mode, later 0014 on emptied schema | PARTIALLY VERIFIED | Python billing-svc runner only. auth 0043, the Rust runner and tools/donation-archive were not run; the 2 prod rows still need an owner decision |
| SEC-A-01 | P1 | RESOLVED-SRC | docker compose config render with dummy env: no env_file anywhere; graph-gw has no sensitive names; throwaway containers with the exact rendered env for graph-gw, ws-gateway, task-svc; missing required var stops config; infra/tests 31 pass | PARTIALLY VERIFIED | Services were not started with their env; auth-svc is given BILLING_DATABASE_URL and AUDIT_ARCHIVE_DATABASE_URL (review); Rust overlays untested |
| SEC-A-02 | P1 | PREPARED | None; needs a human host step | NOT VERIFIED | Host step not performed |
| SEC-B-01 | P1 | PREPARED | None; needs a human host step | NOT VERIFIED | Host step not performed |
| TEN-01 | P1 | RESOLVED-SRC | messaging store/API tests on real PG incl. TestInternalAddMembersRequireActorAuthorized (passes); task-svc project tests (20 pass) | PARTIALLY VERIFIED | The task-svc route test stubs the guard; no end-to-end task-svc to messaging run. Rust task-svc/auth-svc not covered |
| TEST-01 | P1 | RESOLVED-SRC | Go suites against isolated PG/Redis/Kafka: skips fell from 667 to 109 (messaging) and 58 to 0 (notification); skip mechanism confirmed | PARTIALLY VERIFIED | The CI jobs themselves were never run; messaging api tests need a fresh DB per test (F9); S3/ClamAV/LiveKit/snapshot tests still skip |
| APP-01 | P2 | NEEDS-DECISION | None; owner decision outstanding | REQUIRES OWNER DECISION | Decision pending |
| APP-02 | P2 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| APP-03 | P2 | MITIGATED | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| APP-04 | P2 | MITIGATED | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| ARCH-03 | P2 | NEEDS-DECISION | None; owner decision outstanding | REQUIRES OWNER DECISION | Decision pending |
| ARCH-04 | P2 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| ARCH-05 | P2 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| ARCH-06 | P2 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| ARCH-07 | P2 | PREPARED | None; needs a human host step | NOT VERIFIED | Host step not performed |
| ARCH-08 | P2 | PREPARED | None; needs a human host step | NOT VERIFIED | Host step not performed |
| ARCH-09 | P2 | PREPARED | None; needs a human host step | NOT VERIFIED | Host step not performed |
| DB-02 | P2 | NEEDS-DECISION | None; owner decision outstanding | REQUIRES OWNER DECISION | Decision pending |
| DB-03 | P2 | PREPARED | None; needs a human host step | NOT VERIFIED | Host step not performed |
| DB-04 | P2 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| DB-05 | P2 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| DB-06 | P2 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| DB-07 | P2 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| DB-08 | P2 | PREPARED | None; needs a human host step | NOT VERIFIED | Host step not performed |
| DB-09 | P2 | RESOLVED-SRC | Billing runner on a disposable DB: 3 concurrent boots apply each file once; failing migration leaves earlier files committed and later ones unapplied; recovery after fix; tampered checksum refused in strict mode, logged in default mode | PARTIALLY VERIFIED | Executed for billing-svc only; other Python runners and the lock-wait bound were not tested; 14 new runner unit tests fail (F2) |
| FE-01 | P2 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| GO-01 | P2 | PREPARED | None; needs a human host step | NOT VERIFIED | Host step not performed |
| GO-02 | P2 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| GO-03 | P2 | MITIGATED | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| OBS-01 | P2 | NO-ACTION | None; no change made | NOT VERIFIED | Unchanged |
| OPS-06 | P2 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| OPS-07 | P2 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| OPS-08 | P2 | PREPARED | None; needs a human host step | NOT VERIFIED | Host step not performed |
| OPS-09 | P2 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| OPS-10 | P2 | PREPARED | None; needs a human host step | NOT VERIFIED | Host step not performed |
| OPS-11 | P2 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| OPS-12 | P2 | NEEDS-DECISION | None; owner decision outstanding | REQUIRES OWNER DECISION | Decision pending |
| PY-02 | P2 | NEEDS-DECISION | None; owner decision outstanding | REQUIRES OWNER DECISION | Decision pending |
| PY-03 | P2 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| PY-04 | P2 | NEEDS-DECISION | None; owner decision outstanding | REQUIRES OWNER DECISION | Decision pending |
| PY-05 | P2 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| PY-06 | P2 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| PY-07 | P2 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| PY-08 | P2 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| PY-09 | P2 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| RS-01 | P2 | NO-ACTION | Rust build/tests not run on this VM | DEFERRED (Rust) | Compilation and tests outstanding |
| RS-02 | P2 | PARTIAL | Rust build/tests not run on this VM | DEFERRED (Rust) | Compilation and tests outstanding |
| RS-03 | P2 | MITIGATED | Rust build/tests not run on this VM | DEFERRED (Rust) | Compilation and tests outstanding |
| RS-04 | P2 | MITIGATED | Rust build/tests not run on this VM | DEFERRED (Rust) | Compilation and tests outstanding |
| RS-05 | P2 | PREPARED | Rust build/tests not run on this VM | DEFERRED (Rust) | Compilation and tests outstanding |
| SEC-A-03 | P2 | PREPARED | None; needs a human host step | NOT VERIFIED | Host step not performed |
| SEC-A-04 | P2 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| SEC-A-05 | P2 | NEEDS-DECISION | None; owner decision outstanding | REQUIRES OWNER DECISION | Decision pending |
| SEC-B-02 | P2 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| SEC-B-03 | P2 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| SEC-B-04 | P2 | PREPARED | None; needs a human host step | NOT VERIFIED | Host step not performed |
| SEC-B-05 | P2 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| SEC-B-07 | P2 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| SEC-B-08 | P2 | MITIGATED | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| TEN-02 | P2 | NEEDS-DECISION | None; owner decision outstanding | REQUIRES OWNER DECISION | Decision pending |
| TEST-02 | P2 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| TEST-03 | P2 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| TEST-04 | P2 | MITIGATED | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| TEST-05 | P2 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| TEST-06 | P2 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| TEST-07 | P2 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| TEST-08 | P2 | NEEDS-DECISION | None; owner decision outstanding | REQUIRES OWNER DECISION | Decision pending |
| TEST-09 | P2 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| TEST-11 | P2 | MITIGATED | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| TEST-12 | P2 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| TEST-13 | P2 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| TEST-14 | P2 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| TEST-15 | P2 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| TEST-21 | P2 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| APP-05 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| APP-06 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| APP-07 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| APP-08 | P3 | RESOLVED-SRC | apps/desktop vitest secret-storage | FAILED VERIFICATION | canPersistSecret returns true for an empty-string Linux backend (F8) |
| APP-09 | P3 | NEEDS-DECISION | None; owner decision outstanding | REQUIRES OWNER DECISION | Decision pending |
| APP-10 | P3 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| APP-11 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| APP-12 | P3 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| APP-13 | P3 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| ARCH-10 | P3 | NEEDS-DECISION | None; owner decision outstanding | REQUIRES OWNER DECISION | Decision pending |
| ARCH-11 | P3 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| ARCH-12 | P3 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| ARCH-13 | P3 | NEEDS-DECISION | None; owner decision outstanding | REQUIRES OWNER DECISION | Decision pending |
| ARCH-14 | P3 | NEEDS-DECISION | None; owner decision outstanding | REQUIRES OWNER DECISION | Decision pending |
| ARCH-15 | P3 | NEEDS-DECISION | None; owner decision outstanding | REQUIRES OWNER DECISION | Decision pending |
| ARCH-16 | P3 | NEEDS-DECISION | None; owner decision outstanding | REQUIRES OWNER DECISION | Decision pending |
| ARCH-17 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| DB-10 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| DB-11 | P3 | NEEDS-DECISION | None; owner decision outstanding | REQUIRES OWNER DECISION | Decision pending |
| DB-12 | P3 | RESOLVED-SRC | Disposable PG17: applied all 57 messaging migrations incl. 0053 as a NOSUPERUSER NOBYPASSRLS owner; two-org isolation, cross-tenant write/update/delete, txn-local context, bypass path | VERIFIED FIXED (database level) | App paths covered only by the Go suites; one existing store test needs an org-scoped count (F1) |
| DB-13 | P3 | NEEDS-DECISION | None; owner decision outstanding | REQUIRES OWNER DECISION | Decision pending |
| DB-14 | P3 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| DB-15 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| DB-16 | P3 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| DB-17 | P3 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| DB-18 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| FE-02 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| FE-03 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| FE-04 | P3 | PARTIAL | packages/shared vitest WsClient.ticket | FAILED VERIFICATION | The client calls the ticket endpoint even when no ticketUrl is configured; the test says it must not (F7) |
| FE-05 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| FE-06 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| FE-07 | P3 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| FE-08 | P3 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| FE-09 | P3 | NEEDS-DECISION | None; owner decision outstanding | REQUIRES OWNER DECISION | Decision pending |
| FE-10 | P3 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| FE-11 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| FE-12 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| FE-13 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| GO-04 | P3 | MITIGATED | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| GO-05 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| GO-06 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| GO-07 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| GO-08 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| GO-09 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| OPS-13 | P3 | MITIGATED | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| OPS-14 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| OPS-15 | P3 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| OPS-16 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| OPS-17 | P3 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| PY-10 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| PY-11 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| PY-12 | P3 | RESOLVED-SRC | task-svc integration test_tasks_write_integrity_handling | FAILED VERIFICATION | New DBAPIError handler turns every non-22P02 DB error into a 500 response; an existing test that expects propagation now fails (F4) |
| PY-13 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| PY-14 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| PY-15 | P3 | RESOLVED-SRC | email-worker unit test | PARTIALLY VERIFIED | Log shows the no-recipient rejection; the test does not set SUPPORT_REQUEST_RECIPIENT so it fails (F6) |
| PY-16 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| PY-17 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| PY-18 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| PY-19 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| PY-20 | P3 | MITIGATED | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| PY-21 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| PY-22 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| PY-23 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| RS-06 | P3 | RESOLVED-SRC | Rust build/tests not run on this VM | DEFERRED (Rust) | Compilation and tests outstanding |
| RS-07 | P3 | RESOLVED-SRC | Rust build/tests not run on this VM | DEFERRED (Rust) | Compilation and tests outstanding |
| RS-08 | P3 | RESOLVED-SRC | Rust build/tests not run on this VM | DEFERRED (Rust) | Compilation and tests outstanding |
| RS-09 | P3 | MITIGATED | Rust build/tests not run on this VM | DEFERRED (Rust) | Compilation and tests outstanding |
| RS-10 | P3 | PARTIAL | Rust build/tests not run on this VM | DEFERRED (Rust) | Compilation and tests outstanding |
| RS-11 | P3 | PARTIAL | Rust build/tests not run on this VM | DEFERRED (Rust) | Compilation and tests outstanding |
| RS-12 | P3 | PARTIAL | Rust build/tests not run on this VM | DEFERRED (Rust) | Compilation and tests outstanding |
| RS-13 | P3 | NEEDS-DECISION | Rust build/tests not run on this VM | DEFERRED (Rust) | Compilation and tests outstanding |
| RS-14 | P3 | RESOLVED-SRC | Rust build/tests not run on this VM | DEFERRED (Rust) | Compilation and tests outstanding |
| SEC-A-06 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| SEC-A-07 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| SEC-A-08 | P3 | RESOLVED-SRC | Not run for auth-svc /auth/support | NOT VERIFIED | Required-recipient behaviour not exercised |
| SEC-A-09 | P3 | MITIGATED | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| SEC-A-10 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| SEC-A-11 | P3 | PARTIAL | auth-svc unit tests for verify_super_admin_password | FAILED VERIFICATION | 2 tests fail: import of scripts.* needs the repo root on sys.path and parse_args reads pytest argv (F3) |
| SEC-B-06 | P3 | NEEDS-DECISION | None; owner decision outstanding | REQUIRES OWNER DECISION | Decision pending |
| SEC-B-09 | P3 | MITIGATED | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| SEC-B-10 | P3 | NEEDS-DECISION | None; owner decision outstanding | REQUIRES OWNER DECISION | Decision pending |
| SEC-B-11 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| SEC-B-12 | P3 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| SEC-B-13 | P3 | MITIGATED | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| SEC-B-14 | P3 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| SEC-B-15 | P3 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| SEC-B-16 | P3 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| SEC-B-17 | P3 | PREPARED | None; needs a human host step | NOT VERIFIED | Host step not performed |
| SEC-B-18 | P3 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| SEC-B-19 | P3 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| TEN-03 | P3 | NEEDS-DECISION | None; owner decision outstanding | REQUIRES OWNER DECISION | Decision pending |
| TEN-04 | P3 | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| TEN-05 | P3 | NEEDS-DECISION | None; owner decision outstanding | REQUIRES OWNER DECISION | Decision pending |
| TEST-10 | P3 | PREPARED | None; needs a human host step | NOT VERIFIED | Host step not performed |
| TEST-16 | P3 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| TEST-17 | P3 | NEEDS-DECISION | None; owner decision outstanding | REQUIRES OWNER DECISION | Decision pending |
| TEST-18 | P3 | NEEDS-DECISION | None; owner decision outstanding | REQUIRES OWNER DECISION | Decision pending |
| TEST-19 | P3 | PREPARED | None; needs a human host step | NOT VERIFIED | Host step not performed |
| TEST-20 | P3 | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| TEST-22 | P3 | PREPARED | None; needs a human host step | NOT VERIFIED | Host step not performed |
| APP-14 | INFO | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| ARCH-18 | INFO | NO-ACTION | None; no change made | NOT VERIFIED | Unchanged |
| ARCH-19 | INFO | NO-ACTION | None; no change made | NOT VERIFIED | Unchanged |
| DB-19 | INFO | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| GO-10 | INFO | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| OBS-02 | INFO | NO-ACTION | None; no change made | NOT VERIFIED | Unchanged |
| PY-24 | INFO | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| PY-25 | INFO | NEEDS-DECISION | None; owner decision outstanding | REQUIRES OWNER DECISION | Decision pending |
| PY-26 | INFO | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| SEC-A-12 | INFO | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| SEC-B-20 | INFO | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| SEC-B-21 | INFO | PARTIAL | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| TEN-06 | INFO | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
| TEN-07 | INFO | RESOLVED-SRC | None executed for this finding's acceptance criteria | NOT VERIFIED | Unverified; builds and suites that touch it are listed in sections 4-5 |
