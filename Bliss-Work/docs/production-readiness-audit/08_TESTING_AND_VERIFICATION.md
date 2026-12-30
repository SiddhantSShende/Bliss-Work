# 08 — Testing and Verification

_Audit date: 2026-12-05 · Branch `Prod-Sid` · Baseline commit `56f4525a` · Method: static inspection plus read-only host inspection; no builds, no test suites, no production database access._ **Audience:** engineers, security auditors and operators. **Purpose:** test inventory, CI gating gaps and the exact verification commands run or blocked in this audit. **Point-in-time record, 2026-12-05/07 — historical; do not read as current state (see docs/README.md and the owning documents).**

## Commands actually executed in this audit

| Command | Exit | Result |
|---|---|---|
| `node scripts/check-migrations.mjs` | 0 | 9 migration directories OK: unique versions, one padding width |
| `node scripts/check-migrations-policy.mjs` | 0 | no output |
| `node scripts/check-migration-backcompat.mjs` | **1** | `fatal: origin/main...HEAD: no merge base` — repo default branch is `Prod-Sid`, no `origin/main` exists. (The DB investigator ran it with an explicit base ref and it **blocks** migrations auth 0043 and billing 0014.) |
| `node scripts/check-locales.mjs` | 0 | 8 locales × 23 namespaces, 3159 keys match |
| `node scripts/check-no-office-readers.mjs` | 0 | OK |
| `node scripts/check-bundle-parity.mjs` | 0 | 45 routes + 3 feature strings equal across web and desktop bundles |
| `npm audit --omit=dev --json` | 1 | 26 advisories (1 critical, 4 high, 21 moderate); critical/high are `cross-spawn`, `minimatch`, `ws` (React-Native/metro dev tooling) and `react-router(-dom)` (client SPA; the SSR/turbo-stream advisories are not reachable in a Vite SPA) — see 03/09 |
| `python3 scripts/check-meeting-lifecycle-contract.py` (run by the testing investigator) | non-zero | crashes with `AttributeError` (TEST-14) |

**Not executed (unexecuted = not passing):** every unit/integration/e2e suite in Go, Python, Rust, TypeScript and Kotlin; `eslint`; `tsc`; any Docker-based sandbox runner. Reason: this is the production host, another session was building images on it, and the VM has been powered off by the hypervisor under build load. Test counts below are static greps of test definitions, not pass/fail results.

**BLOCKED scanners (not installed; installing would modify the host):** `pip-audit`, `govulncheck`, `cargo-audit`/`cargo-deny` execution, `trivy`, `gitleaks`, `semgrep`. Python/Go/Rust dependency CVE status is therefore **not verified**.

**28 findings in scope:** P0 0 · P1 2 · P2 15 · P3 10 · INFO 1



## Findings

### OPS-04 — The next auto-deploy applies a flagged backward-incompatible migration; the backcompat gate is skipped on push, there is no pre-migration backup, and rollback does not revert schema
- Severity: P1 | Status: Confirmed (the rollback left authdb on migrations 0040-0043 while old images ran) | Platform: ci/backend | Component: ci.yml migration-backcompat, Makefile deploy_core/deploy_rollback
- Location: `GH:ci.yml:178-181` (`if: github.event_name == 'pull_request'`); `Makefile:1021-1022` ("each service runs its migrations at boot"), `Makefile:1319-1450` (`deploy_rollback` restores images only); `services/auth-svc/migrations/0043_remove_donation_schema.sql`, `services/billing-svc/migrations/0014_remove_donation_schema.sql`
- Explanation: The backcompat lint only runs for pull requests, but this repo deploys by direct push to Prod-Sid, so on the path that actually ships it never runs. Running it by hand against the deployed baseline (`BASE_REF=3d28c0ce node scripts/check-migration-backcompat.mjs`, read-only) reports `BLOCKING services/auth-svc/migrations/0043_remove_donation_schema.sql line 45: DROP COLUMN`, no `ACKNOWLEDGE-BREAKING` marker present. `0014` drops six `support_donation*` tables (guarded: it raises if any row exists). The pending range 3d28c0ce..HEAD is 5 commits / 876 files / 19 migration files. During the rollout old and new replicas coexist (2 replicas per service); after a post-migration failure `deploy_rollback` recreates the OLD images against the already-migrated DB. `prod-deploy` contains no pg_dump/backup step (grep for `pg_dump|backup-db` in Makefile: none), and OPS-01 shows no backup exists.
- Root cause: Gate scoped to `pull_request`; migrations run as a side effect of container boot rather than as a gated step; rollback is image-only.
- Impact: A failed or partially failed deploy leaves production on old code with a schema it cannot use (dropped `billing_handover_tokens.donation_id`, dropped donation tables) and with no backup to restore from.
- Verification: command above; `grep -n "pull_request" .github/workflows/ci.yml` line 181.
- Remediation: Run the backcompat lint on push too (diff against `github.event.before`) and make it a deploy precondition; either add `ACKNOWLEDGE-BREAKING` with justification or split the drop into a later release; add a mandatory verified pre-deploy dump to `prod-deploy` and refuse to deploy with new migrations if the last good backup is older than N hours; document that rollback past a migration needs a restore.
- Prerequisites: OPS-01
- Complexity: M
- Evidence: ```ci.yml:181:    if: github.event_name == 'pull_request'
BLOCKING  services/auth-svc/migrations/0043_remove_donation_schema.sql  line 45: DROP COLUMN```
- **Remediation status:** MITIGATED — Backcompat gate now runs in the deploy path against the DEPLOYED commit (last-deployed-sha), also on push in CI; verified pre-migration backup is mandatory; rollback prints that schema was NOT reverted. Cannot undo schema.

### TEST-01 — ~480 Go tests for prod services (messaging-svc, notification-svc) need a Postgres URL that no pipeline provides; they silently t.Skip
- Severity: P1 | Status: Confirmed | Platform: backend/ci | Component: services/messaging-svc, services/notification-svc
- Location: `services/messaging-svc/internal/store/*_db_test.go` (85 files reference `MESSAGING_*TEST_DATABASE_URL`), `services/notification-svc/internal/**` (15 files reference `NOTIFICATION_TEST_DATABASE_URL`); runner only in `scripts/go-pg-tests.sh`; CI at `../.github/workflows/ci.yml:364-382` (`go test -race -count=1 ./...`), `Jenkinsfile:492-501` (`go vet ./... && go test ./...`)
- Explanation: Those tests call `os.Getenv("MESSAGING_TEST_DATABASE_URL")` and `t.Skip("... not set")` when empty. Neither ci.yml nor the Jenkinsfile sets any of these variables or calls `scripts/go-pg-tests.sh` (grep of ../.github, Jenkinsfile, Makefile, Makefile.release, scripts/ci for `go-pg-tests` = no hits). Counted `func Test*` in those files: 428 of 1139 messaging-svc test functions (38%) and 51 of 97 notification-svc (53%). They include cross-org (`chat_cross_org_db_test.go`, `calls_cross_org_end_db_test.go`, `calls_rls_test.go`), migration-upgrade (`migrate_upgrade_db_test.go`, `migrate_0049_snapshot_db_test.go`), outbox poller/lease (`outbox_poller_db_test.go`, `outbox_oskill_db_test.go`), concurrency (`rotate_dek_concurrency_db_test.go`, `call_recordings_concurrent_start_db_test.go`), idempotency and crypto/DEK tests.
- Root cause: DB-backed Go tests were given an out-of-band runner (docker-based script) and never wired into a pipeline; skip-on-missing-env makes the omission invisible (job is green).
- Impact: Tenant-isolation, migration-upgrade and outbox-concurrency behaviour of two production Go services is verified only if a human runs the script manually. A regression passes CI and Jenkins and can auto-deploy (deploy-prod.yml gates on CI green).
- Verification: `grep -rl "TEST_DATABASE_URL" --include=*_test.go services/messaging-svc | wc -l` (85); `grep -rn "go-pg-tests" ../.github Jenkinsfile Makefile* scripts/ci` (no output); `grep -rn 't.Skip("MESSAGING_TEST_DATABASE_URL' services/messaging-svc`.
- Remediation: Add a CI job that starts postgres:17 (service container) with a NOSUPERUSER NOBYPASSRLS role, exports `MESSAGING_TEST_DATABASE_URL` / `NOTIFICATION_TEST_DATABASE_URL` (see go-pg-tests.sh for the per-package fresh-DB loop) and fails if the skip count is non-zero (`go test -v ... | grep -c SKIP`).
- Prerequisites: none
- Complexity: M
- Evidence: ```t.Skip("MESSAGING_TEST_DATABASE_URL not set; see the header of this file")```
- **Remediation status:** RESOLVED-SRC — New test-go-pg job runs messaging-svc and notification-svc against real Postgres 17 (NOSUPERUSER NOBYPASSRLS role, fresh DB per package) and fails on any missing-DB skip. Never run; may need tuning.

### RS-02 — No CI executes any Rust gate; ~278 DB/Kafka/Redis-backed tests are `#[ignore]`d by default
- Severity: P2 | Status: Confirmed | Platform: ci | Component: Jenkinsfile, rust-services/tools/dev
- Location: `Jenkinsfile` (0 matches for `rust|cargo`); `rust-services/tools/dev/{cargo.sh,audit.sh,itest-infra.sh}`; ignore reasons e.g. `rust-services/sticky-svc/tests/postgres.rs`
- Explanation: `grep -c -i 'rust\|cargo' Jenkinsfile` = 0; no `.github/workflows`, no `.gitlab-ci`. fmt/clippy (`unwrap_used` etc. are only `warn`, workspace Cargo.toml:97-99), `cargo deny`, `cargo audit` and the tests live only as local helper scripts. Ignored tests total 278 (deployed svcs: sticky-svc 3, telemetry-svc 24, integrations-svc 33, email-worker 5; source-only: auth 128, task 37, billing 10, notification 7, messaging 1, ws-gateway 2; crates: kafka 15, redis 9, others 4). Top reasons: `"needs PostgreSQL"` (131), `"requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"` (92), throwaway Redis/Kafka (≈19). So even a plain `cargo test` in CI would skip every DB/consumer/outbox/RLS test.
- Root cause: Rust was added outside the Jenkins release pipeline; infra-backed tests need a runner nobody schedules.
- Impact: the clippy `unwrap_used`/`expect_used`/`panic` lints are `warn` not `deny`, so nothing prevents a regression into crash-on-input code from merging; advisory/licence/yanked checks (deny.toml) never run automatically; security-critical paths (RLS tenancy, outbox, consumer commit) are untested unless a human runs them.
- Verification: `grep -c -i 'rust\|cargo' Jenkinsfile`; `grep -rhn '#\[ignore' --include=*.rs rust-services | sort | uniq -c`.
- Remediation: add a Jenkins (or other) stage on a non-prod builder: `cargo fmt --check`, `clippy -D warnings`, `cargo test`, `tests/run-postgres-tests.sh`/`run-redis-tests.sh` with `--include-ignored`, `cargo deny check`, `cargo audit`; promote `unwrap_used`/`expect_used`/`panic` to `deny` for non-test code (already satisfied today, so free).
- Prerequisites: a build host separate from prod
- Complexity: M
- Evidence: ```$ grep -c -i 'rust\|cargo' Jenkinsfile → 0   |  #[ignore = "needs PostgreSQL"] ×131```
- **Remediation status:** PARTIAL — rust-services.yml gained a service-suites matrix running the 13 per-service run-*.sh (DB/Redis/Kafka) so #[ignore] tests execute; real job, never run on a runner, not deploy-gating unless DEPLOY_REQUIRE_RUST_GATE=true. Differential runners not wired.

### TEST-02 — CI job "ws-gateway presence vs real Redis" runs zero tests and always passes
- Severity: P2 | Status: Confirmed | Platform: ci/backend | Component: ws-gateway, ci.yml
- Location: `../.github/workflows/ci.yml:394-416` (job `test-go-integration`); test helper `services/ws-gateway/internal/store/presence_ttl_test.go:22-37`
- Explanation: The job sets `REDIS_TEST_URL` and runs `go test -race -count=1 ./internal/store/ -run Integration -v`. (a) No Go code reads `REDIS_TEST_URL` (grep over services/ finds only the ci.yml comment); the tests read `WS_GATEWAY_TEST_REDIS_URL` and default to `redis://127.0.0.1:16379/0`, not the job's `6379`. (b) No test in `./internal/store/` has "Integration" in its name (test names are `TestTouchPresence_*`, `TestRemoveOrgPresenceIfLast_*`, `TestReplay_*`). `-run Integration` therefore matches nothing and Go prints "no tests to run" with exit 0. The job comment claims it protects presence TTL / ZADD semantics.
- Root cause: env var and test-name drift between the workflow and the tests.
- Impact: The presence-vs-Redis regression suite (the bug that left users showing online for days) is not executed anywhere in CI; the green job is false assurance. Also in the plain `test-go` run the same tests `t.Skipf` because nothing listens on 16379.
- Verification: `grep -rn "REDIS_TEST_URL" --include=*.go services` (no hits); `grep -rn "Integration" services/ws-gateway/internal/store` (no hits); `sed -n 22,37p services/ws-gateway/internal/store/presence_ttl_test.go`.
- Remediation: set `WS_GATEWAY_TEST_REDIS_URL` and run `-run 'TestTouchPresence|TestRefreshesTTL|TestRemoveOrgPresenceIfLast|TestReplay'`, or drop `-run`; assert at least one test PASSed (not SKIP) via `go test -json`.
- Prerequisites: none
- Complexity: S
- Evidence: ```env: REDIS_TEST_URL: redis://127.0.0.1:6379/0  /  run: go test -race -count=1 ./internal/store/ -run Integration -v``` vs ```url := os.Getenv("WS_GATEWAY_TEST_REDIS_URL")```
- **Remediation status:** RESOLVED-SRC — ws-gateway Redis job now sets WS_GATEWAY_TEST_REDIS_URL, runs the store/wsticket/server packages (no bogus -run filter) and fails on Redis skips or too few passes. Never run.

### TEST-03 — CI python unit leg for integrations-svc cannot run `--cov`: pytest-cov is not in its requirements
- Severity: P2 | Status: Confirmed (missing dependency verified; resulting pytest usage error is deterministic) | Platform: ci | Component: services/integrations-svc
- Location: `../.github/workflows/ci.yml:301` (`pytest -m "not integration" --cov=app --cov-report=term-missing`); `services/integrations-svc/requirements-dev.txt` (pytest, pytest-asyncio, testcontainers only); every other service lists `pytest-cov==6.0.0`
- Explanation: The matrix installs `-r requirements.txt -r requirements-dev.txt`. Neither contains pytest-cov (checked file contents; the local sandbox site `~/.cache/bliss-svc-site/integrations-svc-cp313` built from those two files has `pytest` but no `pytest_cov`). pytest then exits 4 ("unrecognized arguments: --cov=app"). The test-python matrix has `fail-fast: false`, so only this leg is red, but the "CI" workflow conclusion is then not success.
- Root cause: dev-requirements drift when `--cov` was added to the shared matrix command.
- Impact: Either CI is permanently red on this leg (and `deploy-prod.yml`'s `workflow_run.conclusion == 'success'` gate never fires automatically, pushing operators to workflow_dispatch/manual deploy, which bypasses CI), or the leg is being ignored. Both defeat the gate.
- Verification: `grep -n cov services/integrations-svc/requirements*.txt` (no hits) vs the same grep on auth-svc; `ls ~/.cache/bliss-svc-site/integrations-svc-cp313 | grep pytest_cov` (absent). GitHub run history not inspected (no network/API access used).
- Remediation: add `pytest-cov==6.0.0` to integrations-svc/requirements-dev.txt.
- Prerequisites: none
- Complexity: S
- Evidence: ```pytest==8.3.4  pytest-asyncio==0.25.2  testcontainers[postgres]==4.9.0   # no pytest-cov```
- **Remediation status:** RESOLVED-SRC — Added pytest-cov==6.0.0 to integrations-svc/requirements-dev.txt (same pin as the sibling services) so CI's --cov leg can run.

### TEST-04 — Deploy gate is only the "CI" workflow; Rust, security, infra-policy and CodeQL workflows do not gate deploy, and `rust-services.yml` self-declares "never executed"
- Severity: P2 | Status: Confirmed | Platform: ci | Component: .github/workflows
- Location: `../.github/workflows/deploy-prod.yml:38-63` (`workflow_run: workflows: ["CI"]`, `conclusion == 'success'`); `../.github/workflows/rust-services.yml:9-10`
- Explanation: deploy-prod waits on the `CI` workflow only. `rust-services.yml` (fmt/clippy/cargo test/deny/audit + shared-crate DB/Kafka/Redis + parity jobs), `security-extra.yml` (gitleaks, semgrep, SBOM), `infra-policy.yml`, `codeql.yml` run as independent workflows: their failure does not block deploy. Six Rust images run in prod (sticky-svc, sticky-relay, telemetry-svc, integrations-svc, email-worker, doc-converter) and `rust-services.yml` states "written alongside the code and NOT yet executed on GitHub runners". `workflow_dispatch` on deploy-prod also bypasses CI entirely. `make prod-deploy` itself runs no tests (only health + smoke). Also path-filtered: Rust workflow only runs on Rust/shared paths.
- Root cause: separate workflows, `workflow_run` bound to one name.
- Impact: Rust production images can be built/deployed without any automated Rust test passing; secret-scan failures do not stop a deploy.
- Verification: `sed -n 38,65p ../.github/workflows/deploy-prod.yml`; `grep -n workflow_run ../.github/workflows/*.yml`.
- Remediation: use branch protection required checks for all workflows, or list them in `workflow_run.workflows` and require all success; make deploy-prod verify the head SHA's check-runs.
- Prerequisites: GitHub repo settings access
- Complexity: M
- Evidence: ```workflow_run:\n    workflows: ["CI"]``` / ```# STATUS: written alongside the code and NOT yet executed on GitHub runners.```
- **Remediation status:** MITIGATED — deploy-prod verify checks CI, Security, Infra policy (success-if-present) and Rust/CodeQL when they ran or when the repo variables make them mandatory, for the exact SHA; dispatch no longer bypasses CI. Untested in Actions.

### TEST-05 — Rust per-service DB/Redis/Kafka tests (~250 `#[ignore]`) and all 15 per-service `run-*.sh` runners are not in any pipeline
- Severity: P2 | Status: Confirmed | Platform: backend/ci | Component: rust-services
- Location: `rust-services/**/tests/run-postgres-tests.sh` etc. (24 `run-*.sh` files); `../.github/workflows/rust-services.yml:96-100` (`cargo test --workspace --locked`), `:150-182` (only 6 shared-crate runners + doc-converter + sticky-relay)
- Explanation: `cargo test --workspace` skips `#[ignore]`. Ignored counts: auth-svc 128, task-svc 37, integrations-svc 33, telemetry-svc 24, billing-svc 10, notification-svc 7, email-worker 5, sticky-svc 3, ws-gateway 2, messaging-svc 1 (+ crates: bliss-kafka 15, bliss-redis 9, authz 2, auth 1, crypto 1). The workflow executes only: bliss-db, bliss-crypto interop, bliss-kafka, bliss-redis, bliss-authz, bliss-auth runners, doc-converter and sticky-relay parity. Not run: `{auth,billing,email-worker,integrations,notification,sticky,task,telemetry}-svc/tests/run-postgres-tests.sh`, `sticky-svc/tests/run-{redis,kafka}-tests.sh`, `telemetry-svc/tests/run-redis-tests.sh`, `ws-gateway/tests/run-redis-tests.sh`, `messaging-svc/tests/run-pg-tests.sh`, and the `differential/run-differential.sh` (integrations-svc, sticky-svc) parity runners. Four of these services (sticky-svc, telemetry-svc, integrations-svc, email-worker) are deployed Rust images.
- Impact: RLS, outbox, migration and consumer behaviour of the deployed Rust services is verified only by manual local runs.
- Verification: `grep -rhE '#\[ignore' rust-services --include=*.rs | wc -l`; `grep -on "run-[a-z-]*\.sh" ../.github/workflows/rust-services.yml`.
- Remediation: add matrix job running each `run-*.sh` (they are already self-contained throwaway-container scripts).
- Prerequisites: CI runner with Docker
- Complexity: M
- Evidence: ```#[ignore = "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh"]``` (92 occurrences)
- **Remediation status:** PARTIAL — service-suites matrix runs the 13 self-contained per-service run-*.sh scripts; never run on a runner. integrations-svc and sticky-svc differential runners are not wired (need legacy images).

### TEST-06 — GitHub CI skips whole components that Jenkins runs (and vice versa); several suites run in no pipeline
- Severity: P2 | Status: Confirmed | Platform: ci | Component: ci.yml / Jenkinsfile
- Location: `../.github/workflows/ci.yml:281` (python matrix), `:313` (shared matrix), `:345` (integration matrix), `:370` (Go matrix); `Jenkinsfile:492-510`
- Explanation: Not executed by GitHub CI:
  - `services/sticky-svc` pytest (13 files/84 tests unit + 8 files/47 integration) — in Jenkins unit only, never integration (pip-audit matrix includes it, test matrix does not).
  - `services/telemetry-svc` integration (21 files/165 tests; 19 modules `pytest.skip("needs a live Postgres (TELEMETRY_DATABASE_URL)", allow_module_level=True)`); no pipeline sets TELEMETRY_DATABASE_URL.
  - Go: `services/sticky-relay` (2 files/5 tests), `services/region-bridge` (2/12), `shared/jwtauth` (6 files/13 tests: JWT/JWKS verification used by messaging+notification), `shared/authzver` (18), `shared/workermetrics`. Matrix lists `shared/kafkaauth` and `shared/internalauth`, which have 0 test files (`go test` = "no test files", passes).
  - Python shared packages: matrix runs 4 of 14 (kafka_security, crypto, tracing, internal_auth). Not run: authz_version (19 tests), client_ip (9), db_pool_metrics, kafka_lazy_producer (15), kafka_stuck_metrics, logging_setup, org_purge_tables, outbox_dlq (38), prune_events, resilience (25). `jwks_auth` has no tests.
  - Jenkins: omits billing-svc pytest, `-race`, shared Go modules, Rust, mobile; requires pre-provisioned `.venv` in every services dir on the build VM (Jenkinsfile:41,509).
- Impact: shared auth/outbox/resilience code used by every service has no automated gate on GitHub.
- Verification: `find services/shared -name 'test_*.py' | sed 's|/tests.*||' | sort -u` vs matrix; `ls services/shared/{kafkaauth,internalauth}`.
- Remediation: generate matrices from `find services -name pytest.ini` / `go.mod`; add `shared/*` Python+Go modules; add sticky-svc/telemetry-svc to integration matrix with DSN.
- Prerequisites: none
- Complexity: S-M
- Evidence: ```service: [auth-svc, task-svc, telemetry-svc, email-worker, integrations-svc, billing-svc]``` (no sticky-svc); ```pkg: [kafka_security, crypto, tracing, internal_auth]```
- **Remediation status:** RESOLVED-SRC — Added sticky-svc unit+integration, 9 more shared Python packages, 5 Go modules, telemetry-svc integration vs Postgres; matrices extended. Unrun: dependencies or fixtures may need tuning.

### TEST-07 — Outbox lease/fencing "failure injection" tests against real Postgres never run in any pipeline
- Severity: P2 | Status: Confirmed | Platform: backend/ci | Component: services/shared/outbox_dlq
- Location: `services/shared/outbox_dlq/tests/test_outbox_lease_pg.py:1-25`, `test_worker_metrics_pg.py`; `services/task-svc/scripts/outbox-chaos.py`, `chaos_*.py`
- Explanation: Both PG tests are `pytest.mark.skipif(not OUTBOX_PG_DSN)`; outbox_dlq is not in the `test-python-shared` matrix; Jenkins doesn't run shared. Only `tools/dev/python-svc-sandbox.sh` injects `OUTBOX_PG_DSN`, and only when someone runs it. They also test a hand-written DDL copy of the outbox table (file builds its own `CREATE TABLE outbox`), not the services' migrated schema, so schema drift is not caught. Service-level outbox tests (`task-svc/tests/integration/test_outbox_single_drainer.py`, `test_outbox_poison_row.py`, `billing-svc/.../test_outbox_poller.py`) do run in CI for task-svc/billing-svc/auth-svc/integrations-svc via `-m integration`; sticky-svc's identical suite does not (TEST-06). The `chaos_*.py` / `outbox-chaos.py` scripts are manual tools, not tests.
- Impact: lease expiry, fencing of late completions and at-least-once semantics are unguarded in automation.
- Verification: `grep -rn OUTBOX_PG_DSN ../.github Jenkinsfile Makefile` (none).
- Remediation: add `outbox_dlq` to shared matrix with a PG service container and `OUTBOX_PG_DSN`.
- Prerequisites: none
- Complexity: S
- Evidence: ```pytestmark = pytest.mark.skipif(not DSN, reason="OUTBOX_PG_DSN not set")```
- **Remediation status:** RESOLVED-SRC — New test-outbox-pg job runs shared/outbox_dlq tests with OUTBOX_PG_DSN against Postgres 17 and fails if they skip. Never run; tests still use their own DDL copy.

### TEST-08 — No coverage thresholds anywhere; coverage is reported for Python only
- Severity: P2 | Status: Confirmed | Platform: ci | Component: all
- Location: `../.github/workflows/ci.yml:301`; absence elsewhere
- Explanation: `pytest --cov=app --cov-report=term-missing` prints coverage; no `--cov-fail-under`, no `.coveragerc`/`[tool.coverage]`, no `fail_under` anywhere (grep across ini/toml/cfg/yml/sh/Makefile/Jenkinsfile). No `go test -cover/-coverprofile`, no vitest `coverage` block (packages/app/vitest.config.ts has none), no jest `coverageThreshold`, no cargo-llvm-cov/tarpaulin. Coverage numbers are therefore never recorded or enforced, and a service's coverage can drop to any value.
- Impact: no quantitative regression signal; combined with silent skips (TEST-01/02/06) there is no way to see what is untested.
- Verification: `grep -rniE "fail_under|fail-under|coverprofile|coverageThreshold|llvm-cov|tarpaulin" . ../.github --include=*.{ini,toml,cfg,yml,json,sh,ts,mjs} Makefile Jenkinsfile` (only unrelated "thresholds" hits).
- Remediation: add `--cov-fail-under` at current baseline, `go test -coverprofile` with `go tool cover` floor, vitest `coverage.thresholds`; upload reports.
- Prerequisites: baseline measurement on a dev host
- Complexity: M
- Evidence: ```pytest -m "not integration" --cov=app --cov-report=term-missing```
- **Remediation status:** NEEDS-DECISION — Python and Go coverage is now printed in CI; no floors, because a baseline must be measured on a dev host first. Default: add --cov-fail-under per service at the measured value minus 2 points.

### TEST-09 — apps/web has 3 test files (31 tests) but no `test` script, so `npm test --workspaces` never runs them
- Severity: P2 | Status: Confirmed | Platform: web/ci | Component: apps/web
- Location: `apps/web/package.json:6-11` (scripts: dev/build/preview/typecheck only); tests `apps/web/src/prodCsp.test.ts`, `seoStatic.test.ts`, `resolveBase.test.ts`; `../.github/workflows/ci.yml:534`; `Jenkinsfile:486-487`
- Explanation: root `npm test` = `npm run test --workspaces --if-present`; `--if-present` silently skips web. Jenkins loops `npm run test --workspace=@taskboard/web --if-present` — same skip. prodCsp.test.ts (CSP header regression) and seoStatic.test.ts (noindex/robots) therefore never execute; `prodCsp.test.ts` is also marked "NOT RUN — written source-only; never executed" (line 1). Related: `scripts/ci/check-prod-csp.mjs` is only covered by Jenkins/`make`.
- Impact: CSP/noindex/base-URL regressions in the web bundle are not caught.
- Verification: `grep -n '"test' apps/web/package.json` (none).
- Remediation: add `"test": "vitest run"` to apps/web/package.json (vitest is already a devDependency).
- Prerequisites: none
- Complexity: S
- Evidence: ```"scripts": { "dev": "vite", "build": "tsc -b && vite build", "preview": ..., "typecheck": "tsc --noEmit" }```
- **Remediation status:** RESOLVED-SRC — Added "test": "vitest run --passWithNoTests" to apps/web/package.json (matches siblings); plus requiredEnv.test.ts. Jenkins/CI wiring is FE-08 (other owner).

### TEST-11 — Post-deploy "real browser boot" smoke is inert: playwright is not installed anywhere and the fallback is exit 0
- Severity: P2 | Status: Confirmed | Platform: infra/ci | Component: scripts/smoke-web.mjs, Makefile deploy_smoke_test
- Location: `scripts/smoke-web.mjs:119-130,179-188`; `Makefile:1270-1289`
- Explanation: `import("playwright")` fails (no `playwright` in any package.json, `node_modules/playwright` absent) so `boot = "playwright not installed"`; unless `SMOKE_REQUIRE_BROWSER=1` is set the script prints a warning and `exit 0`. Makefile's `deploy_smoke_test` does not set it. The only automated post-deploy checks are edge reachability + HTML/asset/bundle-origin checks. No login/refresh/WebSocket/API-roundtrip is exercised after deploy. There is no Playwright/Cypress/Detox/wdio config in the repo (`find` found none); e2e = `scripts/security-authz.ts` (TEST-12) only. `Jenkinsfile:989` comment describes a real-browser test.
- Impact: a build that serves a shell but throws at boot (the incident that motivated the script) is not detected at deploy time on this host.
- Verification: `grep -n playwright package.json apps/*/package.json packages/*/package.json` (none); `sed -n 119,130p scripts/smoke-web.mjs`.
- Remediation: install playwright+chromium in a pinned sidecar image and set `SMOKE_REQUIRE_BROWSER=1`; add an authenticated login+WS smoke.
- Prerequisites: build image/ browser
- Complexity: M
- Evidence: ```boot = "playwright not installed"``` ... ```console.warn("web smoke test passed with the browser boot check INCOMPLETE ...); process.exit(0);```
- **Remediation status:** MITIGATED — deploy-prod post-deploy-smoke job installs Playwright+Chromium and runs smoke-web.mjs with SMOKE_REQUIRE_BROWSER=1 when SMOKE_BASE_URL is set; host smoke gets DEPLOY_REQUIRE_BROWSER_SMOKE=1 opt-in. No authenticated login/WS smoke.

### TEST-12 — The only e2e/authz suite is thin and partly vacuous; no per-role matrix, no cross-org write tests
- Severity: P2 | Status: Confirmed | Platform: backend/ci | Component: scripts/security-authz.ts, scripts/internal-token-identity.ts
- Location: `scripts/security-authz.ts:36-98`; run at `../.github/workflows/ci.yml:750-753` (job `e2e`, `needs: [lint-js, test-go]`)
- Explanation: 98 lines, 14 check/expectDenied sites: IDOR GET user, directory leak, 401 on missing/forged token, task list exclusion (`/tasks/sent`,`/tasks/assigned`), inbox overlap. The inbox check passes vacuously if either inbox is empty (no positive control: `overlap = daveInbox.some(i => aliceKeys.has(...))`), and the task exclusions pass if dave's lists are empty. It does not test writes (PATCH/DELETE of another org's task/channel/file), role-based authorization (member vs org_admin vs super_admin), WebSocket auth, internal-service-token endpoints (separate script, 4 checks), billing/entitlement endpoints, or telemetry/integrations tenant isolation. It is wired in CI (verified) but `docker compose up --build` of the full dev stack is the only e2e.
- Impact: authZ regressions on write paths/roles are only caught by per-service integration tests; the cross-service gate is minimal.
- Verification: `grep -c "check(\|expectDenied(" scripts/security-authz.ts` = 14.
- Remediation: seed each org with data first and assert positive visibility inside own org; add write/delete cross-org cases and per-role matrix.
- Prerequisites: none
- Complexity: M
- Evidence: ```const overlap = daveInbox.some((i) => aliceKeys.has(key(i)));  check("dave's inbox shares no items with alice's", !overlap, ...)```
- **Remediation status:** PARTIAL — NEW scripts/security-authz-writes.ts: cross-org writes, member-vs-admin matrix, positive controls and state checks; node --check only, NEVER RUN, not wired into CI (handoff #10); bodies/status sets read from code, may need adjustment.

### TEST-13 — Performance gate (`loadtest/ci-gate.sh`) is wired to a workflow and a README that do not exist; no performance results are gated or stored
- Severity: P2 | Status: Confirmed | Platform: ci/infra | Component: loadtest/
- Location: `loadtest/ci-gate.sh:2-7,26-28,80-92`; `loadtest/results_prodlimits/` (empty); `ls loadtest/README*` (absent)
- Explanation: Script header says "Nightly k6 capacity gate ... see .github/workflows/loadtest-gate.yml" and anchors thresholds to `loadtest/README.md`; neither exists (workflows: build-msix, ci, codeql, deploy-prod, deploy-site, infra-policy, release*, rust-services, security-extra). Nothing in Makefile/Jenkinsfile/ci.yml references `ci-gate.sh`, `step.sh`, or k6. Only committed outputs are pprof/heap/goroutine profiles (`loadtest/pprof_profiles/`), no k6 summaries. The script runs `grafana/k6:latest` with `sudo -n docker run --network host` and ends k6 with `|| true` (the python thresholds are the real gate). Load scripts target `127.0.0.1` published ports and "are safe to run by hand on a box that also runs prod" per their own guard (aborts only if a `-prod-` container is unhealthy or load is high) — i.e. on this host they would compete with production. WS load test environment `docker-compose.ws-load.yml` exists; `ws-load-test-*` containers are exited on this host. Also `loadtest/provision.sh:27` and `mint-tokens.sh:15` carry a hard-coded default test password and tracked `users*.json` hold 26-char test emails (no tokens); accounts created by `provision.sh` would be weak if ever run against a real stack.
- Impact: no performance regression detection; any past capacity numbers in docs are unverifiable from the repo.
- Verification: `ls ../.github/workflows | grep -i load`; `grep -rn ci-gate ../.github Makefile Jenkinsfile`.
- Remediation: create the workflow against a dedicated runner (not prod), commit the baseline README/summary, pin the k6 image digest.
- Prerequisites: non-prod load host
- Complexity: M
- Evidence: ```# .github/workflows/loadtest-gate.yml``` (file absent)
- **Remediation status:** PARTIAL — ci-gate.sh no longer cites a missing workflow/README, pins k6 (K6_IMAGE), fails on k6 errors other than threshold breach; provision/mint refuse the default password off loopback. Still no workflow, dedicated runner or baseline.

### TEST-14 — `check-meeting-lifecycle-contract.py` (Go/Rust contract check) crashes and is not run by any pipeline
- Severity: P2 | Status: Confirmed | Platform: ci/backend | Component: scripts/, messaging-svc (Go vs Rust)
- Location: `scripts/check-meeting-lifecycle-contract.py:113,119`
- Explanation: Executed read-only: `AttributeError: 'NoneType' object has no attribute 'group'` at the regex `pub const {name}: \[&str; \d+\] = \[(.*?)\];` against `rust-services/messaging-svc/src/metrics.rs`. No workflow/Makefile/Jenkinsfile references it (grep). `docs/architecture/meeting-lifecycle.md:363` lists it as gate G3 ("currently does not run"), `docs/README.md:105` and the markdown-cleanup report acknowledge the failure. The only cross-implementation contract with a live test is the WS ticket vector (Go only, TEST-10).
- Impact: Go-vs-Rust divergence in grace periods / termination reasons / metric names is not detected.
- Verification: `python3 -I scripts/check-meeting-lifecycle-contract.py` (stdlib only, read-only).
- Remediation: fix the regex to the current metrics.rs shape and add to the Rust workflow `rust-first-policy` job.
- Prerequisites: none
- Complexity: S
- Evidence: ```AttributeError: 'NoneType' object has no attribute 'group'```
- **Remediation status:** RESOLVED-SRC — Contract script regex handles rustfmt-wrapped constants, fails with a message if a constant is missing, now passes on the current tree (run read-only); wired into ci.yml and Jenkins, with a pytest wrapper.

### TEST-15 — Desktop release workflow is not gated on tests and runs none
- Severity: P2 | Status: Confirmed | Platform: ci/desktop | Component: release.yml
- Location: `../.github/workflows/release.yml:40-52,169-170`; also release-macos.yml, build-msix.yml, deploy-site.yml (no test steps: grep for `npm test|vitest|pytest|go test` in them returns nothing)
- Explanation: release.yml triggers on push to Prod-Sid / tags / dispatch; the former `workflow_run: ["CI"]` gate was deliberately removed. Installers are signed and published to the update feed without any test job. (The only gate is `preflight` — secrets/config checks — and `check-*.mjs` build-artifact checks.) apps/desktop's own `test` script runs `node node_modules/electron/install.js && vitest run --passWithNoTests`.
- Impact: auto-updating clients can receive a build whose tests failed in CI.
- Verification: `grep -nE "npm test|vitest|jest" ../.github/workflows/release*.yml` (none).
- Remediation: add `needs`/`workflow_run` on CI for the same SHA or run `npm test -w @taskboard/desktop -w @taskboard/app` in `preflight`.
- Prerequisites: none
- Complexity: S
- Evidence: ```# This used to be `workflow_run: workflows: ["CI"]`, gated on CI passing first.```
- **Remediation status:** RESOLVED-SRC — release.yml gate job requires the CI workflow (which runs the JS/Go/Python tests) to succeed for the exact commit before builds with signing credentials and before publishing.

### TEST-21 — Migration testing is partial: up/apply-from-empty covered for Python, Go upgrade tests skipped, no rollback test, no Rust-vs-legacy schema drift test beyond shared-crates job
- Severity: P2 | Status: Confirmed | Platform: backend/ci | Component: migrations
- Location: `scripts/check-migrations.mjs` (CI lint-js: filenames/duplicate blocks), `scripts/check-migration-backcompat.mjs` (PR-only, `ci.yml:178-196`, `if: github.event_name == 'pull_request'`), python integration `db_app` fixtures (apply all migrations on empty PG17 as owner, then app role), `services/auth-svc/tests/integration/test_migration_lock.py`, `test_owner_migrations.py`, `services/billing-svc/tests/integration/test_migrations.py`, `services/task-svc/tests/integration/test_idempotency_migration_compat.py`, Go `migrate_upgrade_db_test.go` (TEST-01, skipped), rollback dirs `services/auth-svc/rollback/*.sql` (9 down scripts), `services/billing-svc/rollback/`
- Explanation: Apply-from-empty is exercised for auth/billing/task/integrations (CI integration matrix) but not sticky-svc/telemetry-svc (TEST-06), email-worker has `tests/test_migrations.py` unit only. Upgrade-from-previous-prod-schema test exists only for messaging-svc and is DB-gated. No test applies any `rollback/*_down.sql` (grep of tests/scripts for "rollback/" = none), so the down scripts are untested artefacts. backcompat lint runs only on pull_request events, not on direct pushes to Prod-Sid (the deploy branch).
- Impact: a migration that fails on upgrade of the real schema, or a broken down-script, is found in production.
- Verification: `grep -rn "rollback/" services/*/tests scripts` (none); `sed -n 178,182p ../.github/workflows/ci.yml`.
- Remediation: nightly job restoring a sanitized prod schema dump then applying pending migrations; test down scripts in the same job; run backcompat lint on push too.
- Prerequisites: schema-only dump
- Complexity: M
- Evidence: ```if: github.event_name == 'pull_request'```
- **Remediation status:** PARTIAL — NEW scripts/tests/test_rollback_scripts.py (static: rollback scripts have forward migrations, non-empty, drop only created tables; logic cross-checked by shell, test not run). DB round-trip/nightly job specified, not built.

### FE-08 — Frontend quality gates not wired into the Jenkins Quality Gate
- Severity: P3 | Status: Confirmed | Platform: ci/web | Component: Jenkinsfile, apps/web/package.json
- Location: `Jenkinsfile:462-490`; `apps/web/package.json:6-11`; `Makefile:2078-2101`
- Explanation:
  - `apps/web` has 3 vitest files (`prodCsp.test.ts`, `resolveBase.test.ts`, `seoStatic.test.ts`) but no `"test"` script. Jenkins runs `npm run test --workspace=@taskboard/web --if-present`, so these never run. They guard the production CSP stripping and the SEO/noindex posture.
  - `scripts/check-locales.mjs` runs only under `make test`/`make check-i18n`. The Jenkinsfile never calls `make test`, `i18n:check`, `check-bundle-parity.mjs` or `scripts/ci/check-prod-csp.mjs` (grep of Jenkinsfile, Makefile.release and scripts/ci found no invocation).
  - Lint is a thin ruleset (see FE-10).
- Root cause: Gates were added piecemeal.
- Impact: A regression in the prod CSP or locale parity could ship without the pipeline failing. Today `node scripts/check-locales.mjs` passes (8 locales × 23 namespaces, 3159 keys).
- Verification: `grep -n "\"test\"" apps/web/package.json` returns nothing; grep of the Jenkinsfile as above.
- Remediation: Add `"test": "vitest run"` to apps/web. Add `node scripts/check-locales.mjs` and `node scripts/ci/check-prod-csp.mjs --dist` to the Quality Gate.
- Prerequisites: none
- Complexity: S
- Evidence: ```"scripts": { "dev": "vite", "build": "tsc -b && vite build", "preview": "...", "typecheck": "tsc --noEmit" }```
- **Remediation status:** PARTIAL — Jenkins quality gate now runs check-locales, check-migrations and check-prod-csp (source). apps/web already has a test script. The --dist CSP check is not wired (web build happens in a container without the Caddy files).

### OPS-13 — Production runs the Rust migration partially: CI for those images is not executed on GitHub and is not a deploy gate
- Severity: P3 | Status: Confirmed | Platform: ci | Component: rust-services.yml
- Location: `GH:rust-services.yml:8-10` (header: "NOT yet executed on GitHub runners"); `Makefile:497-499` (`RUST_DEFAULT_SERVICES`); `GH:deploy-prod.yml:40-43`
- Explanation: The six services prod runs from Rust (doc-converter, integrations-svc, telemetry-svc, sticky-svc, sticky-relay, email-worker; `.deploy/rust-active`) are built on the prod host from `rust-services/*/Dockerfile`. Their fmt/clippy/test/parity jobs live in a separate path-filtered workflow that the deploy does not wait on. Makefile comments state none of the Rust services is parity validated and fallback only covers build/health failure. Rust toolchain consistency: `rust-toolchain.toml` 1.100.0, toolchain Dockerfile base `rust:trixie@sha256:0b0e...` documented as 1.100.0 (not re-verified), Go 1.26 consistent across go.mod/CI/Dockerfile, Python 3.13 and Node 22(.13.0) consistent.
- Impact: Behavioural regressions in Rust services reach production without a green parity run.
- Remediation: Make `rust-services.yml` jobs required for the deploy (single aggregate gate) or run them in the existing CI workflow.
- Prerequisites: OPS-06
- Complexity: S
- Evidence: ```# STATUS: written alongside the code and NOT yet executed on GitHub runners.```
- **Remediation status:** MITIGATED — deploy-prod verify requires the Rust workflow to have succeeded whenever it ran for the SHA, mandatory with DEPLOY_REQUIRE_RUST_GATE=true; added per-service Rust suites. Rust workflows remain unexecuted on runners.

### OPS-15 — CI coverage and supply-chain gaps (lower severity)
- Severity: P3 | Status: Confirmed | Platform: ci | Component: ci.yml
- Location: `GH:ci.yml:80-90, 364-376` (Go lint/test matrices omit `sticky-relay` and `region-bridge`; `security-go` includes them); `ci.yml:607-641` (Trivy image scan `exit-code: "0"`, matrix omits telemetry-svc, sticky-svc, graph-gw and all Rust images); `ci.yml:657` (`go install ...govulncheck@latest`); `ci.yml:448-455` (`minio/minio:latest`, `minio/mc:latest`); `ci.yml:68` (`ruff format --check` non-blocking); no image signing/provenance (cosign) in Jenkinsfile or release flow
- Explanation: Verified from the files. A deployed Go service (sticky-relay is still the legacy image option) has vulnerability scan but no test/lint job; image CVEs are informational only.
- Impact: Regressions and base-image CVEs can ship; floating scanner/test image tags make CI non-reproducible.
- Remediation: Add the missing services to the matrices, make Trivy image scan blocking at CRITICAL for deployed images, pin `govulncheck`, MinIO and mc by version/digest.
- Prerequisites: none
- Complexity: S
- Evidence: ```matrix: service: [notification-svc, messaging-svc, ws-gateway, shared/kafkaauth, shared/internalauth]   # lint-go / test-go
exit-code: "0"   # Trivy image scan```
- **Remediation status:** PARTIAL — Added sticky-relay, region-bridge, shared Go modules; CRITICAL image scan blocks; govulncheck, MinIO and mc pinned; sticky-svc/telemetry-svc scanned. No cosign/provenance; ruff-format still non-blocking (owner decision).

### TEST-10 — New WS-ticket (SEC-01) tests and some desktop/web tests were written source-only and "NOT RUN" but are committed to prod branch
- Severity: P3 | Status: Probable | Platform: backend/ci | Component: services/ws-gateway/internal/wsticket, internal/server
- Location: `services/ws-gateway/internal/wsticket/{ticket,service,envelope,store_redis}_test.go:1`, `services/ws-gateway/internal/server/wsticket_e2e_test.go:1`, `apps/desktop/src/main/ipc-sender-core.test.ts:1`, `apps/web/src/prodCsp.test.ts:1`
- Explanation: headers say "NOT RUN — NON-PRODUCTION HOST REQUIRED (written source-only on the production VM; never executed)". ws-gateway production code already imports wsticket (`cmd/ws-gateway/main.go:33,264-269`). First CI execution of `go build ./... && go test -race ./...` for ws-gateway may fail to compile/pass; since `test-go` is part of the deploy gate chain, a red first run would block auto-deploy, a green one would be the first evidence. The e2e test additionally `t.Skip`s when Redis is unreachable (so in CI `test-go` it will skip, and only the broken `-run Integration` job (TEST-02) has Redis). The WS ticket known-answer vector `contracts/ws-ticket/vector.json` is consumed only by the Go test (`envelope_test.go:28`); Rust ws-gateway has no consumer, so the cross-language contract is unenforced.
- Impact: uncertain compile/pass status of security-critical ticket code; unknown until CI runs.
- Verification: `grep -rl "NOT RUN" services apps --include=*test*`.
- Remediation: run on a non-prod host (`go vet ./... && go test -race ./...` in ws-gateway) before merging; add Redis service container.
- Prerequisites: non-prod host with Go 1.26
- Complexity: S
- Evidence: ```// NOT RUN — NON-PRODUCTION HOST REQUIRED (written source-only on the production VM).```
- **Remediation status:** PREPARED — First-run protocol for ~47 NOT RUN test files in docs/operations/TEST_HYGIENE_PLAN.md s1; needs a non-production host with Go/Node/Python/Rust toolchains. Nothing run.

### TEST-16 — Several test files/suites exist that no GitHub pipeline executes
- Severity: P3 | Status: Confirmed | Platform: ci | Component: scripts/, services/graph-gw, infra, tools
- Location: `scripts/tests/deepmerge-security.test.mjs`, `scripts/tests/macos-bundle.test.mjs` (ci.yml:550-553 runs only `ci-regressions.test.mjs` and `test_send_alert.py`); `scripts/ci/*.test.mjs` (pipeline 58, release-manifest 20, check-prod-csp 10 tests — Jenkins + `make check-ci-scripts` only); `services/graph-gw/test/*.node.mjs` and `infra/observability/tests/prometheus-discovery.node.mjs` (vitest glob doesn't match `*.node.mjs`; `make test` only — Makefile:2093 comment says they "were never run by anything"); `scripts/test-vm-memory-monitor.sh`; `tools/donation-archive/tests/test_donation_archive.py` (feature removed); `scripts/ci/backup-restore-selftest.sh` (6-10 min Docker self-test, manual); `scripts/restore-test.sh`.
- Impact: dependency-override security regression test (deepmerge GHSA) and release tooling tests silently rot on GitHub.
- Verification: `grep -rn "deepmerge-security\|macos-bundle.test" ../.github Makefile Jenkinsfile package.json` (none).
- Remediation: extend `test-scripts` to `node --test scripts/tests/*.test.mjs scripts/ci/*.test.mjs services/graph-gw/test/*.node.mjs infra/observability/tests/*.node.mjs`.
- Prerequisites: none
- Complexity: S
- Evidence: ```run: node --test scripts/tests/ci-regressions.test.mjs```
- **Remediation status:** PARTIAL — test-scripts now runs scripts/tests, scripts/ci, graph-gw and observability node tests, the Python contract and guard tests, check-rust-first self-test and the vm-memory test. backup-restore-selftest and donation-archive tests still unwired.

### TEST-17 — Mock-only / fake-DB unit tests assert SQL strings and call wiring, not behaviour (samples) and ~120 tests have no assertion
- Severity: P3 | Status: Confirmed | Platform: backend | Component: python services
- Location: samples below; scan: AST scan of 2753 python `test_*` functions found 120 with no `assert`/`raises`/`assert_*` (e.g. `services/telemetry-svc/tests/test_file_audit_forward.py:143,148`, `services/billing-svc/tests/integration/test_migrations.py:40`, `services/auth-svc/tests/test_captcha_service.py:279,347,353`, 8+ `test_config_failclosed.py::test_prod_good_config_passes` style "does not raise", `*/test_org_purge.py::..._is_idempotent_...`)
- Explanation (8 mock-heavy samples examined; none bypass auth, all are labelled in their docstring as unit-level):
  1. `services/integrations-svc/tests/test_refresh_worker.py` — `_FakeDb` records SQL; asserts `"refresh_claimed_at = now()" in updates[0]` (string match on SQL).
  2. `services/task-svc/tests/test_outbox_lock_release.py` — fake session; asserts the *shape* of `FOR UPDATE SKIP LOCKED`/quarantine call order. Real lock behaviour is only in integration `test_outbox_single_drainer.py` (CI-run) so the pair is acceptable.
  3. `services/auth-svc/tests/test_password_reset_lockout.py` — every collaborator is `AsyncMock`; only `reset_lockout.assert_awaited_once_with(conn, "identity")`.
  4. `services/auth-svc/tests/test_change_password.py` — mocks service layer; asserts 401/422/429 + `assert_not_called` (status + call-wiring only).
  5. `services/auth-svc/tests/test_internal_org_entitlement.py` — fake engine returns canned row; only route function logic.
  6. `services/billing-svc/tests/test_exemption_enforcement.py` — fake `httpx.AsyncClient`; asserts captured request dict (contract with auth-svc is not tested against the real endpoint).
  7. `services/task-svc/tests/test_consumer_batching.py` — fake Kafka consumer; solid ordering/retry assertions with messages (good).
  8. `packages/app/src/features/CallRoom.test.tsx` — 22 `vi.fn/vi.mock`, DOM assertions on mocked LiveKit tracks.
  Weak tests: `telemetry-svc test_an_invalid_payload_is_not_retried...` and `test_a_refused_actor_is_logged_not_retried` assert nothing (name promises "not retried"/"logged"); `billing test_migrations_are_idempotent` comment says "must not re-insert ledger rows" but asserts nothing.
- Impact: Low individually; these names overstate coverage.
- Verification: `python3 -I <ast scan>` (script kept in scratchpad `noassert.py`); `grep -c assert` on cited files.
- Remediation: add assertions (call count on mock transport, caplog) or rename.
- Prerequisites: none
- Complexity: S
- Evidence: ```await audit_forward.forward_file_events("org-1", [{"eventId": "e1"}], client=c)   # test body ends here, no assert```
- **Remediation status:** NEEDS-DECISION — No mass edits. Plan: CI lint for assertion-free tests with a shrinking allowlist of the ~120, triage rules; owner decides allowlist-first vs fix-first (TEST_HYGIENE_PLAN s2).

### TEST-18 — Timing-based tests: 134 `time.Sleep` in Go tests, 57 sleeps in Python tests; `-race` used only in GitHub CI
- Severity: P3 | Status: Probable | Platform: ci | Component: ws-gateway, notification-svc, messaging-svc, auth-svc
- Location: `services/ws-gateway/internal/server/presence_devices_test.go` (18 sleeps), `fanout/fanout_test.go` (7), `presence/batch_test.go`, `presence_grace_test.go`, `router/recovery_test.go`; notification `outbox_db_test.go` (6), messaging `kafka/outbox_poller_db_test.go` (5); python `auth-svc/tests/integration/test_billing_sync_job.py:217`, `test_ownership_transfer.py:337,390`, `test_deletion_safety.py:355` (0.6-1.8 s lock-overlap sleeps)
- Explanation: Presence/grace tests assert state after fixed `time.Sleep(testBatch+100ms)` / `testGrace/4`, which is sensitive to CI load under `-race`; concurrency tests use sleeps to force overlap. No `t.Parallel()` anywhere (0 hits), `-count=1`, no random-without-seed (0 hits for rand/shuffle in tests), no pytest-randomly/xdist → no ordering randomisation either (order-dependence untested). Jenkins runs `go test ./...` without `-race` and without `-count=1`.
- Impact: intermittent CI failures or, worse, habituation to re-runs.
- Verification: `grep -rn "time.Sleep(" --include=*_test.go services | wc -l` = 134.
- Remediation: replace with `eventually`-style polling helpers; add `-race` to Jenkins.
- Prerequisites: none
- Complexity: M
- Evidence: ```time.Sleep(testGrace / 4)\n r.device(t) // back well inside the grace period```
- **Remediation status:** NEEDS-DECISION — No mass edits. Plan: eventually() helper per Go module, barrier handshakes, Jenkins -race -count=1 (CI owner), shuffle in a scheduled run (TEST_HYGIENE_PLAN s3).

### TEST-19 — Leftover test infrastructure on the prod host (read-only observation)
- Severity: P3 | Status: Confirmed | Platform: infra | Component: docker host
- Location: docker (live)
- Explanation: Running (Up 2 days): `bliss-itest-pg` (postgres:17-alpine, 85 MiB/1 GiB), `bliss-itest-kafka` (apache/kafka:3.9.0, ~414 MiB/1 GiB), `bliss-itest-redis` (4 MiB/256 MiB) — all on internal-only network `bliss-itest-net`, no published ports, mem-capped, tmpfs data, created by `rust-services/tools/dev/itest-infra.sh up` (state file `~/.cache/bliss-itest.env`, 0600, holds per-run random credentials). `test-pg` (postgres:17-alpine, Up 2 days, created 2026-12-03 06:57) on network `test-dns-net`, NO memory limit (reports 35 GiB limit), no itest label, not created by a repo script I found. Exited leftovers: `ws-load-test-{messaging-svc,ws-gateway,kafka-topic-init,jwks,kafka,postgres,redis}-1` (+ volume `ws-load-test_pgdata`, network `ws-load-test_ws-test`), `bw-donation-test-pg`, `rnr-test-redis`; networks `auth-itest-net-750520`, `bliss-itest-net`, `test-dns-net`; volumes `gopg-modcache`, `gopg-buildcache`, `gotest-gocache`. Total containers 52. The itest trio consume ~0.5 GiB RAM permanently on a VM that has been powered off under load twice.
- Impact: small but non-zero RAM and attack-surface; `test-pg` is uncapped. None published to host ports (Ports shows only internal exposes).
- Verification: `docker ps --format '{{.Names}}|{{.Status}}' | grep -E 'itest|test-pg'`; `docker inspect test-pg --format '{{.HostConfig.Memory}} {{json .NetworkSettings.Networks}}'`.
- Remediation: `rust-services/tools/dev/itest-infra.sh down` (touches only label `bliss.rust.itest=1`); remove `test-pg`, exited ws-load/bw-donation/rnr containers and unused volumes after owner OK. (Not performed — read-only audit.)
- Prerequisites: owner approval
- Complexity: S
- Evidence: ```bliss-itest-pg|postgres:17-alpine|Up 2 days``` / ```test-pg ... mem=0```
- **Remediation status:** PREPARED — Runbook entry HOST_RUNBOOK_AUDIT_2026-12 s12 (list, itest-infra.sh down, test-pg owner check, exited ws-load/donation/rnr containers). Host action; no container touched (read-only docker ps).

### TEST-20 — Minor CI hygiene: non-blocking and filtered steps
- Severity: P3 | Status: Confirmed | Platform: ci | Component: ci.yml
- Location / explanation:
  - `ci.yml:68` `ruff format --check` `continue-on-error: true` (documented); ruff lint covers 8 paths only (not billing-svc, telemetry-svc, sticky-svc, doc-converter, shared/outbox_dlq etc.).
  - `ci.yml:641` Trivy image scan `exit-code: "0"` (non-blocking, documented); `:596-605` Trivy fs blocks only CRITICAL.
  - `ci.yml:572,601` `trivyignores: Bliss-Work/.trivyignore` — file was deleted (commit d9966bd9; `git ls-files | grep trivyignore` empty). Potential: trivy-action may error or ignore silently; not verified.
  - `--passWithNoTests` on packages/app, shared, ui, apps/desktop, services/graph-gw (package.json test scripts): an accidental glob/config break would still pass; currently each has tests (app 253 files, shared 42, ui 6, desktop 45, graph-gw 6).
  - `ci.yml:657` `go install govulncheck@latest` unpinned; `loadtest/ci-gate.sh` `grafana/k6:latest`.
  - `security-trivy-image` matrix omits Rust images and sticky-svc/telemetry-svc.
  - No required-skip guard: pytest `importorskip("fastapi"/"pytest_asyncio"/"httpx"…)` appears ~100 times; if a dependency fails to install the module silently skips rather than errors.
- Impact: low.
- Verification: grep the cited lines.
- Remediation: fail on `skipped` count increase (`pytest -rs` + `--strict-markers` + script), pin tools.
- Prerequisites: none
- Complexity: S
- Evidence: ```continue-on-error: true``` (ruff format) / ```exit-code: "0"```
- **Remediation status:** PARTIAL — Removed the deleted trivyignores reference, CRITICAL image scan blocks, tools pinned, importorskip-style skips fail unit jobs. ruff format stays non-blocking and ruff scope/--passWithNoTests/Rust-image scans are unchanged (NEEDS-DECISION on style).

### TEST-22 — Developer hazard: testcontainers-backed integration tests spawn containers on whatever Docker daemon the runner uses
- Severity: P3 | Status: Confirmed | Platform: infra | Component: tests (auth/task/billing/integrations/sticky conftests)
- Location: `services/{auth,task,billing,integrations,sticky}-svc/tests/integration/conftest.py` (`PostgresContainer("postgres:17-alpine")` fallback when `TEST_DATABASE_URL` unset)
- Explanation: Running `pytest -m integration` on this prod host (host docker socket) creates containers next to production; the sandbox runner (`tools/dev/python-svc-sandbox.sh`) avoids this by passing `TEST_DATABASE_URL` and no docker socket. Not a defect in CI; a warning for whoever runs suites here.
- Impact: resource contention on a VM that has crashed under load.
- Verification: read conftests (dual-mode DSN/testcontainers).
- Remediation: document; always use the sandbox runner on this host.
- Prerequisites: none
- Complexity: S
- Evidence: ```dsn = os.environ.get("TEST_DATABASE_URL")\n if dsn: yield dsn; return\n from testcontainers.postgres import PostgresContainer```
- **Remediation status:** PREPARED — Rule + proposed fixture guard documented (sandbox runner only; never pytest -m integration on the prod Docker socket) in TEST_HYGIENE_PLAN s5 and host runbook s12.

### PY-24 — Request body cap is Content-Length-only in every Python service
- Severity: INFO | Status: Confirmed | Platform: backend | Component: `*/app/middleware.py` (task, billing, telemetry, sticky, integrations, auth)
- Location: e.g. `services/task-svc/app/middleware.py:23-44`, `services/billing-svc/app/middleware.py:18-35`
- Explanation: the 1 MiB limit is enforced only from the `content-length` header; a chunked request bypasses it. Edge defence: Caddy `request_body max_size 1MB` is configured only for the AEIV webhook (`Caddyfile.waf:262`); other routes rely on the WAF default (not verified here).
- Remediation: wrap `receive()` to count bytes. Complexity: S.
- **Remediation status:** RESOLVED-SRC — Request-size limiter in task, billing, telemetry, sticky and integrations is now a pure-ASGI wrapper that counts streamed bytes (chunked bodies capped too); auth-svc already streamed. Tests added in each service (not run).


## Verified-OK controls (checked and found correct)

#### Testing & verification (J)

- No test conftest bypasses authentication: `services/auth-svc/tests/integration/conftest.py:204-243` stubs only the JWKS key fetch and mints a REAL Ed25519-signed JWT via `mint_access_token`; org_admin vs super_admin tokens exercise the real role check (comment lines 233-237). Other conftests (task/billing/telemetry/auth unit) only adjust `sys.path`. No `PYTEST_CURRENT_TEST`/`TESTING`/`AUTH_DISABLED` switches in app code (grep over services/*/app, shared, rust src: none).
- Python integration suites test RLS honestly: DB fixtures connect as a NOSUPERUSER, non-owner role (`auth-svc/tests/integration/conftest.py:76-104` `SET ROLE rls_test`; `task-svc/.../conftest.py:54-110` `task_app_test` role with explicit "never BYPASSRLS" comment), and `app.bypass_rls` is set transaction-locally (`is_local=true`, conftest:129-133). `auth-svc/tests/integration/test_rls_isolation.py` (6 tests: scoped SELECT, unset GUC fails closed, forged WHERE, WITH CHECK on insert, UPDATE cross-org, bypass).
- `services/auth-svc` is the best-covered component: 111 test files/1091 funcs incl. `integration/test_refresh_reuse.py`, `test_login_lockout_second_factor.py`, `test_mfa*.py`, `test_authz_version.py`, `test_org_mfa_policy.py`, `unit test_refresh_rejection.py`, `test_jwt_verify.py`, `test_rbac_policy.py`, `test_super_admin_login.py`, `test_prune_refresh_tokens.py`.
- Billing: `billing-svc/tests/integration/test_purchases.py` posts to the real Razorpay webhook route with HMAC (`_post_webhook`), `test_reconciliation.py`, `test_renewal.py`, `test_ledger.py`; `tests/test_razorpay_client.py:244-300` webhook/checkout signature (valid, tampered, reserialized body, missing secret); `tests/test_authz_guard.py`; auth-svc `integration/test_aeiv_billing.py`, `test_billing_lifecycle.py`, `test_billing_seats.py`.
- CI Go job uses `-race` (`ci.yml:382`) and `-count=1`; doc-converter CI job runs a rich hostile-input suite + container isolation checks (`ci.yml:476-520`, `services/doc-converter/tests/security_check.sh`); the MinIO job's `-run S3Integration` correctly matches `TestS3Integration*` and honours `S3_TEST_ENDPOINT` (`messaging-svc/internal/blob/s3_integration_test.go:37`).
- The security cross-org suite is invoked in CI (`ci.yml:750-753`) and internal-token regression too; both exit non-zero on failure (`scripts/security-authz.ts:98,103`).
- Rust: fmt, clippy `-D warnings`, `cargo test --workspace --locked`, cargo-deny, cargo-audit in `rust-services.yml:92-105`; shared crates run against real Postgres/Kafka/Redis and replay cases generated from the Python guard/verify_bearer (`:165-182`); sticky-relay old/new parity incl. Kafka outage (`:188-209`); `scripts/ci/check-rust-first.test.sh` negative-case self-test.
- Isolation of the sandbox runners: `tools/dev/python-svc-sandbox.sh` (internal docker network, tmpfs PG17/Redis, read-only repo mount, cap-drop ALL, memory guard 10 GiB, cleanup trap) and `rust-services/tools/dev/itest-infra.sh` (`--internal` net, labels, random creds, memory caps, no prod volumes/env) and `scripts/go-pg-tests.sh` (internal net, NOBYPASSRLS role, 6 GiB guard) are well constructed.
- Test code does not reach production: no test references `.env.prod`, docker.sock, prod hostnames or external payment/mail APIs (grep over tests of services/ packages/ apps/); network access is stubbed (`httpx` fakes, `httpx.MockTransport`).
- Jenkinsfile quality gate is blocking (`failFast true`, `set -e`) and runs lint+typecheck+JS, Go vet+test, pytest (`-m "not integration"`), `node --test scripts/ci/*.test.mjs` before any image is built (`Jenkinsfile:472-519`).
- `.only` / `fit` / `fdescribe` are not present anywhere in JS/TS tests; the only JS skips are `apps/mobile/src/push/__tests__/pushChannels.test.ts:65` (conditional on file existing) and one `it.todo` in `tabReset.test.tsx:254`.

## Not examined / Blocked

#### Testing & verification (J)

- GitHub Actions run history (never queried: no API use) — cannot say whether ci.yml/rust-services.yml have ever been green; TEST-03 conclusion on CI-redness is therefore from static analysis only.
- No test was executed, so pass/fail status, actual skip counts and flakiness are unmeasured; "tests that assert only a status code" in Go/HTTP handler tests (messaging-svc/internal/api 46 files, notification httpapi) were not systematically scanned — only Python no-assert scan (AST) and JS/Go grep for `assert True`/missing assertions (none found; 4 Go helper test files have no assertion by design).
- Rust test quality (mock vs real) not sampled; only counts/ignore reasons and runner mapping examined. Rust sticky-svc/telemetry-svc differential/parity runners not read.
- Mobile (apps/mobile jest, 123 files/1467 tests) and desktop vitest content not sampled beyond skip/only and 1 mock-heavy example (CallRoom).
- `trivy-action` behaviour with a missing `trivyignores` file not verified (Potential).
- WebSocket coverage: ws-gateway has 52 Go test files (hub, presence, fanout, router, wsticket) — wsticket e2e uses real hub + Redis but skips without Redis; websocket load via `loadtest/k6/websockets.js`, `rust-services/tools/ws-load*` are manual. Rust ws-gateway: only `tests/redis.rs` (ignored). Chaos/failure-recovery: only manual scripts (`task-svc/scripts/chaos_*.py`, `outbox-chaos.py`, `rust-services/tools/ws-load/failure-injection.py`) and Rust sticky-relay outage parity (CI); no automated chaos in CI for Go/Python services.
- Critical-path gaps (no automated test found anywhere): password-reset/session revocation end-to-end across services (unit-mock only for reset lockout); per-role authZ matrix across Go services (messaging/notification role checks have unit tests, no cross-service matrix); RLS-coverage meta-test (no test enumerates every org-scoped table to assert RLS enabled+forced — `pg_policies` is referenced only by a telemetry test and messaging snapshot tests); automated rollback (`rollback/*_down.sql`); backup/restore is covered only by manual `scripts/ci/backup-restore-selftest.sh`; billing webhook IS covered (integration), entitlement propagation to Go services (jwt plan claims: `shared/jwtauth` tests exist but are not run in CI).
