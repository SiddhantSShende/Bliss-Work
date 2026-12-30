# Security Test and Regression Results — 2026-12-29

> **r1 record (kept because the ledger evidence column cites this path).** Superseded by the r2 results (Rust 1421 passed / 2 failed / 271 ignored; telemetry-svc 283 passed, 23 skipped; the "37 tests in the targeted run" figure below could not be reproduced: 13 for the validator file, 283 for the whole suite), stated once in [SECURITY_REMEDIATION_PROGRAMME.md](SECURITY_REMEDIATION_PROGRAMME.md) section 6.

Every result below was produced in this session in disposable containers. "Baseline" = HEAD dependencies in a clean worktree/lock.

## Python services (new pins)
| Suite | Result |
|---|---|
| auth-svc | 1 failure, **pre-existing** (identical on clean HEAD): `test_recovery_after_the_deletion_has_run_cannot_resurrect_the_organisation`. captcha + invites_batch tests (python-multipart 0.0.37, pillow 13) pass |
| billing-svc, sticky-svc, integrations-svc | pass |
| task-svc | 1 error: testcontainers needs a Docker socket (withheld by sandbox) — environmental |
| telemetry-svc | pass (37 tests in the targeted run incl. the new validator tests; full suite rc=0) |
| shared/tracing | 9 passed |
| email-worker | no test run; `pip` dry-run resolves the new pins |

## Go (real `go get` + `go mod tidy`)
18/18, 12/12, 18/18 build/vet/test stages green across three batches (messaging-svc, notification-svc, region-bridge, ws-gateway, sticky-relay, shared/kafkaauth, shared/jwtauth, shared/workermetrics). Five service images rebuilt on Go 1.26.12 base.

## Rust
`cargo update -p lettre --precise 0.11.26` / `-p serde_json --precise 1.0.157`: 3 version swaps (lettre, email-encoding, serde_json) plus 2 dependency-edge re-resolutions (os_pipe→windows-sys 0.48.0, tempfile→getrandom 0.3.4). Workspace: **1414 passed, 2 failed, 271 ignored** (ignored need Postgres). The 2 failures (`migration_checksums.rs`) are pre-existing and unrelated (NEW-06). Ignored tests were **not** run.

## npm / web (new lock vs HEAD lock, same harness)
| Workspace | New lock | HEAD lock |
|---|---|---|
| shared | 335 pass | 335 pass |
| ui | 361 pass | 361 pass |
| app | 3254 pass / 1 fail | 3254 pass / 1 fail (same test: `noOfficeReaders`) |
| graph-gw | 12 pass | 12 pass |
| typecheck (all workspaces) | rc=0 | rc=0 |
Docker web build (`npm ci` + `tsc -b && vite build`) passes; all 5 patch-package patches apply. The single app failure is a repo-scanning test that cannot pass in the reduced copy; it was **not** re-run in the full tree.

## Containers
- apps/web image: runs as uid 101, HTTP 200 on `/` and `/version.json`.
- Observability tier with `cap_drop: ALL` + `no-new-privileges`: 9 of 10 stay up in project `bwhard`; `kafka-exporter` exits only because Kafka wasn't started. Project removed; 0 containers/volumes left.

## Not tested
Browser/E2E, load/perf, production deployment, Kotlin/Swift/C/C++, the 271 DB-dependent Rust tests, `pytest-asyncio`-dependent upgrade, email-worker suite.
