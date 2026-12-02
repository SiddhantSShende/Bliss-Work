# Rust migration status

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/migration/rust/INVENTORY_16_COMPLETION_MATRIX.md` | [Inventory completion matrix (16 entries)](#merged-record-inventory-completion-matrix-16-entries) | `554ece21f875dab6` |


> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/migration/rust/BLISSWORK_RUST_MIGRATION_MASTER_TRACKER.md` | [BlissWork Rust Migration Master Tracker](#merged-record-blisswork-rust-migration-master-tracker) | `2377eab8a4962825` |
> | `docs/migration/rust/MIGRATION_COMPLETION_REPORT.md` | [Migration completion report — implementation phase (2026-11-23)](#merged-record-migration-completion-report--implementation-phase-2026-11-23) | `14dc5a1b9c85399f` |
> | `docs/migration/rust/REMAINING_IMPLEMENTATION_GAPS.md` | [Remaining implementation gaps](#merged-record-remaining-implementation-gaps) | `e821983655fb85f8` |
> | `docs/migration/rust/NEXT_VALIDATION_PLAN.md` | [Next validation plan (consolidated, dev host only)](#merged-record-next-validation-plan-consolidated-dev-host-only) | `de4a4632a230a898` |
> | `docs/migration/rust/UNVALIDATED_SOURCE_CHANGES.md` | [Unvalidated source changes](#merged-record-unvalidated-source-changes) | `ec441596b2dae5be` |
> | `docs/migration/rust/ENVIRONMENT_GATE_REPORT.md` | [Development-host environment gate — FAILED (2026-11-24)](#merged-record-development-host-environment-gate--failed-2026-11-24) | `97e473ed04b20754` |
> | `BLISSWORK_RUST_MIGRATION_STATUS.md` | [BlissWork Rust Migration Status Audit](#merged-record-blisswork-rust-migration-status-audit) | `cc2958f6f63726ef` |


## Current state at a glance (verified 2026-11-26)

*This section is the current summary. Everything below it, including the merged records, describes the state on the date shown in each part; where they disagree with this section, this section and the evidence it cites win.*

**Implemented → compiled → tested → parity validated → deployment configured → running → production verified are different things here, and the answer differs by service.**

| Service(s) | Rust source in `rust-services/` | Deployment configured (`Makefile` `RUST_DEFAULT_SERVICES`, `docker-compose.rust.d/*.yml`) | Running in production (`docker ps`, 2026-11-26) | Parity validated |
|---|---|---|---|---|
| doc-converter, integrations-svc, telemetry-svc, sticky-svc, sticky-relay, email-worker | Yes | **Yes**, default for `make prod-deploy`; `.deploy/rust-active` lists these six | **Yes**: `task-board/<svc>-rust:3d28c0ce` containers, all healthy (started minutes before the check, so recently redeployed) | **No**: no service is parity validated (`evidence/2026-11-25-remediation/FINAL_REMEDIATION_REPORT.md`, section "No service is PARITY VALIDATED") |
| auth-svc, billing-svc, task-svc, notification-svc | Yes (ported up to the legacy behaviour in commit `b2accc77`, merged in `3d28c0ce`) | **Yes since 2026-11-27** (overlay files added, in `RUST_DEFAULT_SERVICES`); not yet deployed | **No** as of 2026-11-26: legacy images | No |
| messaging-svc, ws-gateway | Yes | **No**, deliberately: messaging's Rust build refuses `EXTMAIL_ENABLED=true` (set in `.env.prod`); ws-gateway has an overlay and `healthcheck` command (2026-11-27, never compiled) but is opt-in only | **No**: legacy images | No |
| graph-gw (Node), region-bridge (Go) | No Rust implementation: graph-gw is retained by decision; region-bridge's migrate/retire disposition is an owner decision (`region-bridge-migration.md`) | n/a | not checked | n/a |

* **Compiled and tested:** the compile, clippy, format, unit, `cargo deny` and `cargo audit` gates were run on 2026-11-25 and recorded in `evidence/2026-11-25-remediation/FINAL_REMEDIATION_REPORT.md` (1271 unit tests passing at that time). They have **not** been re-run for this summary, and the infrastructure-dependent tests, differential parity, real TLS/SMTP handshakes and OpenTelemetry export are recorded there as not done.
* **Workspace facts re-checked on disk 2026-11-26:** `rust-services/Cargo.toml` has 13 shared crates, 12 service/worker crates and 4 tools (the "11 foundation crates" in older sections is out of date); `Cargo.lock` has 411 packages (the "401 hand-edited" lock described in older sections was recovered on 2026-11-25).
* **Deployment approval:** this set of documents does not record who approved running the six services as Rust by default, and `docs/deployment/rust-first.md` states that none of them is parity validated. That is an open governance question, not something this page settles. Production behaviour beyond the container health checks has not been verified here.
* **Superseded statements below** (kept as history): "PARITY_VALIDATED" labels for doc-converter and sticky-relay (superseded by the FINAL_REMEDIATION_REPORT statement above); "Python/Go remains the production implementation" (true for the other six, not for these six); "nothing compiled or run", "lock corrupt", "captcha/`lettre` missing" and "never build on this host" (all overtaken by the 2026-11-25 remediation and the owner-authorised build exception); the working-copy path `/home/blisswork/work/rust-migration-wc` (no longer exists).
* **Where things went:** the former tracker, completion report, remaining-gaps list, validation plan, unvalidated-changes list, host-gate report and the repo-root status audit are merged at the end of this file; per-service detail stays in the `*-migration.md` files; the decision records are merged into `OWNER_DECISIONS_REGISTER.md` (D-06 and D-I remain separate because source code cites them).

> **2026-11-23 implementation phase (supersedes the per-service rows below where they conflict).** Programme state: **BLOCKED** — open owner decisions (`OWNER_DECISIONS_REGISTER.md`) and no validation of any kind has been run on this phase's source. All 16 inventory entries now have a recorded disposition; see `MIGRATION_STATUS.md` (section below) (per-entry detail), `MIGRATION_STATUS.md` (section below), `MIGRATION_STATUS.md` (section below), `MIGRATION_STATUS.md` (section below), `MASTER_MIGRATION_AUDIT.md` (section "Merged record: Cross-service contract audit (source level)"), `MIGRATION_STATUS.md` (section below). Phase states used: `SOURCE_IMPLEMENTED_UNVALIDATED`, `SOURCE_COMPLETE_PENDING_REVIEW`, `BLOCKED_BY_OWNER_DECISION`, `RETAINED_NON_RUST_APPROVED` — none is PARITY_VALIDATED, CI_VALIDATED or DEPLOYED, and the earlier ladder evidence below predates this phase and does not cover the new source. This phase's work is in the working copy `/home/blisswork/work/rust-migration-wc` (not merged into the production repo tree, not committed).
>
> | # | Entry | State |
> |---|---|---|
> | 1 | auth-svc | SOURCE_IMPLEMENTED_UNVALIDATED (captcha image blocked on a crate) |
> | 2 | billing-svc | SOURCE_IMPLEMENTED_UNVALIDATED (D-01 isolation layer not implemented) |
> | 3 | doc-converter | SOURCE_COMPLETE_PENDING_REVIEW |
> | 4 | email-worker | SOURCE_IMPLEMENTED_UNVALIDATED (D-02a; SMTP needs `lettre`) |
> | 5 | graph-gw | RETAINED_NON_RUST_APPROVED (no signed record located) |
> | 6 | integrations-svc | SOURCE_IMPLEMENTED_UNVALIDATED (D-I1..D-I10 open) |
> | 7 | messaging-svc | SOURCE_IMPLEMENTED_UNVALIDATED (BW2-03; recurring meetings 501 on D-T1; recordings/S3 refused) |
> | 8 | notification-svc | SOURCE_IMPLEMENTED_UNVALIDATED (D-02b) |
> | 9 | region-bridge | BLOCKED_BY_OWNER_DECISION |
> | 10 | sticky-relay | SOURCE_COMPLETE_PENDING_REVIEW |
> | 11 | sticky-svc | SOURCE_IMPLEMENTED_UNVALIDATED |
> | 12 | task-svc | SOURCE_IMPLEMENTED_UNVALIDATED (D-T1 blocks recurrence deadline rules) |
> | 13 | telemetry-svc | SOURCE_IMPLEMENTED_UNVALIDATED (legacy desktop-sampler/ingest-token code does not exist) |
> | 14 | ws-gateway | SOURCE_IMPLEMENTED_UNVALIDATED |
> | 15 | delivery-svc | SOURCE_IMPLEMENTED_UNVALIDATED (independent audit: 27 findings, 20 fixed) |
> | 16 | outbox-redrive | SOURCE_IMPLEMENTED_UNVALIDATED |
>
> Shared crates changed in source this phase: `bliss-kafka` (selectable partitioner, murmur2), `bliss-outbox-worker` (`KafkaPublisher::partitioner`), `bliss-redis` (`TlsOptions`, `open_with_tls`). Workspace: 29 members; `Cargo.lock` 401 packages, hand-edited, never verified by Cargo.


Last updated 2026-11-23 (source-only increment appended at the end; the table rows below predate it). This file states what is **actually** done and evidenced. A status advances past a step only when that step's evidence exists; the ladder is never skipped.

Ladder: `NOT_STARTED` → `ANALYSIS_COMPLETE` → `CONTRACT_CAPTURED` → `IMPLEMENTATION_IN_PROGRESS` → `IMPLEMENTED` → `UNIT_TESTED` → `INTEGRATION_TESTED` → `PARITY_VALIDATED` → `CI_VALIDATED` → `SHADOW_VALIDATED` → `CUTOVER_COMPLETE` → `LEGACY_REMOVAL_APPROVED`

* `INTEGRATION_TESTED` = exercised against the real dependency (Postgres, Kafka, Redis) in a throwaway container.
* `PARITY_VALIDATED` = differential tests against the **real legacy code** (run in the legacy images / Go toolchain), with accepted differences written down.
* **`CI_VALIDATED` requires a passing GitHub Actions run. `.github/workflows/rust-services.yml` has been written but has never executed on GitHub, so no item below is `CI_VALIDATED`.** "CI" in this file means "reproducible locally with the exact command that the workflow runs", not "green on GitHub".

All commands run from `Bliss-Work/rust-services` unless noted; cargo always runs in the pinned toolchain image through `tools/dev/cargo.sh` (nothing is installed on the host).

## Services

| # | Service | Phase | Legacy | Status | Gate | Notes |
|---|---|---|---|---|---|---|
| 1 | **doc-converter** | 1 | Python | **PARITY_VALIDATED** (isolated env) | **OPEN** — Security & Performance partial | [report](doc-converter-migration.md). 62 old/new scenarios pass (3 pinned differences); original Python suite 15/15; sandbox 18/18; not shadowed, deployed or cut over |
| 2 | **sticky-relay** | 1 | Go | **PARITY_VALIDATED** (isolated env) | not started (shadow/cutover need a human) | [report](sticky-relay-migration.md). 33 service tests; goldens from the **real Go packages** (313 planner pages, 56 event payloads, 33,852 partition placements, 1,560 timestamps, 42 HTTP responses); **old-vs-new on a real Kafka: 26/26 checks (plain) and 9/9 (outage)**; image built; not deployed, no dry-run cycle yet |
| 3 | email-worker | 1 | Python | NOT_STARTED | — | non-DB inventory/scaffolding can proceed; `email_consumed` / `mail_transport` ownership remains open; see [D-02 proposal](OWNER_DECISIONS_REGISTER.md#merged-record-d-02--email-and-notification-data-isolation) |
| 4 | sticky-svc | 1 | Python | **IMPLEMENTATION_IN_PROGRESS** | — | Rust routes, lifecycle consumer, outbox worker, retention CLI, W3C headers, migration `/migrations` fix; Python invalid UUID claim bug fixed. Live API 7/7 and live JWT 11/11 pass. Stabilized Apache Kafka plus real Postgres/Kafka duplicate-dedup and outbox ack suite passes. Workspace 318/318 pass; check/Clippy pass. Event-capture, deterministic rebalance/failure injection, TLS-SASL/crash recovery, observability, shadow and cutover remain open. Python/schema remain rollback paths. See [sticky-svc migration](sticky-svc-migration.md). **2026-11-20, source only:** stuck-consumer gauges, Instrumentator-compatible HTTP metrics (new `bliss-http-metrics`), ack-delivery/UUID-error/timestamp fidelity fixes and outbox log throttling written; **uncompiled**, so the earlier check/Clippy/test evidence does not cover them. |
| 5 | notification-svc | 2 | Go | NOT_STARTED | — | recipient-keyed cross-org behavior and device-token reassignment need owner answers; see [D-02 proposal](OWNER_DECISIONS_REGISTER.md#merged-record-d-02--email-and-notification-data-isolation) |
| 6 | telemetry-svc | 2 | Python | **IMPLEMENTATION_IN_PROGRESS** | — | Added authenticated interval ingestion and settings-read slice, per-user Redis/local rate limit, task attribution and tenant-scoped persistence. Strict Clippy passes; package tests 5/5; isolated PostgreSQL 2/2; isolated Redis rate-limit test 1/1; `bliss-auth` tests 13 passed, 1 live-Redis JWT test ignored; affected task-svc tests 3 passed. Beacon/settings-write, read APIs, Kafka/workers, crypto and live differential remain open. See [telemetry-svc migration](telemetry-svc-migration.md). **2026-11-20, source only:** every legacy HTTP route (settings write, beacon, 3 analytics, 3 timeline) plus the reconciliation engine, the Kafka consumer, sweeper, roller, rollup/prune jobs, meeting sync and org purge, written in `telemetry-svc/src/` with unit and PostgreSQL tests; **never compiled or run**, no differential, no live-broker test; see [report](telemetry-svc-migration.md) **2026-11-23, source only:** HTTP RED metrics (`bliss-http-metrics`, outermost layer) and stuck-consumer gauges (`bliss_kafka::stuck`) wired; desktop sampler, extension ingest-token paths, OpenTelemetry and D-06 limits still open. |
| 7 | integrations-svc | 2 | Python | **IMPLEMENTATION_IN_PROGRESS** | — | OAuth start/callback (state, PKCE, browser-session binding, credential snapshot), Slack/Gmail/Teams provider calls, refresh worker with claim-based race protection, connect/disconnect with provider revocation, internal send with idempotency, outbox publisher, `org.deleted` consumer, retention CLI. **Unit 40/40; real-PostgreSQL/RLS 33/33; live differential vs the real legacy image: 215 steps, 210 identical, 26 accepted differences (D-I1..D-I5), 0 unexpected, Kafka records and every Python-decrypted DB row identical; Kafka/Redis outage and graceful shutdown tested.** **Providers are MOCKED (no real sandbox credentials): real-provider parity NOT demonstrated.** Legacy has no webhook receiver (removed `7add122b`) so no webhook work exists to port. Open: real sandboxes, Docker image build rerun, Prometheus HTTP series, KMS KEK (refused), decisions D-I1..D-I10. See [report](integrations-svc-migration.md) **2026-11-23, source only:** the Prometheus HTTP-series gap is closed in source (`bliss-http-metrics`), the `org.deleted` consumer publishes stuck-consumer gauges, and every service now emits `authz_check_total` (shared `bliss-authz` default observer). A re-read of every legacy route, worker and setting found no further unported workflow (the two unused `*_internal_*` settings are dead in legacy). |
| 8 | task-svc | 2 | Python | **IMPLEMENTATION_IN_PROGRESS** | — | Project/task baseline plus acknowledge/complete/ignore/leave transitions with atomic outbox events and deadline-to-MISSED behavior; Rust package 3/3 and isolated PostgreSQL 2/2 (including FORCE RLS); legacy Python unit 216/216 is not differential evidence; task creation, remaining workflows, Kafka/Redis/crypto integration and live differential parity remain open. See [task-svc migration](task-svc-migration.md). **2026-11-20, source only:** comments, reviews, reassignment, availability, deadline sweeper, schedule list/cancel/reschedule, participants add/withdraw and the internal attribution and delete-by-title routes (plus a messaging-svc client and shared event/validation helpers) written in `task-svc/src/` with unit and PostgreSQL tests, **never compiled or run** (no non-production build host; builds on prod are prohibited), so they do not count toward any status step; see [report](task-svc-migration.md). **Also source only:** Kafka consumer, org purge, outbox worker (shared crate `bliss-outbox-worker`), the five task reads, all project routes and `POST /tasks` for immediate allocation; scheduled/recurring creation held behind D-T1, analytics/export still open **2026-11-23, source only:** HTTP RED metrics and stuck-consumer gauges wired (the 401s of the auth middleware are counted). |
| 9 | messaging-svc | 3 | Go | NOT_STARTED | — | 401 root cause remains unreproduced; source does not implicate crypto; direct Go/Rust crypto interop still required; see [BW2-03 proposal](OWNER_DECISIONS_REGISTER.md#merged-record-bw2-03--messaging-401-investigation-and-crypto-compatibility) |
| 10 | billing-svc | 3 | Python | NOT_STARTED | — | **blocked on D-01** (owner decision); see [recommendation](OWNER_DECISIONS_REGISTER.md#merged-record-d-01--billing-tenant-isolation-and-database-roles) |
| 11 | ws-gateway (+ delivery-svc, outbox-redrive) | 3 | Go | **delivery-svc and outbox-redrive IMPLEMENTATION_IN_PROGRESS** | — | delivery routing/Redis replay and redrive/parked-record tests pass; real Redis replay pass; real Kafka/cross-node push/WebSocket/rebalance/outage remain open **2026-11-20, source only:** body-bound single-use Ed25519 signed internal push (verifier, replay guard, delivery-svc signer, `ws_push_received_total`) and a peer-role bug fix (`gateway-peer` vs Go's `ws-gateway-peer`) written; **uncompiled**; token renewal, presence snapshots, signalling, `/presence`, `/turn-credentials` and most metrics remain unimplemented; see [report](ws-gateway-migration.md) **2026-11-23, source only:** gateway-side peer push (signed, no unsigned fallback), signalling/call relay, the `authz:changed` Redis pub/sub watcher, an ordered per-connection worker for hello/renewal/relay, token renewal, batched presence transitions with grace, broadcast/routed mode, revoke wiring and the missing `ws_*` series written; **never compiled or run, no differential**; production refusal kept |
| 12 | auth-svc | 4 | Python | NOT_STARTED | — | last; JWT `aud` decision, D-04 |
| 13 | region-bridge | — | Go | NOT_STARTED | — | **owner decision required** (migrate vs retire); repository proves opt-in capability, not active production use; see [disposition proposal](region-bridge-migration.md#merged-record-region-bridge--migrate-versus-retire) |
| — | graph-gw | — | Node/TS | RETAINED | — | stays Node/TypeScript unless a new decision is approved |

## Phase 0 shared foundation: 11 foundation crates plus tooling; **Phase 0 service adoption is NOT complete**

| Crate | State | Tests (exact, this session's runs) | Verified against | Evidence · command |
|---|---|---|---|---|
| `bliss-crypto` | **PARITY_VALIDATED** | 58 unit + 6 vector + 5 Python-corpus + 8 Postgres | real deployed Python `Cryptor`, both directions (0 mismatches; 1,746 Rust items verified by Python); exhaustive Unicode agreement for blind indexes | [crypto-interop.txt](evidence/phase0/crypto-interop.txt) · `crates/bliss-crypto/tests/interop/run-interop.sh`, `crates/bliss-db/tests/run-db-tests.sh` |
| `bliss-db` | **INTEGRATION_TESTED** (real Postgres, production RLS policy) | 10 unit + 2 checksum + 7 migration + 13 RLS | all 111 real migrations of 7 Python services with Python-identical ledger checksums; fail-closed RLS, no pool leakage (mutation-checked), no privileged-role bypass | [postgres-suites.txt](evidence/phase0/postgres-suites.txt), re-run 2026-11-18: [postgres-suites-rerun.txt](evidence/phase0/postgres-suites-rerun.txt) · `crates/bliss-db/tests/run-db-tests.sh` |
| `bliss-error` | **PARITY_VALIDATED** | 10 (5 envelope + 5 axum-feature; the default workspace run covers 7) | real sticky-svc FastAPI handlers: 28 envelopes + the status-phrase table | `crates/bliss-error/tests/gen_python_envelopes.py` · `test -p bliss-error --features axum` |
| `bliss-config` | **PARITY_VALIDATED** | 5 unit + 12 matrix | real Go binary under 85 environments; real pydantic-settings 2.7.1: explicit int/float/bool/str cases, **every string up to length 5 over `10_.e+-` (19,607) as int and as float**, 6 production-validator cases | [README](../../../rust-services/crates/bliss-config/README.md) · `test -p bliss-config`; oracles `tests/gen_go_matrix.py`, `tests/gen_pydantic_matrix.py` |
| `bliss-observability` | **PARITY_VALIDATED** (tracing deferred) | 16 unit + 4 golden | real Go 1.26 `log/slog` and real structlog 24.4.0 over 35 cases each, byte for byte; **17,114 doubles** through Python `repr` and Go `json.Marshal`; 26 level names | [README](../../../rust-services/crates/bliss-observability/README.md) · `tests/gen_log_goldens.sh` |
| `bliss-kafka` | **IMPLEMENTED ON `rust-rdkafka`**; legacy producer parity evidence predates the client replacement and must be rerun | unit security/partition/retry/consumer primitives; real-broker suite not rerun in this phase | real legacy binary under 179 `KAFKA_*` environments; real kafka-go Hash over 33,852 placements; D-10 is resolved as a unified producer/consumer implementation | [kafka-broker-tests.txt](evidence/phase0/kafka-broker-tests.txt) · `crates/bliss-kafka/tests/run-broker-tests.sh`. **TLS handshake, consumer rebalance and real-broker rerun remain required** |
| `bliss-internal-auth` | **PARITY_VALIDATED** | 2 unit + 1 parity | real Python `internal_token_matches` **and** real Go `Matches` over 2,324 pairs (they agree with each other and with Rust) | `tests/gen_goldens.sh` |
| `bliss-redis` | **INTEGRATION_TESTED** (real Redis 7) | 6 live | MGET order/Unicode, 1,800-key SCAN, fast refused connect, **frozen server cut off at the 250 ms limit**, reconnect, no URL leak | [redis-live-tests.txt](evidence/phase0/redis-live-tests.txt) · `crates/bliss-redis/tests/run-redis-tests.sh`. `rediss://` vs a real TLS Redis: not run |
| `bliss-authz` | **PARITY_VALIDATED** (real Redis) | 2 unit + 6 (4 run by default, 2 need Redis) | the **real Python `AuthzGuard`** over **5,336 generated cases** incl. metric counters + 5 fail-fast sequences; found and fixed a real bug (`av:0`); 5 mutations caught | [authz-live-tests.txt](evidence/phase0/authz-live-tests.txt) · `crates/bliss-authz/tests/run-live-tests.sh`. Fail-fast policy needs owner confirmation (D-05) |
| `bliss-auth` (JWT verify, JWKS cache, breaker/retry, `verify_bearer`) | **PARITY_VALIDATED** (real Redis) | 6 unit + 6 fetcher + 1 JWKS parity + 1 live replay = 14 | the **real sticky-svc `app.auth.verify_bearer`** (PyJWT 2.13, JwksCache, httpx, guard on real Redis) over **1,238 generated cases**: 234 identical principals, 963 identical refusals, 41 in pinned classes, 0 unexplained, never accepts what Python rejects; the **real `JwksCache`** through 12 scenarios (same results and fetch counts); 10 mutations caught | [auth-live-tests.txt](evidence/phase0/auth-live-tests.txt) · `crates/bliss-auth/tests/run-live-tests.sh`, `tests/gen_goldens.sh`, `tests/gen_jwks_golden.sh`. JWT `aud` decision still open |
| `bliss-outbox` (claim, publish-state, retry, quarantine) | **FOUNDATION IN PROGRESS** | SQLx row/claim primitives, advisory lock, publish-state and retry unit tests | contracts derived from sticky/task/auth/messaging/outbox implementations; no real-Postgres integration suite yet | `crates/bliss-outbox` · requires a real database suite before use by a service |

Tooling: `response-diff` (32 tests), `golden-capture` (15), `parity-runner` (7), `loadgen` — done. `kafka-diff` and `redis-contract-check` **as standalone tools are NOT started**; their job is currently done inside the per-service harness (`sticky-relay/tests/parity/compare_system.py` compares real Kafka records, partitions and request shapes). RLS fail-closed tests, crypto vector tests and golden capture: done (see above).

**Phase 0 exit:** the RLS fail-closed tests, crypto vectors, `rust-rdkafka` foundation and `bliss-outbox` primitives are present. **Not met:** adoption of the consumer/outbox foundations by a real service, the standalone Kafka/Redis checkers, and a GitHub CI run. Phase 0 is therefore not complete.

## Whole-workspace quality gates (2026-11-18, all run locally with the workflow's commands)

| Gate | Result | Command / evidence |
|---|---|---|
| `cargo fmt --all -- --check` | **not clean on rerun**; remaining formatting-only diffs are in the pre-existing `bliss-kafka` implementation; `sticky-svc` and `bliss-outbox` were formatted | |
| `cargo metadata --no-deps --format-version 1` | **PASS**, 18 workspace packages | sticky-svc migration run |
| `cargo check --workspace --locked` | **PASS** | sticky-svc migration run |
| `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings` | **PASS** | sticky-svc migration run |
| `cargo test --workspace --locked` | **316 passed, 0 failed, 21 ignored** (the ignored need a live broker/Redis or PostgreSQL and are run by dedicated scripts where applicable) | sticky-svc migration rerun |
| `cargo test -p bliss-error --features axum` | 10 passed | same file |
| `cargo deny check` | not rerun after `rdkafka`; supply-chain policy entries remain in [owner-decisions](OWNER_DECISIONS_REGISTER.md#merged-record-owner-decisions-the-migration-needs) (D-08, D-09) | `deny.toml` |
| `cargo audit` (via `tools/dev/audit.sh`) | passes; the lock-file-only ignores are re-verified against the build graph on every run | |
| Live suites | Kafka 9/9, Redis 6/6, authz 6/6 (5,336 cases), auth 1/1 (1,238 cases) + 6 fetcher + 1 JWKS-scenario, Postgres 10+7+2+13 | [evidence/phase0/](evidence/phase0/) |
| System parity, sticky-relay | plain 26/26, outage 9/9 | [evidence/sticky-relay/](evidence/sticky-relay/) |
| GitHub Actions | **never executed** (workflow now has `checks`, `doc-converter`, `shared-crates` (+ Kafka/Redis/authz live suites), `sticky-relay` (build both images, system parity plain + outage)) | `.github/workflows/rust-services.yml` |

Honest caveats on "local = CI": the workflow's jobs call the same scripts, but they have not run on GitHub runners (cold caches, Docker Hub pulls of `apache/kafka:3.9.0`, `redis:7-alpine`, `python:3.13-slim`, runner resource limits). The live-suite scripts now pre-build on the default network and run offline on the internal one so a cold cache works; that path is unproven off this machine.

## Owner decisions

See [Owner decisions the migration needs](OWNER_DECISIONS_REGISTER.md#merged-record-owner-decisions-the-migration-needs) for the exact open questions (D-01/D-02 questions 1 to 12, and D-03 to D-09). Summary:

| Decision | State | Blocks |
|---|---|---|
| D-01 billing RLS + rate limiting | **Open.** All 10 `billing-svc` migrations define 0 RLS policies | billing-svc data access and rate limiting |
| D-02 email/notification tenant isolation | **Open.** email-worker 0 policies; **notification-svc 0 policies (now checked: 7 migrations)**, and a test asserts cross-org visibility that an org-keyed policy would contradict | email-worker, notification-svc data access |
| D-03 production KEK backend | Open | deployment config only |
| D-04 audit-role provisioning | Open | nothing in code |
| D-05 authz fail-fast window (Python re-arms, Go does not) | **New, needs confirmation**; Go's default implemented, Python's selectable | every Rust service using `bliss-authz` |
| D-06 rate-limit bucket compatibility with slowapi | **New** | sticky-svc and every limiter |
| D-07 `av` as an integral float | New (follows Python) | auth-svc contract |
| D-08 / D-09 supply-chain policy entries (chrono advisory, BSL-1.0) | **New, made explicit; please confirm** | policy |
| JWT `aud` validation | Open | `bliss-auth` |
| region-bridge migrate vs retire | Open | region-bridge only |

Recommendation packets were prepared on 2026-11-19 for D-01, D-02, BW2-03, and
region-bridge. The owner decisions remain open; the packets do not authorize
production changes or advance any service status.

## Conflicts between the design documents and reality / the brief

* `target_architecture.md` (section "Merged record: Cargo Workspace Design") places the workspace at `rust/` with `apps/` and `crates/`; the brief requires `rust-services/` with services as direct children. **The brief was followed.**
* The ADR default HTTP framework is Axum; doc-converter and sticky-relay use hyper directly (tiny hand-dispatched surfaces, exact framing/header control). Recorded for the ADR owner.
* **ADR-06 is implemented for `bliss-kafka`: the crate now uses `rust-rdkafka` for producers and consumers.** Legacy sticky-relay parity evidence predates this client replacement and must be rerun before the relay status remains `PARITY_VALIDATED`.
* The design docs name a `bliss-kafka-auth`, `bliss-audit`, `bliss-contracts`, `bliss-test-support` crate set; the brief's list has `bliss-crypto`/`bliss-outbox` etc. and no audit/contracts crate. `bliss-kafka` contains the kafkaauth behaviour (no separate `bliss-kafka-auth`). Reconcile before an audit/contracts crate is created.
* The brief's Step 6 orders `bliss-auth`, `-authz`, `-internal-auth`, `-kafka`, `-outbox` after sticky-svc's start, but sticky-svc needs all of them. Each crate was therefore built with its first real consumer or test bed (`bliss-kafka` ← sticky-relay; `bliss-authz`/`-redis`/`-internal-auth` ← sticky-svc's guard) rather than as a placeholder.

## Environment facts

* Toolchain image rustc 1.100.0 / cargo 1.100.0 (Debian trixie). The host has no Rust, Go, psql, redis or cmake; Docker is the only build dependency.
* **The host is the production machine** (`Blisswork-prod`; 29 live `task-board-prod-*` containers, all healthy before and after each heavy step). It rebooted once during this work (cause not established; the killed build was mine). All builds run under `BLISS_RUST_CPUS=4 BLISS_RUST_MEM=6g CARGO_BUILD_JOBS=3`; all parity/integration work ran in labelled (`bliss.rust.parity=1`), `--internal`-network, resource-capped containers; none remain.
* One image pull happened: `apache/kafka:3.9.0` (the tag; the identical digest `sha256:fbc7d7c4…` was already on the host untagged), from Docker Hub. Go modules for the legacy relay oracle were downloaded in a throwaway container and verified against the legacy `go.sum`.

## 2026-11-23 source-only increment (nothing compiled, run or deployed)

None of the following was compiled, unit-tested or executed: this host is production and cargo is not run here. It advances **IMPLEMENTATION** only. No row above moves up the ladder because of it, and any earlier "check/Clippy/tests pass" statement for a service that this increment touched predates the change and no longer describes the current source.

* **Shared observability (all four Rust services that serve HTTP and consume Kafka).** `bliss_http_metrics::instrument(router)` is the OUTERMOST layer in sticky-svc, task-svc, telemetry-svc and integrations-svc, so `http_requests_total{handler,method,status}` also counts the 401/429/413 answered by the auth, rate-limit and body-size middleware (the earlier sticky wiring used `route_layer` and would have missed exactly those). One `bliss_kafka::stuck::StuckTracker` per consumer task spans reconnects (so the `for: 30m` `PythonConsumerStuckOnOneEvent` alert is not reset by a retry loop) and is zeroed only on deliberate shutdown. `bliss-authz` now publishes `authz_check_total{service,result}` by default; before, no Rust service did, so `AuthzFailClosed` and `AuthzDegradedFallback` could never fire. Lockfile entries for all of this were edited by hand and must satisfy `--locked` on the first real build.
* **integrations-svc.** Re-compared every legacy route, worker and setting: no remaining business-workflow gap (only two dead legacy settings, `MESSAGING_INTERNAL_BASE` and `TASK_INTERNAL_BASE`, are unread by the legacy code itself). Remaining items are validation or owner-bound: real-provider parity (needs sandbox credentials), D-I1..D-I10, D-I6/D-03 KMS, D-06 rate-limit buckets, tracing. The observability wiring above was the real open gap.
* **ws-gateway / delivery-svc / outbox-redrive.** See `ws-gateway-migration.md`: the routed-delivery path was rewritten against Go and seven defects in the earlier Rust version were fixed (presence window 30 s vs 120 s, outbox score, clustered key tag, wrong recipient sets, push refusal failing the batch, no parking, redrive differences). A concurrent session ported the gateway-side modules. ws-gateway is **not** complete: renewal, presence transitions, signalling, the revoke consumer, cross-node fan-out inside the gateway and broadcast mode are not ported; it keeps its production refusal.
* **task-svc / telemetry-svc.** Observability wiring only. The remaining gaps listed in their migration documents are unchanged (analytics, export, scheduled/recurring and the schedule worker; desktop sampler, extension ingest token, OpenTelemetry spans).


---

## Merged record: BlissWork Rust Migration Master Tracker

> **Former file:** `docs/migration/rust/BLISSWORK_RUST_MIGRATION_MASTER_TRACKER.md` (last modified 2026-11-25, SHA-256 `2377eab8a4962825…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

> **Superseded for the 2026-11-23 implementation phase by `INVENTORY_16_COMPLETION_MATRIX.md` (the single per-entry tracker) and `MIGRATION_STATUS.md`.** This older tracker is kept for history; its notification-svc 'Go' row and NOT_STARTED rows are stale.


Last updated: 2026-11-20

Classification ladder:
`NOT_STARTED` -> `INVENTORY_COMPLETE` -> `IMPLEMENTATION_IN_PROGRESS` -> `CODE_COMPLETE` ->
`PARITY_VALIDATION_IN_PROGRESS` -> `PARITY_VALIDATED` -> `DEPLOYMENT_PENDING` ->
`SHADOW_VALIDATED` -> `MIGRATED`

`BLOCKED` is an explicit status and may coexist with an inventory or implementation phase.
Shared libraries are not migrated microservices.

### Verified 16-item migration inventory

The repository has 14 legacy service directories. The target list reconciles to 16 by
counting the ws-gateway module's two additional deployable modes/binaries:

| # | Service | Legacy/deployable form | Rust location | Status |
|---|---|---|---|---|
| 1 | auth-svc | Python | not started | NOT_STARTED |
| 2 | billing-svc | Python | not started | BLOCKED |
| 3 | doc-converter | Python | `rust-services/doc-converter` | PARITY_VALIDATED |
| 4 | email-worker | Python | not started | BLOCKED |
| 5 | graph-gw | Node/TypeScript | retained, not migrated | NOT_STARTED |
| 6 | integrations-svc | Python | `rust-services/integrations-svc` | IMPLEMENTATION_IN_PROGRESS |
| 7 | messaging-svc | Go | not started | BLOCKED |
| 8 | notification-svc | Go | not started | BLOCKED |
| 9 | region-bridge | Go/profile overlay | not started | BLOCKED |
| 10 | sticky-relay | Go | `rust-services/sticky-relay` | PARITY_VALIDATED |
| 11 | sticky-svc | Python | `rust-services/sticky-svc` | IMPLEMENTATION_IN_PROGRESS |
| 12 | task-svc | Python | `rust-services/task-svc` | IMPLEMENTATION_IN_PROGRESS |
| 13 | telemetry-svc | Python | `rust-services/telemetry-svc` | IMPLEMENTATION_IN_PROGRESS |
| 14 | ws-gateway | Go | `rust-services/ws-gateway` | IMPLEMENTATION_IN_PROGRESS |
| 15 | delivery-svc | Go entrypoint from ws-gateway image | `rust-services/ws-gateway` | IMPLEMENTATION_IN_PROGRESS |
| 16 | outbox-redrive | Go operator binary from ws-gateway image | `rust-services/ws-gateway` | IMPLEMENTATION_IN_PROGRESS |

The 14 legacy directories are:
`auth-svc`, `billing-svc`, `doc-converter`, `email-worker`, `graph-gw`,
`integrations-svc`, `messaging-svc`, `notification-svc`, `region-bridge`,
`sticky-relay`, `sticky-svc`, `task-svc`, `telemetry-svc`, `ws-gateway`.
The 16th-item reconciliation adds `delivery-svc` and `outbox-redrive` as explicit
binaries/modes of the ws-gateway bounded context, rather than two new source directories.
`graph-gw` is retained Node/TypeScript by current owner posture unless a later decision changes it.

### Programme totals

| Metric | Count |
|---|---:|
| Total inventory items | 16 |
| Rust implementations completed/phase-1 parity validated | 2 |
| Implementations in progress | 7 |
| Inventory complete | 0 |
| Blocked | 5 |
| Not started | 2 |
| Shadow validated | 0 |
| Migrated | 0 |
| Overall migration percentage | 12.5% |

Code completion is not counted as migration completion.

### Recovered dependency-aware sequence

1. Shared foundation and existing Rust services.
2. `email-worker` (currently blocked by D-02; non-DB inventory/scaffolding may proceed).
3. `notification-svc` (D-02; recipient-keyed semantics conflict with org-keyed RLS).
4. `telemetry-svc` (already in progress; independent RLS implementation).
5. `integrations-svc` (independent external integration work).
6. `task-svc` (producer/consumer dependencies; inspect before implementation).
7. `messaging-svc` (reproduce/classify BW2-03; run direct Go/Rust crypto interop).
8. `billing-svc` (blocked by D-01).
9. `ws-gateway` / `delivery-svc` / `outbox-redrive` (same Go module/bounded context; the main Rust connection lifecycle is in progress, with signed push and protocol parity still blocking production readiness).
10. `auth-svc` (JWT/audience D-04/owner decisions; last).
11. `region-bridge` (explicit migrate-or-retire owner decision).
12. `graph-gw` retained.

Sticky-svc outstanding validation is tracked separately and is not a prerequisite
for unrelated service migrations.

#### Decision packets and next eligible target (2026-11-19)

Evidence-backed owner recommendations are recorded in:

- [D-01 billing tenant isolation](OWNER_DECISIONS_REGISTER.md#merged-record-d-01--billing-tenant-isolation-and-database-roles)
- [D-02 email and notification isolation](OWNER_DECISIONS_REGISTER.md#merged-record-d-02--email-and-notification-data-isolation)
- [BW2-03 messaging auth/crypto](OWNER_DECISIONS_REGISTER.md#merged-record-bw2-03--messaging-401-investigation-and-crypto-compatibility)
- [region-bridge disposition](region-bridge-migration.md#merged-record-region-bridge--migrate-versus-retire)

These are proposals, **not owner decisions**. No production policy, schema, traffic,
or deployment was changed. The 16-entry inventory and status counts above are
unchanged.

No service is confirmed both fully unblocked and not already in progress. The
in-progress set remains task-svc, integrations-svc, telemetry-svc, sticky-svc, and
the three ws-gateway binaries/modes. `email-worker` has independent non-DB work but
its end-to-end data model remains owner-gated; billing, notification, messaging,
and region-bridge remain gated by the decisions above. `auth-svc` remains subject
to JWT audience/D-04 decisions, and `graph-gw` remains explicitly retained.
Continue existing workstreams rather than inventing a new target.

### Per-service tracker

| Service | Legacy location | Rust location | Implementation | Parity | Deployment | Dependencies | Outstanding blockers | Next action |
|---|---|---|---|---|---|---|---|---|
| auth-svc | `services/auth-svc` | none | NOT_STARTED | NOT RUN | NOT STARTED | authz, JWT, Redis, Kafka, RLS | JWT audience and D-04 | inventory contracts; defer until later phase |
| billing-svc | `services/billing-svc` | none | BLOCKED | NOT RUN | NOT STARTED | D-01, PostgreSQL, Kafka, Redis, Razorpay | billing RLS/role/rate-limit decisions; see [D-01 proposal](OWNER_DECISIONS_REGISTER.md#merged-record-d-01--billing-tenant-isolation-and-database-roles) | obtain owner answers; no production policy change |
| doc-converter | `services/doc-converter` | `rust-services/doc-converter` | PARITY_VALIDATED | PASS | DEPLOYMENT_PENDING | LibreOffice | shadow/cutover approval | preserve |
| email-worker | `services/email-worker` | none | BLOCKED | NOT RUN | NOT STARTED | D-02, PostgreSQL/emaildb, Kafka, SMTP, Redis, auth-svc, messaging-svc, integrations-svc | `email_consumed` / `mail_transport` have no reliable org attribution; see [D-02 proposal](OWNER_DECISIONS_REGISTER.md#merged-record-d-02--email-and-notification-data-isolation) | owner selects operational-global vs approved schema redesign; non-DB work may proceed |
| graph-gw | `services/graph-gw` | retained | NOT_STARTED | NOT RUN | PRODUCTION RETAINED | downstream REST services | none for migration (retention decision) | do not migrate without a new owner decision |
| integrations-svc | `services/integrations-svc` | `rust-services/integrations-svc` | IMPLEMENTATION_IN_PROGRESS | PARTIAL: unit 40/40, real PostgreSQL/RLS 33/33, Kafka/Redis outage + shutdown | PARTIAL: live differential vs real legacy image, 215 steps, 210 identical, 26 accepted, 0 unexpected (providers mocked) | PostgreSQL/RLS, Kafka, Redis, crypto, auth, external providers (NOT available: real sandboxes) | real-provider parity, Docker image build rerun, Prometheus HTTP series, KMS KEK, no legacy webhook receiver exists (D-I10), decisions D-I1..D-I10 | obtain provider sandbox credentials; confirm D-I decisions; rebuild image; then shadow plan |
| messaging-svc | `services/messaging-svc` | none | BLOCKED | NOT RUN | NOT STARTED | BW2-03 auth root cause, crypto interop, PostgreSQL, Kafka, Redis, media | 401 source is not reproduced; crypto is not evidenced as causal; direct Go/Rust interop not run; see [BW2-03 proposal](OWNER_DECISIONS_REGISTER.md#merged-record-bw2-03--messaging-401-investigation-and-crypto-compatibility) | correlate request diagnostics, deterministic refresh reproduction, and Go/Rust vectors |
| notification-svc | `services/notification-svc` | none | BLOCKED | NOT RUN | NOT STARTED | D-02, PostgreSQL, Kafka, FCM, auth | recipient-keyed cross-org behavior and global device-token reassignment need owner disposition; see [D-02 proposal](OWNER_DECISIONS_REGISTER.md#merged-record-d-02--email-and-notification-data-isolation) | record separate notification decision before DB access model |
| region-bridge | `services/region-bridge` | none | BLOCKED | NOT RUN | NOT STARTED | NATS, Kafka | active production use is unverified; migrate-vs-retire owner decision; see [disposition proposal](region-bridge-migration.md#merged-record-region-bridge--migrate-versus-retire) | owner supplies read-only deployment/peer/traffic evidence, then chooses disposition |
| sticky-relay | `services/sticky-relay` | `rust-services/sticky-relay` | PARITY_VALIDATED | PASS | DEPLOYMENT_PENDING | HTTP, Kafka | sticky-relay evidence predates rdkafka replacement; rerun client parity | preserve until rerun |
| sticky-svc | `services/sticky-svc` | `rust-services/sticky-svc` | IMPLEMENTATION_IN_PROGRESS | PARTIAL | NOT STARTED | PostgreSQL/RLS, Redis, Kafka, outbox | rebalance, seek, DLQ, crash, shadow, cutover | remain tracked separately; do not block other implementations |
| task-svc | `services/task-svc` | `rust-services/task-svc` | IMPLEMENTATION_IN_PROGRESS | PARTIAL | NOT STARTED | PostgreSQL/RLS, Kafka, crypto, auth | task creation and remaining workflows; Kafka/outbox, crypto, Redis, and live differential validation | continue business routes, then differential and dependency integration |
| telemetry-svc | `services/telemetry-svc` | `rust-services/telemetry-svc` | IMPLEMENTATION_IN_PROGRESS | PARTIAL (isolated PostgreSQL 2/2; no differential) | NOT STARTED | PostgreSQL/RLS, Kafka, Redis, crypto, auth, integrations, task-svc | beacon/settings-write, member/timeline/session/analytics/export routes, Kafka consumer, sweeper/rollup/reconciliation/prune/purge, crypto and live differential | continue remaining business routes, then consumer and workers; retain Python rollback path |
| ws-gateway | `services/ws-gateway` | `rust-services/ws-gateway` | IMPLEMENTATION_IN_PROGRESS | PARTIAL | NON-PRODUCTION OVERLAY | Redis, auth/JWKS, delivery-svc, outbox, signed push | auth renewal/expiry, membership presence, REST routes, signaling/acks, push signing and differential tests | implement signed push/replay protection and omitted Go protocols; then run valid-token WebSocket and differential suites |
| delivery-svc | ws-gateway routed entrypoint | `rust-services/ws-gateway` | IMPLEMENTATION_IN_PROGRESS | PARTIAL | NON-PRODUCTION OVERLAY | Redis, Kafka, gateway `/internal/push` | real rebalance/manual-commit/outage tests; multi-node parity | validate with throwaway Kafka+Redis and Go differential harness |
| outbox-redrive | ws-gateway operator binary | `rust-services/ws-gateway` | IMPLEMENTATION_IN_PROGRESS | PARTIAL | NON-PRODUCTION OPERATOR OVERLAY | Redis, Kafka parked topic | real Kafka/Redis crash recovery and replay-order tests | exercise redrive against isolated Kafka+Redis |

#### Main ws-gateway implementation evidence (current increment)

- Added the main Rust WebSocket binary with Go-compatible Origin allowlisting,
  shared JWT/AuthzGuard verification, bounded local connection queues and caps,
  ping/pong, Redis presence/node registration, `hello` replay, routed push and
  health/readiness/Prometheus endpoints.
- Implemented local queue fan-out for delivery-service recipient pushes and
  peer push batches. This is not a completion claim: JWT renewal/authorization
  refresh, multi-membership and org presence snapshots, signaling and ACK
  forwarding, compact replay hydration, signed push JWT verification, and
  differential evidence remain open.
- Push batches are fully shape-validated before any local delivery, preventing
  partial side effects when a later item is invalid. Origin/auth rejection
  responses preserve the legacy plain-text status bodies.
- Current delivery semantics are best-effort live queue acceptance plus
  capped reconnect replay; no exactly-once claim.
- Files changed in this increment: `rust-services/ws-gateway/src/bin/ws-gateway.rs`,
  `src/gateway.rs`, `tests/redis.rs`, `Cargo.toml`, `Cargo.lock`,
  `rust-services/crates/bliss-redis/src/lib.rs`, the package Dockerfile and
  non-production Compose overlay, and `docs/migration/rust/ws-gateway-migration.md`.
- Validation executed: `cargo check -p ws-gateway --locked` PASS;
  `cargo test -p ws-gateway -p bliss-redis --locked` PASS (9 library and 5
  binary gateway tests, including a signed valid-JWT upgrade and ping/pong);
  strict package Clippy PASS; changed-file rustfmt PASS; isolated real-Redis
  gateway integration PASS (1/1); Compose validation PASS; three-binary Docker
  build and non-production container smoke test PASS. Smoke checks covered
  health/readiness, Redis node registration, rejected Origin and missing-token
  behavior. Kafka/rebalance, multi-node/load/failure and live Go/Rust
  differential tests remain unexecuted; full workspace test/Clippy gates also
  remain unexecuted.
- Production impact: none. Go binaries and production definitions remain the
  rollback path; Rust traffic switching is not approved.

#### task-svc implementation evidence (current increment)

- Added the four legacy assignee lifecycle routes: acknowledge, complete,
  ignore, and leave. Updates are tenant-scoped compare-and-set operations;
  repeated target-state requests are idempotent and do not duplicate events,
  invalid transitions return conflicts, and missed deadlines transition open
  assignments to `MISSED`.
- Lifecycle state changes and `task.events.v1` outbox records are written in
  the same PostgreSQL transaction. Deadline handling marks assignments missed,
  records `task.missed`, and marks the task swept. This validates atomic
  persistence only; Kafka publishing guarantees remain unverified.
- Files changed in this increment: `rust-services/task-svc/src/app.rs`,
  `rust-services/task-svc/tests/postgres.rs`,
  `docs/migration/rust/task-svc-migration.md`,
  `docs/migration/rust/MIGRATION_STATUS.md`, and this tracker.
- Validation executed: `cargo test -p task-svc --locked` PASS (3 unit tests;
  the two DB tests are intentionally ignored by the normal runner);
  `task-svc/tests/run-postgres-tests.sh` PASS (2/2 against isolated PostgreSQL,
  including FORCE RLS and lifecycle/outbox/deadline coverage);
  strict task-svc Clippy and package-scoped rustfmt PASS. A workspace-wide
  rustfmt check reports existing formatting differences in unrelated Kafka and
  ws-gateway files; they were not modified by this increment.
- Remaining gaps: task creation and other business routes/workflows, complete
  crypto-column interoperability, Kafka producer/consumer and manual-offset
  behavior, Redis authorization/rate-limit integration, and live Python/Rust
  differential testing. No parity completion is claimed. No production impact.

#### telemetry-svc implementation evidence (current increment)

- Added authenticated `POST /telemetry/intervals` and `GET /telemetry/settings`.
  Interval ingestion validates legacy batch/time/state rules, calls task-svc
  for attribution, downgrades unverified task attribution, registers devices,
  enforces daily and device limits, deduplicates by deterministic tenant/user/
  device-scoped identity, and persists within tenant-scoped PostgreSQL
  transactions. The intervals route uses the legacy 60/minute per-user budget,
  backed by Redis when configured with logged fail-open behavior and a
  per-process fallback.
- The shared JWT `Principal` now carries the verified optional `sid` claim.
  Interval records preserve the legacy unlinked-session behavior.
- Files changed: telemetry API, interval handler, config, main/lib and package
  dependencies; PostgreSQL integration test and isolated runner; shared
  PostgreSQL and Redis integration runners; shared `bliss-auth` principal and
  auth parity fixture; task-svc test principal fixture; telemetry migration
  report and both programme trackers.
- Validation: telemetry strict Clippy PASS; package tests 5/5; isolated real
  PostgreSQL integration 2/2 (including tenant RLS, deduplication, task
  attribution, quota and device caps); isolated real Redis rate-limit test 1/1
  (cross-instance shared bucket and per-user isolation); `bliss-auth` tests 13
  passed, 1 live-Redis parity case ignored. The live-Redis auth parity runner,
  Kafka, API differential, crypto and workspace gates were not run.
- Shared-principal regression: `cargo test -p task-svc --locked` PASS (3 tests;
  2 isolated PostgreSQL tests ignored by its default runner).
- Remaining workflows: beacon and settings-write; member/timeline/sessions,
  summary/export; five-topic Kafka consumer with manual commits, dedup/retry
  and org purge; sweeper, meeting sync, rollup/reconciliation and retention;
  at-rest crypto compatibility; Redis authorization/rate-limit integration
  tests; Python/Rust differential validation. Status remains
  `IMPLEMENTATION_IN_PROGRESS`; no production impact or cutover readiness is
  claimed.

### Shared Rust foundation

Usable now:
`bliss-crypto`, `bliss-db`, `bliss-error`, `bliss-config`, `bliss-observability`,
`bliss-kafka`, `bliss-internal-auth`, `bliss-redis`, `bliss-authz`, `bliss-auth`,
`bliss-outbox`.

Workspace check/test/Clippy evidence is recorded in the sticky-svc migration report.
The shared foundation has adoption gaps but is not to be rebuilt for a completed
service. Shared changes require backward compatibility and one implementation per
cross-service need.

### Exact remaining email-worker blocker

D-02 questions 8-12 remain open. The email database has no RLS policy in the
repository, and `email_consumed` / `mail_transport` have no tenant identity model
in their current schema. The proposal recommends treating these as narrowly
granted worker-only operational tables unless the owner approves a redesign with
trusted org attribution; it does not assign historical rows to an org.

No production cutover or DB migration is proposed. Email-worker can proceed only
for inventory, contract capture and non-DB scaffolding until D-02 is resolved;
the exact unblock is an explicit owner answer to D-02 question 9 and cutover posture.


---

## Merged record: Migration completion report — implementation phase (2026-11-23)

> **Former file:** `docs/migration/rust/MIGRATION_COMPLETION_REPORT.md` (last modified 2026-11-26, SHA-256 `14dc5a1b9c85399f…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

> **Historical snapshot (documentation note, 2026-11-26).** Later work supersedes parts of this report: the writable working copy named below (`/home/blisswork/work/rust-migration-wc`) no longer exists and its source was brought into this repository; the compile/unit gate and remediation of 2026-11-25 are recorded in `evidence/2026-11-25-remediation/FINAL_REMEDIATION_REPORT.md` (read that for the current validation level), and the six services deployed as Rust by default are listed in `docs/deployment/rust-first.md`. Statements below that nothing was compiled or run describe the state on 2026-11-23 only.

**Programme status: BLOCKED. Not complete.** (Open owner decisions remain; nothing written in this phase has been compiled, tested or run.)

Scope of this report: the "complete all 16 inventory entries" directive, executed source-only in the writable working copy `/home/blisswork/work/rust-migration-wc` against the immutable snapshot `/home/blisswork/handoff/blisswork-rust-handoff-20261123T053325Z/`. Production host constraints held throughout: no Cargo, no compilation, no tests, no Docker, no service/DB/Redis/Kafka access, no deploy, no commit/push; the snapshot and the production repo tree were not modified.

### 1. Result in one table

| Class | Entries |
|---|---|
| **Implemented** (source written, UNVALIDATED) | 1 auth-svc, 2 billing-svc, 4 email-worker, 6 integrations-svc, 7 messaging-svc, 8 notification-svc, 11 sticky-svc, 12 task-svc, 13 telemetry-svc, 14 ws-gateway, 15 delivery-svc, 16 outbox-redrive |
| **Source complete, pending review** (no behavioural gap found; rerun verification) | 3 doc-converter, 10 sticky-relay |
| **Retained** (non-Rust) | 5 graph-gw (RETAINED_NON_RUST_APPROVED; no signed approval record was located — Q-GRAPHGW) |
| **Retired** | none |
| **Blocked** | 9 region-bridge (BLOCKED_BY_OWNER_DECISION: migrate or retire) |
| **Unvalidated** | everything written this phase: 259 new files and 67 changed files, 69,347 Rust lines in new files (`UNVALIDATED_SOURCE_CHANGES.md`) |

"Implemented" is a statement about source, never about behaviour: no compile, lint, unit, integration, differential or CI evidence exists for this phase's code. Entries 3 and 10 keep their older isolated-environment evidence, which was not re-run.

Entries are not uniformly "fully ported": each carries explicit exceptions that the matrix lists — notably auth-svc `GET /auth/captcha` (needs a raster/font crate), email-worker SMTP sending (needs `lettre`), messaging-svc recurring meetings/series edit (501 on D-T1) and recordings/S3 media (refused at boot), task-svc recurrence deadline rules (501 on D-T1), integrations-svc `/docs`+OTel+KMS provider, and OpenTelemetry in every service.

### 2. What was done

* **Process:** one shared agent brief, a master per-entry tracker (`INVENTORY_16_COMPLETION_MATRIX.md`), an owner-decisions register with a decision record and recommendation for each open decision (`OWNER_DECISIONS_REGISTER.md`, `decisions/D-I-integrations.md`), nine implementation/audit agents plus lead-side work on ws-gateway, shared crates and integration. A usage-limit interruption stopped all agents once; they were resumed from their saved work. Each agent's report was treated as a claim, spot-checked where cheap (partitioner usage and murmur2 vectors, lock coverage, module trees), and reported without upgrading it.
* **New services written from nothing:** auth-svc (~16,800 lines, all route families incl. admin read models), billing-svc (24 routes + money state machines), email-worker, notification-svc (11 routes + consumer + FCM), messaging-svc (the largest Go service: DMs, channels, threads, inbox, mail, attachments/media, previews, forwards, calls and sweepers; ~26,000 lines, five binaries).
* **Existing services re-audited against legacy and extended:** task-svc (analytics, export, scheduled/recurring creation and worker, middleware stack, double-verification bug), telemetry-svc (whole HTTP envelope, startup bug that would have refused to start, pydantic-shaped validation, limits), sticky-svc (invalid `traceparent` bug, HTTP parity set, size summaries, consumer edge cases), integrations-svc (ignored config, missing pool gauges, structlog logs, D-I records), ws-gateway (replay-read failure, `normalizeAddr`, middleware, health/ready, Redis TLS), delivery-svc and outbox-redrive (independent audit: 27 findings, 20 fixed — including a redrive that would have written empty outbox entries and a consumer that never reconnected).
* **Read-only audits:** doc-converter and sticky-relay (no behavioural code gap), region-bridge (deployment evidence + disposition), graph-gw (retention record).
* **Cross-service finding with a shared fix:** the shared Kafka producer hard-coded kafka-go's FNV partitioner while every Python legacy producer uses aiokafka's murmur2 (≈8.6 % key agreement at 12 partitions) — a rollout/rollback would break per-key ordering. Fixed in source with a selectable partitioner and wired per producer; must be verified against a real broker (`CROSS_SERVICE_CONTRACT_AUDIT.md` 2.1).
* **Workspace integration:** 5 new members registered (29 total); 5 `Cargo.lock` entries and 2 dependency-list edits hand-written; a static script verified that every dependency of every member exists in the lock and each member's lock entry equals its manifest (0 problems). Cargo has never read the result.

### 3. Open owner decisions (why the programme is BLOCKED)

D-01 (billing isolation), D-02a/D-02b (email/notification isolation), BW2-03 (messaging auth/crypto), D-06 (slowapi bucket compatibility), D-T1 (time zones; blocks recurring creation in task-svc and recurring meetings/series edit in messaging-svc), D-C1 (chrono), D-I1..D-I10 (integrations), the region-bridge disposition, plus D-03/04/05/07/08/09 and the JWT `aud` policy, and the 13 new questions Q-* raised by implementation. None was decided or silently implemented: each service reproduces legacy behaviour behind a named boundary and records the exact blocked functionality (`REMAINING_IMPLEMENTATION_GAPS.md` section A). Recommendations are in the register (D-01 B; D-02 email worker-only global state / notification preserve cross-org; BW2-03 port unchanged and correlate 401s; D-06 C for task-svc per-route budgets + A elsewhere; D-T1 A with a zoneinfo differential; D-C1 A now / B with D-T1; region-bridge verify first).

### 4. What this report does NOT claim
* That anything compiles. Roughly 69,000 lines of new Rust (plus edits to existing files) have never been seen by rustc; compile errors in the hundreds are the expected outcome of the first build. The `Cargo.lock` has never been verified by Cargo, and new crates (OpenTelemetry set, `lettre`, raster/font, `deunicode`, S3, LiveKit egress, time-zone crate, NATS) cannot be added by hand-editing.
* That any behaviour matches the legacy services. Many contracts are "intended to match legacy `file:line`" and some are explicit approximations (pydantic text for JSON-syntax/datetime/UUID errors, `EmailStr` text, rate-limit buckets, slugs, MIME table).
* That the working copy is merged anywhere. It has not been transferred, reconciled with the production repo's uncommitted changes, committed or pushed.
* Parity/CI/deployment of anything.

### 5. Where to look next
`NEXT_VALIDATION_PLAN.md` (dev-host gates in order: transfer + lock regeneration → compile → unit → supply chain → integration → differential parity per service and cross-service → failure/security → observability → packaging), `REMAINING_IMPLEMENTATION_GAPS.md`, `CROSS_SERVICE_CONTRACT_AUDIT.md`, `UNVALIDATED_SOURCE_CHANGES.md`, `INVENTORY_16_COMPLETION_MATRIX.md`, `OWNER_DECISIONS_REGISTER.md`. Per-service detail: `<svc>-migration.md`, per-service `REQUESTS.md`, `delivery-svc-audit.md`, `doc-converter-sticky-relay-gap-audit.md`, `graph-gw-retained-disposition.md`, `region-bridge-migration.md`.

Implementation first. Consolidated validation second. Production deployment last, with separate explicit authorization — none of the second or third has started.


---

## Merged record: Remaining implementation gaps

> **Former file:** `docs/migration/rust/REMAINING_IMPLEMENTATION_GAPS.md` (last modified 2026-11-25, SHA-256 `e821983655fb85f8…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Source-level gaps only (validation work is in `NEXT_VALIDATION_PLAN.md`). "Blocked" = needs an owner decision, a new crate that cannot be hand-added to `Cargo.lock`, or a legacy artefact that does not exist. Everything else listed is plain unwritten work.

### A. Blocked by an open owner decision (see `OWNER_DECISIONS_REGISTER.md`)
| Entry | Gap | Decision |
|---|---|---|
| 2 billing-svc | DB-enforced tenant isolation (RLS, `org_id` on `credit_purchase_attempts`/`outbox`, system-scope policy, role split), billing rate limiting, signed internal assertion | D-01 |
| 4 email-worker | org attribution / RLS / retention for `email_consumed` and `mail_transport`; org-deletion behaviour | D-02a |
| 8 notification-svc | RLS; cross-org visibility; device-token reassignment; org-keyed notifications | D-02b |
| 7 messaging-svc (and desktop refresh) | any change to the token / refresh / crypto contract; messaging cutover sign-off; Go↔Rust↔Python crypto corpus | BW2-03 |
| 12 task-svc | `resolve_deadline` for RELATIVE+DAYS and FIXED_TIME; `recurrence.deadline` on create (501) | D-T1 |
| 13 telemetry-svc, 12 task-svc | non-UTC `ROLLUP_TIMEZONE` | D-T1 / D-C1 |
| 1, 6, 8, 11, 12, 13 | slowapi bucket compatibility, `X-RateLimit-*` headers, export fail-closed, per-route budgets | D-06 |
| 6 integrations-svc | the Rust default of each of D-I1..D-I10 (D-I6 KMS KEK is a hard startup refusal) | D-I1..D-I10, D-03 |
| 9 region-bridge | everything | region-bridge decision |
| supply chain | final `deny.toml` / `audit.sh` policy | D-08, D-09, D-C1 |
| all verifiers | JWT `aud` policy | open |

### B. Blocked by a missing crate (needs a dev host to regenerate/verify `Cargo.lock`)
| Crate / capability | Needed by | Effect today |
|---|---|---|
| `lettre` (SMTP/MIME) | email-worker | **RESOLVED 2026-11-25** (approved, added, compiled, loopback-tested; real TLS handshakes still to be exercised) |
| raster/font renderer | auth-svc `GET /auth/captcha` | **RESOLVED 2026-11-25** (route + renderer implemented, unit-tested; legibility/Redis validation pending) |
| `deunicode` (transliteration) | auth-svc org slugs | slugs ASCII-only |
| OpenTelemetry set (`opentelemetry`, `-sdk`, `-otlp`, `tracing-opentelemetry`) | every service | spans/OTLP export not ported; only `traceparent` propagation when `OTEL_EXPORTER_OTLP_ENDPOINT` is set |
| S3 client, LiveKit egress | messaging-svc | `MEDIA_BACKEND=s3`, `RECORDINGS_ENABLED` refused at boot |
| time-zone crate | task-svc / telemetry-svc | D-T1 |
| NATS JetStream client | region-bridge (if migrated) | n/a |
| Redis Cluster client (`bliss-redis`) | ws-gateway, delivery-svc, outbox-redrive | multi-node `REDIS_URL` refused at startup |

### C. Shared-crate requests not yet applied (all recorded in the services' `REQUESTS.md`)
* Applied this phase: `bliss-kafka` selectable partitioner (`Partitioner::{KafkaGoHash,Murmur2}`), `bliss-outbox-worker::KafkaPublisher::partitioner`, `bliss-redis::TlsOptions`/`open_with_tls`.
* Not applied: `bliss-http-metrics` request/response size summaries (service-local stopgaps in sticky-svc/integrations-svc); `bliss-observability` structlog layer (copied in two services); `bliss-kafka` consumer overrides (`max.poll.interval.ms`) and per-message producer result and consumer-lag query; `bliss-redis` publish/set-if-newer script/pipelines/INCR/EXPIRE/TTL/hash/EVAL/ZCOUNT/error kind (auth-svc has `redisx.rs`, email-worker uses `ZRANGEBYSCORE` as a stopgap); `bliss-outbox-worker` `Publish` receiving the row id (auth-svc has its own poller) and `OutboxTx::insert` able to write `org_id` (notification-svc writes its own SQL); `bliss-db` `Tx::rescope`, a session-lock connection, an unscoped/read-only multi-database pool, no-tenant scope; `bliss-crypto` Go-compatible advisory-lock hash option (`hashtextextended` vs `hashtext`); `bliss-stuck` periodic refresh; a shared HTTP-envelope/rate-limit crate (each service has its own limiter); merge telemetry/task validation modules.

### D. Unwritten source, per entry
* **1 auth-svc:** captcha image: implemented 2026-11-25, validation pending.
* **2 billing-svc:** none beyond D-01.
* **4 email-worker:** SMTP (crate); template byte goldens.
* **5, 3, 10:** none.
* **6 integrations-svc:** `/docs`, `/redoc`, `/openapi.json`.
* **7 messaging-svc:** see the messaging section of `INVENTORY_16_COMPLETION_MATRIX.md`.
* **11 sticky-svc:** `/docs/oauth2-redirect`.
* **12 task-svc:** deadline rules (D-T1).
* **13 telemetry-svc:** nothing in the legacy tree to port for the desktop sampler / ingest tokens (absent); org purge gap is legacy.
* **14 ws-gateway:** HTTP server timeouts, panic recoverer (cluster/OTel above).
* **15/16:** audit findings 19 (consumer eviction), 20 (refusal rule), 23 (in-flight gauge climb), accepted JSON-case differences.

### E. Legacy flaws deliberately preserved and flagged
Email DLQ deny-list leaks invitee email; non-UUID email `eventId` wedges a partition; swallowed email DLQ failure advances the offset; telemetry org purge omits three tables; billing FX/Razorpay failures escape as 500 and `POST /donations` returns 500 when the gateway is disabled; billing internal routes return 422 before 401; messaging bad `GET /inbox` cursor is 500.

### F. Production-host/repo reconciliation (not done)
The working copy is separate from `/home/blisswork/projects/Bliss-Work`; none of this phase's changes have been merged, committed or pushed. Transfer to the dev host and reconciliation with the production tree (which has uncommitted changes to `docker-compose.prod.yml`, `prune-event-tables.sh` and sticky-svc `auth.py`) needs explicit authorization.


---

## Merged record: Next validation plan (consolidated, dev host only)

> **Former file:** `docs/migration/rust/NEXT_VALIDATION_PLAN.md` (last modified 2026-11-25, SHA-256 `de4a4632a230a898…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Nothing in this plan has been run. It starts only when (a) the isolated development host is confirmed, (b) the working copy has been transferred and reconciled with the production tree, and (c) the user authorizes validation explicitly. Production deployment is a separate, later authorization. Never run any of this on Blisswork-prod.

### 0. Preconditions
1. Transfer the working copy (not the frozen snapshot) to the dev host; reconcile with the repo's uncommitted production-side changes (`docker-compose.prod.yml`, `scripts/prune-event-tables.sh`, sticky-svc `auth.py`). Decide which legacy `auth.py` sticky-svc must match.
2. Owner answers (or recorded signed deferrals) for the decisions that gate validation scope: D-01, D-02a/b, BW2-03, D-06, D-T1, D-C1, D-I1..D-I10, region-bridge. Validation can start without them, but each service's result is then valid only for the legacy-reproducing default.
3. Regenerate `Cargo.lock` with the pinned toolchain (`cargo generate-lockfile` / `cargo metadata --locked` will fail first on the hand-edited lock — expected). Review the diff against the hand-edited version: 401 packages, 29 workspace members, new entries for auth-svc, billing-svc, email-worker, notification-svc, messaging-svc, and dependency-list edits for sticky-svc and integrations-svc. Confirm the `redis` feature `tls-rustls-insecure` (added to `bliss-redis`) exists in redis 1.8.2 and pulls no new package.

### 1. Compile gate (fix-forward loop, per crate in dependency order)
`cargo check --workspace --locked` → `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings` → `cargo fmt --all -- --check`. Expect many errors: roughly 69,000 new lines of Rust (plus edits to ~67 existing files) were never seen by rustc. First suspects named by the authors: `RDKafkaErrorCode::from(code)` (delivery.rs), `serialize_with` on `Arc<RawValue>` (pushclient.rs), borrow shapes in `route_consumer.rs::run_connected`, axum 0.8 layer/extractor typing and `Router::layer` + `MatchedPath` on the fallback, matchit routing of `/tasks/analytics/overview` vs `/tasks/{task_id}/…`, `bliss_redis::Redis::open_with_tls`/`build_with_tls`, the script-assisted refactor of `auth-svc/src/routes/admin.rs`, sqlx without `chrono`/`json` features (bliss-outbox claim/insert), `bliss-db` call signatures.

### 2. Unit tests
`cargo test --workspace --locked`. New unit tests exist inline (murmur2 vectors, normalize_addr, pyjson, TOTP, media signer, pydantic validators, middleware ordering helpers…). Record any test whose expectation turns out wrong separately from code defects.

### 3. Supply-chain gate
`audit.sh` / `cargo deny` with D-08/D-09 policy; re-check chrono advisory status after the rdkafka switch; confirm BSL-1.0 allow-list.

### 4. Real-dependency integration (throwaway Postgres, Redis, Kafka; no shared state)
Per service: `tests/run-postgres-tests.sh` (all `#[ignore]` PostgreSQL tests were written, none run), Redis live suites, broker suites (`crates/bliss-kafka/tests/run-broker-tests.sh` rerun on the rdkafka client; TLS/SASL handshake; rebalance; offset commit/seek-back; stuck-gauge behaviour). Migrations: all legacy migration sets apply through `bliss_db::migrate` with legacy lock keys and identical ledger checksums. Role check: connect as each service's intended non-superuser NOBYPASSRLS role (billing/email/notification/messaging roles are unconfirmed).

### 5. Differential parity against the REAL legacy images (per service, old vs new, same inputs)
Order by risk: **auth-svc** (token/JWKS, refresh rotation/reuse detection, authz publish; every `/auth/*`, `/internal/*`, `/admin/v1/*` JSON shape, plus 422 shapes), **messaging-svc** (+ BW2-03 crypto corpus Go↔Rust↔Python both directions; `org_keys` first-key concurrency with a mixed fleet; signed media tokens and multipart uploads against real Go tokens/uploads; `GET /inbox/peers` keys vs graph-gw), **billing-svc** (money paths with mock Razorpay and FX; webhook replay; renewal machine; decimal edge cases; byte-identical idempotency keys `purchase:{id}` and `membership_renewal:{org}:{user}:{period_start}`), **task-svc** (schedule worker, analytics, export, recurrence), **telemetry-svc**, **notification-svc** (pagination cursors, JSON escaping, UUIDv5 dedup ids vs Go vectors, consumer event matrix), **email-worker** (Jinja template goldens; Mailpit + fake services; real-broker rebalance and reaper), **integrations-svc** (rerun the 215-step differential; then real provider sandboxes), **sticky-svc**, **ws-gateway/delivery-svc/outbox-redrive** (cross-node push, multi-node delivery, outbox byte equality vs Go, redrive runbook with `-apply`, Redis outage > 5 min for consumer eviction), sticky-relay (rerun parity on the current Kafka client; ACL `IDEMPOTENT_WRITE`), doc-converter (zip acceptance corpus).

Cross-service differential that must not be skipped:
* **Partitioner:** for every producer, publish keyed records with the real legacy producer and the Rust producer into the same N-partition topic and compare partition per key (task, auth, billing, sticky, integrations, email DLQ = murmur2; sticky-relay, notification, messaging, delivery park = FNV). Use realistic partition counts (≥12) and many UUID keys.
* **Rate limiting:** measure effective limits during a mixed rollout (D-06 option A) and, if B is chosen, read real slowapi keys from a disposable Redis with the legacy image before pinning.
* **Authz propagation:** auth-svc publish → every Rust verifier (including the 503 `AUTHZ_PROPAGATION_PENDING` path, pub/sub watcher in ws-gateway, org suspension).
* **Redis namespace agreement:** gateway vs delivery-svc key names and the 120 s / 70 s presence windows.

### 6. Failure and security tests
Broker/Redis/Postgres outage and recovery per service; graceful shutdown; poison messages and DLQ; outbox quarantine (1 MiB / 600 attempts); RLS fail-closed and no pool leakage (where policies exist); fuzz/pydantic-error-shape corpora; secret redaction (auth outbox, email DLQ); signed internal push replay; media signed-URL tampering; CSRF origin guard; MFA replay; admin CSV formula injection.

### 7. Observability
Scrape each service and diff the series names/labels/buckets with the legacy (`http_requests_total`, `authz_check_total`, `kafka_consumer_*`, `db_pool_*`, `ws_*`, `outbox_*`, size summaries); run the Prometheus rule tests in `infra/observability/tests` against Rust output; confirm structlog/slog JSON line shape; confirm `traceparent` only with `OTEL_EXPORTER_OTLP_ENDPOINT`.

### 8. Packaging
Build every Dockerfile (new: auth, billing, email-worker, notification, messaging; changed: ws-gateway family) on the dev host only; check non-root user, read-only fs, healthcheck subcommands, image sizes; `.github/workflows/rust-services.yml` first real GitHub run (still never executed).

### 9. After validation (separate authorization each)
Shadow/dual-run, traffic switch per service with rollback to the legacy image, legacy removal. Region-bridge follows its own disposition. None of this is part of the current phase.

### Exit criteria for moving any entry past SOURCE_IMPLEMENTED_UNVALIDATED
Compiles under `-D warnings`; its unit + integration tests pass; differential against the legacy image shows zero unexplained differences and every accepted difference is written down and owner-approved; its open decisions are answered or explicitly deferred in writing.


---

## Merged record: Unvalidated source changes

> **Former file:** `docs/migration/rust/UNVALIDATED_SOURCE_CHANGES.md` (last modified 2026-11-25, SHA-256 `ec441596b2dae5be…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

STATUS: every file below was written or edited on 2026-11-23 in the working copy `/home/blisswork/work/rust-migration-wc` WITHOUT a compiler, linter, test run, Docker build or running dependency. None of it is in the production repository tree; none is committed or pushed. The frozen baseline is `/home/blisswork/handoff/blisswork-rust-handoff-20261123T053325Z/` (unmodified; comparison is by `SHA256SUMS.txt`).

Only static sanity checks were possible and were run: (1) every one of the 467 `.rs` files in the workspace has balanced `()[]{}` once comments, strings and char literals are skipped (so no file was left truncated by the interrupted agent runs); (2) every crate's `mod` declarations resolve to files and no source file is orphaned (the one exception, `crates/bliss-http-metrics/src/size.rs`, is pre-existing and documented as not wired); (3) a static lock check (script kept outside the repo): every dependency name of every workspace member exists in `Cargo.lock` (0 problems) and each member's `[[package]]` dependency list equals the one derived from its `Cargo.toml`. These checks prove nothing about types, borrows, trait bounds, feature flags or behaviour.

### Totals
259 new files and 67 changed files against the snapshot (69,347 Rust lines in new files). Workspace: 29 members, `Cargo.lock` 401 packages (396 before; +5 hand-written entries for auth-svc, billing-svc, email-worker, notification-svc, messaging-svc; dependency-list edits for sticky-svc, integrations-svc). The lock has never been verified by Cargo; the dev host must regenerate and diff it.

| Area | New files | Changed files | Rust lines in new files | Rust lines in changed files (whole file) |
|---|---|---|---|---|
| auth-svc | 55 | 2 | 16769 | 68 |
| billing-svc | 45 | 2 | 7756 | 241 |
| crates/bliss-kafka | 0 | 2 | 0 | 363 |
| crates/bliss-outbox-worker | 0 | 1 | 0 | 338 |
| crates/bliss-redis | 0 | 2 | 0 | 811 |
| docs | 15 | 5 | 0 | 0 |
| email-worker | 31 | 0 | 6466 | 0 |
| integrations-svc | 4 | 8 | 340 | 2966 |
| messaging-svc | 66 | 0 | 26154 | 0 |
| notification-svc | 22 | 0 | 5007 | 0 |
| rust-services (workspace root) | 0 | 2 | 0 | 0 |
| sticky-svc | 5 | 8 | 707 | 2529 |
| task-svc | 10 | 11 | 4458 | 5585 |
| telemetry-svc | 5 | 10 | 1690 | 4985 |
| ws-gateway | 1 | 14 | 0 | 6457 |

### Highest compile-risk items (named by the authors)
`delivery.rs` `RDKafkaErrorCode::from(code)`; `pushclient.rs` `serialize_with` on `Arc<RawValue>`; `route_consumer.rs::run_connected` borrow shapes; `bliss-redis` `Redis::open_with_tls` / `redis::Client::build_with_tls` / `TlsCertificates` and the `tls-rustls-insecure` feature (API recalled from memory); `bliss-kafka` `Partitioner` / murmur2 (new; vectors verified in an independent Python port, Rust never compiled); axum 0.8 layer/extractor typing and `Router::layer` + `MatchedPath` on fallbacks; matchit overlap `/tasks/analytics/overview` vs `/tasks/{task_id}/...`; `auth-svc/src/routes/admin.rs` (refactored by script, only partly re-read); `auth-svc/src/redisx.rs` (direct `redis` crate with `script`/`tokio-comp`/`tokio-rustls-comp`); sqlx without `json`/`chrono` features vs `bliss-outbox`; `bliss-db` call signatures from services written against its source only by reading; `lettre_transport.rs` (feature-gated, written from memory of lettre 0.11); billing `Dec` (i128 coefficient vs Python Decimal context); `bliss-observability` / service-local `structlog_layer.rs` copies.

### Semantic risks that compilation will not reveal
Partitioner choice per producer (CROSS_SERVICE_CONTRACT_AUDIT 2.1); rate-limit bucket sharing (D-06); fixed-window limiters not slowapi-compatible; Go `jwx` vs `bliss-auth` verifier equivalence (BW2-03); mixed Go+Rust first-key advisory-lock hash for `org_keys` (messaging); two-transaction rosters/call-end instead of Go's mid-transaction RLS widening (shared-crate request 7); hand-written multipart/CSV/SHA-1-UUIDv5/MD5 code; pydantic/FastAPI error text approximations; PostgreSQL-side timestamp formatting equal to Python `isoformat`; every `#[ignore]` PostgreSQL test (written, never run).

### Appendix A: new files
* `Bliss-Work/docs/migration/rust/AGENT_BRIEF.md`
* `Bliss-Work/docs/migration/rust/CROSS_SERVICE_CONTRACT_AUDIT.md`
* `Bliss-Work/docs/migration/rust/INVENTORY_16_COMPLETION_MATRIX.md`
* `Bliss-Work/docs/migration/rust/NEXT_VALIDATION_PLAN.md`
* `Bliss-Work/docs/migration/rust/OWNER_DECISIONS_REGISTER.md`
* `Bliss-Work/docs/migration/rust/REMAINING_IMPLEMENTATION_GAPS.md`
* `Bliss-Work/docs/migration/rust/auth-svc-migration.md`
* `Bliss-Work/docs/migration/rust/billing-svc-migration.md`
* `Bliss-Work/docs/migration/rust/decisions/D-I-integrations.md`
* `Bliss-Work/docs/migration/rust/delivery-svc-audit.md`
* `Bliss-Work/docs/migration/rust/doc-converter-sticky-relay-gap-audit.md`
* `Bliss-Work/docs/migration/rust/email-worker-migration.md`
* `Bliss-Work/docs/migration/rust/graph-gw-retained-disposition.md`
* `Bliss-Work/docs/migration/rust/messaging-svc-migration.md`
* `Bliss-Work/docs/migration/rust/notification-svc-migration.md`
* `Bliss-Work/rust-services/auth-svc/Dockerfile`
* `Bliss-Work/rust-services/auth-svc/Dockerfile.dockerignore`
* `Bliss-Work/rust-services/auth-svc/REQUESTS.md`
* `Bliss-Work/rust-services/auth-svc/src/account.rs`
* `Bliss-Work/rust-services/auth-svc/src/admin_ops.rs`
* `Bliss-Work/rust-services/auth-svc/src/admin_reads.rs`
* `Bliss-Work/rust-services/auth-svc/src/adminsrc.rs`
* `Bliss-Work/rust-services/auth-svc/src/aeiv.rs`
* `Bliss-Work/rust-services/auth-svc/src/archive.rs`
* `Bliss-Work/rust-services/auth-svc/src/audit.rs`
* `Bliss-Work/rust-services/auth-svc/src/authz_publish.rs`
* `Bliss-Work/rust-services/auth-svc/src/billing.rs`
* `Bliss-Work/rust-services/auth-svc/src/captcha.rs`
* `Bliss-Work/rust-services/auth-svc/src/config.rs`
* `Bliss-Work/rust-services/auth-svc/src/dbx.rs`
* `Bliss-Work/rust-services/auth-svc/src/error.rs`
* `Bliss-Work/rust-services/auth-svc/src/events.rs`
* `Bliss-Work/rust-services/auth-svc/src/exemptions.rs`
* `Bliss-Work/rust-services/auth-svc/src/jobs.rs`
* `Bliss-Work/rust-services/auth-svc/src/keys.rs`
* `Bliss-Work/rust-services/auth-svc/src/main.rs`
* `Bliss-Work/rust-services/auth-svc/src/members.rs`
* `Bliss-Work/rust-services/auth-svc/src/mfa.rs`
* `Bliss-Work/rust-services/auth-svc/src/middleware.rs`
* `Bliss-Work/rust-services/auth-svc/src/password.rs`
* `Bliss-Work/rust-services/auth-svc/src/pyjson.rs`
* `Bliss-Work/rust-services/auth-svc/src/ratelimit.rs`
* `Bliss-Work/rust-services/auth-svc/src/rbac.rs`
* `Bliss-Work/rust-services/auth-svc/src/redisx.rs`
* `Bliss-Work/rust-services/auth-svc/src/routes/account.rs`
* `Bliss-Work/rust-services/auth-svc/src/routes/admin.rs`
* `Bliss-Work/rust-services/auth-svc/src/routes/admin_reads.rs`
* `Bliss-Work/rust-services/auth-svc/src/routes/auth.rs`
* `Bliss-Work/rust-services/auth-svc/src/routes/billing.rs`
* `Bliss-Work/rust-services/auth-svc/src/routes/internal.rs`
* `Bliss-Work/rust-services/auth-svc/src/routes/invites.rs`
* `Bliss-Work/rust-services/auth-svc/src/routes/invites_batch.rs`
* `Bliss-Work/rust-services/auth-svc/src/routes/members.rs`
* `Bliss-Work/rust-services/auth-svc/src/routes/mfa.rs`
* `Bliss-Work/rust-services/auth-svc/src/routes/mod.rs`
* `Bliss-Work/rust-services/auth-svc/src/routes/org.rs`
* `Bliss-Work/rust-services/auth-svc/src/routes/orgs.rs`
* `Bliss-Work/rust-services/auth-svc/src/routes/ownership.rs`
* `Bliss-Work/rust-services/auth-svc/src/routes/public.rs`
* `Bliss-Work/rust-services/auth-svc/src/routes/sessions.rs`
* `Bliss-Work/rust-services/auth-svc/src/routes/super_admin.rs`
* `Bliss-Work/rust-services/auth-svc/src/routing.rs`
* `Bliss-Work/rust-services/auth-svc/src/routing_workers.rs`
* `Bliss-Work/rust-services/auth-svc/src/security.rs`
* `Bliss-Work/rust-services/auth-svc/src/service.rs`
* `Bliss-Work/rust-services/auth-svc/src/session_events.rs`
* `Bliss-Work/rust-services/auth-svc/src/state.rs`
* `Bliss-Work/rust-services/auth-svc/src/theme.rs`
* `Bliss-Work/rust-services/auth-svc/src/totp.rs`
* `Bliss-Work/rust-services/auth-svc/src/validate.rs`
* `Bliss-Work/rust-services/billing-svc/Dockerfile`
* `Bliss-Work/rust-services/billing-svc/Dockerfile.dockerignore`
* `Bliss-Work/rust-services/billing-svc/REQUESTS.md`
* `Bliss-Work/rust-services/billing-svc/deploy/docker-compose.rust.yml`
* `Bliss-Work/rust-services/billing-svc/src/app.rs`
* `Bliss-Work/rust-services/billing-svc/src/auth.rs`
* `Bliss-Work/rust-services/billing-svc/src/commitment.rs`
* `Bliss-Work/rust-services/billing-svc/src/dto.rs`
* `Bliss-Work/rust-services/billing-svc/src/error.rs`
* `Bliss-Work/rust-services/billing-svc/src/exemptions.rs`
* `Bliss-Work/rust-services/billing-svc/src/fx.rs`
* `Bliss-Work/rust-services/billing-svc/src/jobs.rs`
* `Bliss-Work/rust-services/billing-svc/src/ledger.rs`
* `Bliss-Work/rust-services/billing-svc/src/lib.rs`
* `Bliss-Work/rust-services/billing-svc/src/logx.rs`
* `Bliss-Work/rust-services/billing-svc/src/main.rs`
* `Bliss-Work/rust-services/billing-svc/src/middleware.rs`
* `Bliss-Work/rust-services/billing-svc/src/orders.rs`
* `Bliss-Work/rust-services/billing-svc/src/pricing.rs`
* `Bliss-Work/rust-services/billing-svc/src/pyval.rs`
* `Bliss-Work/rust-services/billing-svc/src/razorpay.rs`
* `Bliss-Work/rust-services/billing-svc/src/reconciliation.rs`
* `Bliss-Work/rust-services/billing-svc/src/renewal.rs`
* `Bliss-Work/rust-services/billing-svc/src/routes/balance.rs`
* `Bliss-Work/rust-services/billing-svc/src/routes/catalog.rs`
* `Bliss-Work/rust-services/billing-svc/src/routes/donations.rs`
* `Bliss-Work/rust-services/billing-svc/src/routes/health.rs`
* `Bliss-Work/rust-services/billing-svc/src/routes/internal.rs`
* `Bliss-Work/rust-services/billing-svc/src/routes/mod.rs`
* `Bliss-Work/rust-services/billing-svc/src/routes/purchases.rs`
* `Bliss-Work/rust-services/billing-svc/src/routes/resolution.rs`
* `Bliss-Work/rust-services/billing-svc/src/routes/webhook.rs`
* `Bliss-Work/rust-services/billing-svc/src/settlement.rs`
* `Bliss-Work/rust-services/billing-svc/src/state.rs`
* `Bliss-Work/rust-services/billing-svc/src/store/attempts.rs`
* `Bliss-Work/rust-services/billing-svc/src/store/catalog.rs`
* `Bliss-Work/rust-services/billing-svc/src/store/donations.rs`
* `Bliss-Work/rust-services/billing-svc/src/store/ledger.rs`
* `Bliss-Work/rust-services/billing-svc/src/store/membership.rs`
* `Bliss-Work/rust-services/billing-svc/src/store/mod.rs`
* `Bliss-Work/rust-services/billing-svc/src/store/outbox.rs`
* `Bliss-Work/rust-services/billing-svc/src/store/purchases.rs`
* `Bliss-Work/rust-services/billing-svc/src/validate.rs`
* `Bliss-Work/rust-services/billing-svc/tests/postgres.rs`
* `Bliss-Work/rust-services/billing-svc/tests/run-postgres-tests.sh`
* `Bliss-Work/rust-services/email-worker/Cargo.toml`
* `Bliss-Work/rust-services/email-worker/Dockerfile`
* `Bliss-Work/rust-services/email-worker/Dockerfile.dockerignore`
* `Bliss-Work/rust-services/email-worker/REQUESTS.md`
* `Bliss-Work/rust-services/email-worker/deploy/docker-compose.rust.yml`
* `Bliss-Work/rust-services/email-worker/src/attachments.rs`
* `Bliss-Work/rust-services/email-worker/src/clients.rs`
* `Bliss-Work/rust-services/email-worker/src/config.rs`
* `Bliss-Work/rust-services/email-worker/src/dlq.rs`
* `Bliss-Work/rust-services/email-worker/src/health.rs`
* `Bliss-Work/rust-services/email-worker/src/kafka_loop.rs`
* `Bliss-Work/rust-services/email-worker/src/lettre_transport.rs`
* `Bliss-Work/rust-services/email-worker/src/lib.rs`
* `Bliss-Work/rust-services/email-worker/src/logsafe.rs`
* `Bliss-Work/rust-services/email-worker/src/mail.rs`
* `Bliss-Work/rust-services/email-worker/src/main.rs`
* `Bliss-Work/rust-services/email-worker/src/metrics.rs`
* `Bliss-Work/rust-services/email-worker/src/pg_store.rs`
* `Bliss-Work/rust-services/email-worker/src/ports.rs`
* `Bliss-Work/rust-services/email-worker/src/presence.rs`
* `Bliss-Work/rust-services/email-worker/src/pyval.rs`
* `Bliss-Work/rust-services/email-worker/src/relay.rs`
* `Bliss-Work/rust-services/email-worker/src/resilience.rs`
* `Bliss-Work/rust-services/email-worker/src/runtime.rs`
* `Bliss-Work/rust-services/email-worker/src/stop.rs`
* `Bliss-Work/rust-services/email-worker/src/templates.rs`
* `Bliss-Work/rust-services/email-worker/src/templates_billing.rs`
* `Bliss-Work/rust-services/email-worker/src/testkit.rs`
* `Bliss-Work/rust-services/email-worker/src/worker.rs`
* `Bliss-Work/rust-services/email-worker/tests/postgres.rs`
* `Bliss-Work/rust-services/email-worker/tests/run-postgres-tests.sh`
* `Bliss-Work/rust-services/integrations-svc/REQUESTS.md`
* `Bliss-Work/rust-services/integrations-svc/src/legacy_exact.rs`
* `Bliss-Work/rust-services/integrations-svc/src/structlog_layer.rs`
* `Bliss-Work/rust-services/integrations-svc/src/trace.rs`
* `Bliss-Work/rust-services/messaging-svc/Cargo.toml`
* `Bliss-Work/rust-services/messaging-svc/Dockerfile`
* `Bliss-Work/rust-services/messaging-svc/Dockerfile.dockerignore`
* `Bliss-Work/rust-services/messaging-svc/REQUESTS.md`
* `Bliss-Work/rust-services/messaging-svc/deploy/docker-compose.rust.yml`
* `Bliss-Work/rust-services/messaging-svc/src/api.rs`
* `Bliss-Work/rust-services/messaging-svc/src/apierror.rs`
* `Bliss-Work/rust-services/messaging-svc/src/app.rs`
* `Bliss-Work/rust-services/messaging-svc/src/auth.rs`
* `Bliss-Work/rust-services/messaging-svc/src/bin/backfill-threads.rs`
* `Bliss-Work/rust-services/messaging-svc/src/bin/gc-attachments.rs`
* `Bliss-Work/rust-services/messaging-svc/src/bin/prune-event-tables.rs`
* `Bliss-Work/rust-services/messaging-svc/src/bin/redrive-dead-letters.rs`
* `Bliss-Work/rust-services/messaging-svc/src/calls_api.rs`
* `Bliss-Work/rust-services/messaging-svc/src/calls_sweeper.rs`
* `Bliss-Work/rust-services/messaging-svc/src/config.rs`
* `Bliss-Work/rust-services/messaging-svc/src/consumer.rs`
* `Bliss-Work/rust-services/messaging-svc/src/crypto_boundary.rs`
* `Bliss-Work/rust-services/messaging-svc/src/events.rs`
* `Bliss-Work/rust-services/messaging-svc/src/gojson.rs`
* `Bliss-Work/rust-services/messaging-svc/src/http.rs`
* `Bliss-Work/rust-services/messaging-svc/src/internal.rs`
* `Bliss-Work/rust-services/messaging-svc/src/lib.rs`
* `Bliss-Work/rust-services/messaging-svc/src/livekit.rs`
* `Bliss-Work/rust-services/messaging-svc/src/main.rs`
* `Bliss-Work/rust-services/messaging-svc/src/maps.rs`
* `Bliss-Work/rust-services/messaging-svc/src/media.rs`
* `Bliss-Work/rust-services/messaging-svc/src/media_api.rs`
* `Bliss-Work/rust-services/messaging-svc/src/metrics.rs`
* `Bliss-Work/rust-services/messaging-svc/src/middleware.rs`
* `Bliss-Work/rust-services/messaging-svc/src/outbox.rs`
* `Bliss-Work/rust-services/messaging-svc/src/outbox_poller.rs`
* `Bliss-Work/rust-services/messaging-svc/src/preview.rs`
* `Bliss-Work/rust-services/messaging-svc/src/recurrence.rs`
* `Bliss-Work/rust-services/messaging-svc/src/reqctx.rs`
* `Bliss-Work/rust-services/messaging-svc/src/slog.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/attachments.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/backfill.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/call_stints.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/call_transcript.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/calls.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/calls_invites.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/calls_meetings.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/calls_sweep.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/calls_write.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/channel_actions.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/channel_moderation.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/channel_reads.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/channel_receipts.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/channels.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/delivery.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/dm.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/dm_reads.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/forwards.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/inbox.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/keys.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/mail.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/mail_ops.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/message_actions.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/mod.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/purge.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/star_history.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/threads.rs`
* `Bliss-Work/rust-services/messaging-svc/src/store/users.rs`
* `Bliss-Work/rust-services/messaging-svc/src/task_projector.rs`
* `Bliss-Work/rust-services/messaging-svc/tests/contract.rs`
* `Bliss-Work/rust-services/notification-svc/Cargo.toml`
* `Bliss-Work/rust-services/notification-svc/Dockerfile`
* `Bliss-Work/rust-services/notification-svc/Dockerfile.dockerignore`
* `Bliss-Work/rust-services/notification-svc/REQUESTS.md`
* `Bliss-Work/rust-services/notification-svc/deploy/docker-compose.rust.yml`
* `Bliss-Work/rust-services/notification-svc/src/access.rs`
* `Bliss-Work/rust-services/notification-svc/src/api.rs`
* `Bliss-Work/rust-services/notification-svc/src/config.rs`
* `Bliss-Work/rust-services/notification-svc/src/consumer.rs`
* `Bliss-Work/rust-services/notification-svc/src/events.rs`
* `Bliss-Work/rust-services/notification-svc/src/gojson.rs`
* `Bliss-Work/rust-services/notification-svc/src/lib.rs`
* `Bliss-Work/rust-services/notification-svc/src/main.rs`
* `Bliss-Work/rust-services/notification-svc/src/orgadmins.rs`
* `Bliss-Work/rust-services/notification-svc/src/prune.rs`
* `Bliss-Work/rust-services/notification-svc/src/push.rs`
* `Bliss-Work/rust-services/notification-svc/src/repo.rs`
* `Bliss-Work/rust-services/notification-svc/src/rfc3339.rs`
* `Bliss-Work/rust-services/notification-svc/src/text.rs`
* `Bliss-Work/rust-services/notification-svc/tests/common/mod.rs`
* `Bliss-Work/rust-services/notification-svc/tests/postgres.rs`
* `Bliss-Work/rust-services/notification-svc/tests/run-postgres-tests.sh`
* `Bliss-Work/rust-services/sticky-svc/REQUESTS.md`
* `Bliss-Work/rust-services/sticky-svc/src/docs.rs`
* `Bliss-Work/rust-services/sticky-svc/src/http_size.rs`
* `Bliss-Work/rust-services/sticky-svc/src/structlog_layer.rs`
* `Bliss-Work/rust-services/sticky-svc/src/trace.rs`
* `Bliss-Work/rust-services/task-svc/REQUESTS.md`
* `Bliss-Work/rust-services/task-svc/src/analytics.rs`
* `Bliss-Work/rust-services/task-svc/src/calendar.rs`
* `Bliss-Work/rust-services/task-svc/src/deadline_rules.rs`
* `Bliss-Work/rust-services/task-svc/src/deferred.rs`
* `Bliss-Work/rust-services/task-svc/src/export.rs`
* `Bliss-Work/rust-services/task-svc/src/maintenance.rs`
* `Bliss-Work/rust-services/task-svc/src/middleware.rs`
* `Bliss-Work/rust-services/task-svc/src/schedule_worker.rs`
* `Bliss-Work/rust-services/task-svc/tests/analytics_export.rs`
* `Bliss-Work/rust-services/telemetry-svc/REQUESTS.md`
* `Bliss-Work/rust-services/telemetry-svc/src/http_layer.rs`
* `Bliss-Work/rust-services/telemetry-svc/src/interval_wire.rs`
* `Bliss-Work/rust-services/telemetry-svc/src/ratelimit.rs`
* `Bliss-Work/rust-services/telemetry-svc/src/trace.rs`
* `Bliss-Work/rust-services/ws-gateway/REQUESTS.md`

### Appendix B: changed files (vs snapshot)
* `Bliss-Work/docs/migration/rust/integrations-svc-migration.md`
* `Bliss-Work/docs/migration/rust/sticky-svc-migration.md`
* `Bliss-Work/docs/migration/rust/task-svc-migration.md`
* `Bliss-Work/docs/migration/rust/telemetry-svc-migration.md`
* `Bliss-Work/docs/migration/rust/ws-gateway-migration.md`
* `Bliss-Work/rust-services/Cargo.lock`
* `Bliss-Work/rust-services/Cargo.toml`
* `Bliss-Work/rust-services/auth-svc/Cargo.toml`
* `Bliss-Work/rust-services/auth-svc/src/lib.rs`
* `Bliss-Work/rust-services/billing-svc/Cargo.toml`
* `Bliss-Work/rust-services/billing-svc/src/config.rs`
* `Bliss-Work/rust-services/crates/bliss-kafka/src/partitioner.rs`
* `Bliss-Work/rust-services/crates/bliss-kafka/src/producer.rs`
* `Bliss-Work/rust-services/crates/bliss-outbox-worker/src/lib.rs`
* `Bliss-Work/rust-services/crates/bliss-redis/Cargo.toml`
* `Bliss-Work/rust-services/crates/bliss-redis/src/lib.rs`
* `Bliss-Work/rust-services/integrations-svc/Cargo.toml`
* `Bliss-Work/rust-services/integrations-svc/src/app.rs`
* `Bliss-Work/rust-services/integrations-svc/src/config.rs`
* `Bliss-Work/rust-services/integrations-svc/src/lib.rs`
* `Bliss-Work/rust-services/integrations-svc/src/main.rs`
* `Bliss-Work/rust-services/integrations-svc/src/middleware.rs`
* `Bliss-Work/rust-services/integrations-svc/src/refresh.rs`
* `Bliss-Work/rust-services/integrations-svc/src/workers.rs`
* `Bliss-Work/rust-services/sticky-svc/Cargo.toml`
* `Bliss-Work/rust-services/sticky-svc/src/app.rs`
* `Bliss-Work/rust-services/sticky-svc/src/config.rs`
* `Bliss-Work/rust-services/sticky-svc/src/domain.rs`
* `Bliss-Work/rust-services/sticky-svc/src/lib.rs`
* `Bliss-Work/rust-services/sticky-svc/src/main.rs`
* `Bliss-Work/rust-services/sticky-svc/src/middleware.rs`
* `Bliss-Work/rust-services/sticky-svc/src/workers.rs`
* `Bliss-Work/rust-services/task-svc/src/app.rs`
* `Bliss-Work/rust-services/task-svc/src/config.rs`
* `Bliss-Work/rust-services/task-svc/src/consumer.rs`
* `Bliss-Work/rust-services/task-svc/src/create.rs`
* `Bliss-Work/rust-services/task-svc/src/deadlines.rs`
* `Bliss-Work/rust-services/task-svc/src/lib.rs`
* `Bliss-Work/rust-services/task-svc/src/main.rs`
* `Bliss-Work/rust-services/task-svc/src/projects.rs`
* `Bliss-Work/rust-services/task-svc/src/reads.rs`
* `Bliss-Work/rust-services/task-svc/src/schedules.rs`
* `Bliss-Work/rust-services/task-svc/tests/run-postgres-tests.sh`
* `Bliss-Work/rust-services/telemetry-svc/src/analytics.rs`
* `Bliss-Work/rust-services/telemetry-svc/src/api.rs`
* `Bliss-Work/rust-services/telemetry-svc/src/audit.rs`
* `Bliss-Work/rust-services/telemetry-svc/src/beacon.rs`
* `Bliss-Work/rust-services/telemetry-svc/src/config.rs`
* `Bliss-Work/rust-services/telemetry-svc/src/consumer.rs`
* `Bliss-Work/rust-services/telemetry-svc/src/lib.rs`
* `Bliss-Work/rust-services/telemetry-svc/src/main.rs`
* `Bliss-Work/rust-services/telemetry-svc/src/meeting_sync.rs`
* `Bliss-Work/rust-services/telemetry-svc/src/settings.rs`
* `Bliss-Work/rust-services/ws-gateway/deploy/docker-compose.redrive.yml`
* `Bliss-Work/rust-services/ws-gateway/src/bin/delivery-svc.rs`
* `Bliss-Work/rust-services/ws-gateway/src/bin/outbox-redrive.rs`
* `Bliss-Work/rust-services/ws-gateway/src/bin/ws-gateway.rs`
* `Bliss-Work/rust-services/ws-gateway/src/contract.rs`
* `Bliss-Work/rust-services/ws-gateway/src/delivery.rs`
* `Bliss-Work/rust-services/ws-gateway/src/fanout.rs`
* `Bliss-Work/rust-services/ws-gateway/src/metrics.rs`
* `Bliss-Work/rust-services/ws-gateway/src/park.rs`
* `Bliss-Work/rust-services/ws-gateway/src/peer.rs`
* `Bliss-Work/rust-services/ws-gateway/src/pushclient.rs`
* `Bliss-Work/rust-services/ws-gateway/src/route_consumer.rs`
* `Bliss-Work/rust-services/ws-gateway/src/router.rs`
* `Bliss-Work/rust-services/ws-gateway/tests/redis.rs`


---

## Merged record: Development-host environment gate — FAILED (2026-11-24)

> **Former file:** `docs/migration/rust/ENVIRONMENT_GATE_REPORT.md` (last modified 2026-11-26, SHA-256 `97e473ed04b20754…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

> **Historical record; superseded in part (documentation note, 2026-11-26).** On 2026-11-25 the owner explicitly authorised a time-boxed, resource-capped exception to the "never build on this host" rule below; the compile/unit gate that followed is recorded in `evidence/2026-11-25-validation/COMPILE_AND_UNIT_GATE.md` and `evidence/2026-11-25-remediation/FINAL_REMEDIATION_REPORT.md`. The 2026-11-24 findings below are unchanged and still describe that day. The standing guidance that this host is production, and that builds here carry disk-exhaustion risk (see `docs/operations/production-kafka-consumer-incident-2026-11-20.md`), remains in force.

Result: **STOP. This host is not an isolated development host.** No transfer, reconciliation, Cargo, Docker build, test or infrastructure step was executed. Only the read-only inspection commands below were run (`hostname`, `uname`, `nproc`, `free`, `df`, tool version probes, `ip`, `docker ps`, `ss`). The programme remains **BLOCKED**.

### Evidence (this session, 2026-11-24)

| Check | Observed | Requirement | Result |
|---|---|---|---|
| Hostname | `Blisswork-prod` | must not be `Blisswork-prod` | **FAIL (disqualifying)** |
| Running workload | 29 production containers up 26 h and healthy: caddy, nginx, graph-gw x2, sticky-relay, messaging-svc x2, integrations-svc x2, task-svc x2, telemetry-svc x2, email-worker, sticky-svc x2, notification-svc x2, ws-gateway, billing-svc x2, auth-svc x2, doc-converter, coturn, **postgres, redis, kafka**, livekit (`task-board-prod-*`) | no production services/data on the dev host | **FAIL** |
| Network | `eth0 192.168.30.200/24`, default route via `192.168.30.1`; Docker bridges for the production stack | no route to production services, DB, Redis or Kafka; isolated | **FAIL** (the production stack is local; nothing is isolated) |
| Storage | single `/dev/sda1`, 96 GB, 34 GB free, shared with production data and Docker layers | independent of production; ≥150 GB free | **FAIL** (34 GB free, shared) |
| CPU / RAM | 32 cores / 22 GB total (4 GB used, 17 GB available) | ≥8 vCPU / ≥24 GB | **FAIL on RAM** (22 GB < 24 GB), and RAM is production's |
| Rust toolchain | `rustc`, `cargo` not installed | pinned 1.100.0 | not present (would have to be installed on prod — not permitted) |
| Docker | 29.1.3, Compose 2.40.3 (this is the production daemon) | isolated daemon | **FAIL** (the existence of Docker on a production host is not isolation) |
| PostgreSQL / Redis / Kafka for tests | only the production instances exist | disposable, isolated instances | **FAIL** |

Any of the first three rows alone triggers the mandatory stop in the execution prompt ("If the machine is `Blisswork-prod`, sharing production storage, … STOP").

### What was deliberately not done
No `cargo`, `rustup`, compilation, tests or Docker builds; no archive extraction, copy or checksum run over the working copy as a "transfer" (a same-host copy is not a transfer to independent storage); no git baseline commit in the production repo or a new repo on this disk; no lock regeneration; no start of any PostgreSQL/Redis/Kafka instance; no reconciliation write-up (it is a read-only comparison that could be done here, but the instruction orders it after the gate and after a verified transfer, and Phase 3 needs the dev repository, so it is deferred rather than half-done).

State unchanged by this report: the frozen snapshot (archive checksum verified `OK` on 2026-11-23), the production repository (`git status` identical to the session start), the working copy (only documentation added).

### What is needed to proceed
1. A development host that meets: ≥8 vCPU, ≥24 GB RAM (more is better for the full workspace plus Kafka/Postgres/Redis), ≥150 GB free on independent storage, x86_64, **not** `Blisswork-prod`, no route to production application services/databases/Redis/Kafka (verify with `ip route`, firewall rules and a negative connectivity test from the host itself), explicit egress allowlist (crates.io or an approved mirror, approved registries, OS package repositories).
2. The pinned Rust toolchain (1.100.0, per `rust-toolchain.toml`) installed there, plus the native build dependencies for `rdkafka` (cmake, a C/C++ toolchain, libssl/zlib headers as required) and a Docker daemon of its own.
3. A user-supplied way to move the working copy there (e.g. `rsync`/scp over an approved path, or a transfer by the user), after which Phase 1 runs on the destination: archive checksum `a8133759858030a82093ab2f4969693a6263b551ccc7ce25a3f35db1e41dcb3b` for the frozen snapshot (matches the verified archive), a fresh manifest and SHA-256 list of `/home/blisswork/work/rust-migration-wc/` at the source, and a verified extraction at the destination.
4. Your confirmation of which host that is, so the session (or a new one) runs there. If this Claude Code session is meant to drive the work, it must be started on that host; it cannot be done from `Blisswork-prod`.

Everything the earlier phases produced is in the working copy and is ready to move: `INVENTORY_16_COMPLETION_MATRIX.md` (tracker), `NEXT_VALIDATION_PLAN.md` (this assignment's gates in order), `OWNER_DECISIONS_REGISTER.md`, `UNVALIDATED_SOURCE_CHANGES.md` (259 new / 67 changed files), `REMAINING_IMPLEMENTATION_GAPS.md`.


---

## Merged record: BlissWork Rust Migration Status Audit

> **Former file:** `BLISSWORK_RUST_MIGRATION_STATUS.md` (last modified 2026-11-19, SHA-256 `cc2958f6f63726ef…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

**Audit date:** 2026-11-19
**Repository:** SiddhantSShende/Bliss-Work
**Branch / HEAD:** `Prod-Sid` / `63ecf26be2897d947b6158a7b44e474a956c0ac7`
**Repository root:** `/home/blisswork/projects/Bliss-Work`
**Audit scope:** `Bliss-Work/` backend, Rust workspace, deployment, CI/CD, and existing migration evidence

This is an independent audit of the current working tree. Existing migration reports were cross-checked against source, Docker/Compose wiring, tests, and Git state. No code, configuration, database, Docker, or deployment change was made.

### 1. Executive Summary

| Metric | Count |
|---|---:|
| Backend components discovered | 14 including GraphQL gateway |
| Migratable backend services/workers | 13 |
| Current Go implementations | 5 active workers/services: messaging-svc, notification-svc, ws-gateway, sticky-relay, region-bridge |
| Current Python implementations | 8: auth-svc, billing-svc, doc-converter, email-worker, integrations-svc, sticky-svc, task-svc, telemetry-svc |
| Node/TypeScript retained component | 1: graph-gw |
| Rust service implementations | 2: doc-converter, sticky-relay |
| Rust reusable infrastructure crates | 11 foundation crates plus tooling |
| Fully migrated (`MIGRATED`) | 0 |
| PARITY VALIDATED but deployment pending | 2 |
| Partially implemented service migrations | 0 additional service binaries |
| Not started migration implementations | 11 migratable components; region-bridge is also owner-decision-dependent |
| Blocked migrations | 4 service decisions: billing D-01; email/notification D-02; JWT/audience and Kafka consumer decisions; region migrate/retire |

The migration is an isolated, evidence-driven porting effort rather than an operational cutover. Two small components have strong local differential evidence, but no Rust service is fully migrated. The migration has not reached a mixed-fleet rollout or production cutover.

### 2. Complete Microservice Inventory

| Service | Original | Rust implementation | Current status | Functional parity | Deployment status | Evidence |
|---|---|---|---|---|---|---|
| doc-converter | Python stdlib | `rust-services/doc-converter` | PARITY VALIDATED, isolated | Strong: 62/62 scenarios, 15/15 original tests; 3 pinned differences | Overlay exists; Python remains in production Compose | [report](doc-converter-migration.md) |
| sticky-relay | Go | `rust-services/sticky-relay` | PARITY VALIDATED, isolated | Strong whole-system parity: 26/26 plain, 9/9 outage | Overlay exists; Go remains in production Compose | [report](sticky-relay-migration.md) |
| email-worker | Python | None | NOT STARTED | Not established | Python/Docker Compose active | `services/email-worker/Dockerfile`; D-02 |
| sticky-svc | Python/FastAPI | None | NOT STARTED | Not established | Python/Docker Compose active | dependencies `bliss-db`, outbox, Kafka consumer |
| notification-svc | Go/chi | None | NOT STARTED | Not established | Go/Docker Compose active | D-02 |
| telemetry-svc | Python/FastAPI | None | NOT STARTED | Not established | Python/Docker Compose active | partitioned DB plus consumer parity |
| integrations-svc | Python/FastAPI | None | NOT STARTED | Not established | Python/Docker Compose active | OAuth/provider credentials and webhooks |
| task-svc | Python/FastAPI | None | NOT STARTED | Not established | Python/Docker Compose active | ~40 routes, FKs, projects/channels/analytics |
| messaging-svc | Go/chi | None | NOT STARTED | Not established | Go/Docker Compose active | largest Go domain, LiveKit, 114 routes |
| billing-svc | Python/FastAPI | None | BLOCKED | Not established | Python staging/prod configuration | D-01: RLS/rate limiting/tenant isolation |
| ws-gateway | Go | None | NOT STARTED | Not established | Go/Docker Compose active | broadcast singleton; routed mode not deployed |
| auth-svc | Python/FastAPI | None | NOT STARTED | Not established | Python/Docker Compose active | highest blast radius; JWT `aud` and D-04 unresolved |
| region-bridge | Go | None | OWNER DECISION / NOT STARTED | Not established | Not in production Compose | migrate or retire |
| graph-gw | Node/TypeScript | Retained | OUT OF MIGRATION | N/A | Node/Docker Compose active | documented as retain-by-default |

Auxiliary processes inside existing service images include Go binaries for messaging attachment cleanup, pruning and redrive, notification pruning, and ws outbox-redrive/delivery. They remain undispatched and count toward migration scope.

### 3. Completed Work

- Rust workspace and pinned toolchain at `Bliss-Work/rust-services/Cargo.toml`.
- 11 reusable foundation crates: `bliss-crypto`, `bliss-db`, `bliss-error`, `bliss-config`, `bliss-observability`, `bliss-kafka`, `bliss-internal-auth`, `bliss-redis`, `bliss-authz`, `bliss-auth`, and `bliss-outbox`.
- `bliss-outbox` is not implemented; this is an explicit Phase 0 blocker.
- doc-converter Rust binary, Dockerfile, parity harness, HTTP integration tests, and Docker Compose overlay.
- sticky-relay Rust binary, Dockerfile, parity harness, real-Kafka system-parity coverage, and Docker Compose overlay.
- Migration tooling: golden-capture, response-diff, parity-runner, and loadgen.
- Migration documentation, evidence captures, architecture audits, service disposition, migration sequence, and owner-decision register.
- A Rust-specific GitHub Actions workflow exists at `.github/workflows/rust-services.yml`, but it has never executed on GitHub.

Existing migration evidence claims strong local differential coverage. This audit re-ran the default workspace check/test/clippy gates successfully.

### 4. Partially Completed Work

#### doc-converter
Implemented: HTTP routes, conversion pipeline, LibreOffice sandbox behavior, config, ZIP validation, sheet JSON output, metrics, health, and isolation checks.
Remaining: shadow/deployment/cutover, positive canary tests, large-file benchmarks, zip differential fuzzing, and GitHub CI verification.

#### sticky-relay
Implemented: sweep planning, HTTP sticky-svc client, Kafka publication, configuration, metrics, health, graceful shutdown, and outage retention/replay behavior.
Remaining: shadow/canary, human-approved cutover, TLS/SASL_SSL real-broker verification and GitHub CI.

#### Shared foundation
The `bliss-outbox` SQLx claim/publish-state foundation and `bliss-kafka` consumer primitives are implemented, but no production service has adopted them yet. No standalone Kafka/Redis contract checker exists.

### 5. Remaining Go Services

- `messaging-svc`: Go/chi, 114 routes, 40 logical database tables/103 physical tables, LiveKit, background cleanup/pruning/redrive binaries. No Rust implementation.
- `notification-svc`: Go/chi, 10 routes and outbox/Kafka push handling. No Rust implementation; D-02 is unresolved.
- `ws-gateway`: Go WebSocket hub, Redis presence/outbox, Kafka consumption, signaling, broadcast/routed delivery. No Rust implementation; routed mode is not deployed or load-tested.
- `sticky-relay`: parity-validated Rust implementation exists, but not cut over.
- `region-bridge`: Go Kafka/NATS bridge; source-only/not deployed. Owner decision required.

### 6. Remaining Python Services

- `auth-svc`: ~108 routes, identity/JWKS/audit/admin/billing handover. Migration is deliberately last.
- `billing-svc`: FastAPI billing, Razorpay, reconciliation, renewal. Blocked by D-01.
- `email-worker`: two Kafka consumers, SMTP relay and DLQ behavior. Blocked by D-02 tenant policy.
- `integrations-svc`: OAuth, credentials, provider messaging and webhook ingestion.
- `sticky-svc`: pins, organization purge, RLS and outbox patterns.
- `task-svc`: tasks, projects, channels, comments, schedules and analytics.
- `telemetry-svc`: activity, analytics, partitions and meeting reconciliation.
- `doc-converter`: parity-validated Rust implementation exists, but legacy remains active.

### 7. Functional Parity Gaps

- No complete endpoint-by-endpoint parity matrix exists for the 11 unimplemented migration targets.
- Sticky-svc RLS, outbox polling/DLQ, consumer-group behavior, rate limiting and org purge remain unported.
- Billing D-01 leaves application-level versus RLS tenant isolation and rate-limiting policy unresolved.
- Email and notification D-02 leaves tenant model and data-access semantics unresolved.
- Kafka consumer semantics are implemented in foundation primitives but not proven for rebalance/recovery in a real consumer service.
- Auth JWT `aud` behavior and D-04 audit-role provisioning remain open.
- ws-gateway routed mode has no deployment/load-test baseline.
- The full legacy test suites for remaining services have not been translated to Rust.
- Large-file doc-converter performance, positive sandbox canaries and zip fuzzing remain partial.

### 8. Infrastructure and Deployment Gaps

- Production and local Compose still build from `services/doc-converter/Dockerfile` and `services/sticky-relay/Dockerfile`.
- Rust deploy overlays exist but are not referenced by the standard Compose files or Make/Jenkins release flow.
- Rust release images are not the normal production images.
- `.github/workflows/rust-services.yml` is unexecuted on GitHub.
- CI's primary `ci.yml` and Jenkins continue to build/test legacy Go/Python images.
- No shadow/canary, cutover or rollback execution evidence exists for either Rust service.
- No Rust image is in the normal release SHA inventory.
- D-03 production KEK backend and D-04 audit-role provisioning remain deployment questions.

### 9. Shared Rust Architecture

Reusable Rust crates exist for configuration, error handling, logging/metrics, crypto, DB pooling/RLS/migrations, Redis, Kafka producers/security, internal auth, JWT/JWKS and authorization. `bliss-db` has tested RLS and migration behavior. The crates are evidence-backed rather than placeholders.

Missing shared work includes:
- `bliss-outbox`
- Consumer-capable Kafka client
- Standalone Kafka/Redis contract checkers
- Contract/audit/test-support reconciliation with the target architecture
- Tracing completion
- Tenant-policy decisions for D-01/D-02

### 10. Test and Build Results

| Check | Result | Evidence |
|---|---|---|
| `cargo metadata --no-deps --format-version 1` | PASS | executed via pinned toolchain |
| `cargo check --workspace --locked` | PASS | all workspace members checked |
| `cargo test --workspace --locked` | PASS | 303 passed, 0 failed, 19 ignored |
| `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings` | PASS | pinned toolchain |
| Live Kafka suite | PASS | 9/9 tests through `run-broker-tests.sh` after `rust-rdkafka` migration |
| Real PostgreSQL suite | PASS | RLS/migration/crypto integration suites passed in throwaway Postgres |
| Redis/Auth live suites | NOT RE-RUN in this phase | existing evidence under `docs/migration/rust/evidence/phase0` |
| doc-converter differential suite | NOT RE-RUN in this audit; documented 62/62 | existing parity evidence |
| sticky-relay real-Kafka system parity | NOT RE-RUN in this audit; documented 26/26 plain and 9/9 outage | existing parity evidence |
| GitHub Actions Rust workflow | NOT RUN | workflow exists but no GitHub run verified |
| Database migrations/deployments | NOT RUN | prohibited by audit scope |

The 19 workspace-ignored tests require live dependencies and are covered by existing dedicated scripts/evidence, not by this audit's default workspace run.

### 11. Security Findings

#### CRITICAL
- No production Rust cutover should occur until billing and notification/email tenant-isolation decisions are resolved. The remaining Go/Python implementations are still the active compatibility baseline.

#### HIGH
- D-10: resolved by adopting `rust-rdkafka`; real consumer rebalance/DLQ service adoption remains to be proven.
- D-01: billing-svc has no RLS policies and no Redis-backed application rate limiter.
- D-02: email-worker and notification-svc lack RLS tenant isolation.
- JWT `aud` validation remains undecided for `bliss-auth` and auth-svc parity.
- Electron utility/renderer refresh-token race is a possible source of intermittent 401s and remains unconfirmed from live evidence.

#### MEDIUM
- Rust sticky-relay real TLS/SASL_SSL broker validation is incomplete.
- doc-converter large-file and zip-fuzz/differential coverage is incomplete.
- Missing: standalone Kafka/Redis contract checkers.
- Go JWKS unknown-`kid` cache cooldown parity is unconfirmed.
- GitHub CI has not validated any Rust gate.

#### LOW
- RUSTSEC-2026-0543 chrono advisory is explicitly scoped as an unmaintained dependency notice, not a proven vulnerability.
- BSL-1.0 license and supply-chain policy entries are owner decisions.

### 12. Dependency and Blocker Register

| Affected | Exact issue | Impact | Resolution | Dependencies |
|---|---|---|---|---|
| billing-svc | D-01 tenant/RLS/rate-limit choice open | data access and cutover unsafe to finalize | owner decision A/B/C, policy, role and limiter design | staging compose, webhook and reconciliation paths |
| email-worker, notification-svc | D-02 tenant model open | data access and cutover unsafe | owner decisions for email and notification | RLS/schema or application predicate design |
| sticky-svc and all consumers | Consumer foundation exists but no service has adopted and proven rebalance/recovery | consumer migration cannot be declared safe | implement first sticky-svc consumer and real rebalance/DLQ tests | ADR-06 implementation |
| sticky-svc | `bliss-outbox` primitives and Kafka consumer foundation exist, but no sticky-svc poller/consumer exists | core service cutover remains incomplete | implement poller/consumer with real Postgres/Kafka tests | D-10 resolved |
| auth-svc | JWT audience and claim contract open | cross-language auth compatibility risk | define `aud` and final claim handling | authz and JWKS parity |
| ws-gateway | routed mode never deployed/load-tested | realtime cutover topology blocked | validate broadcast and routed modes separately | Kafka, Redis, load-test harness |
| region-bridge | migrate-versus-retire undecided | effort may be wasted | owner decision | no production dependency |
| Rust CI | workflow has never run on GitHub | CI not proven | execute workflow and fix cold-cache/runner issues | GitHub Actions access |
| doc-converter | large-file/security residuals | cutover gate remains open | complete canaries, fuzzing and large corpus | suitable benchmark resources |

### 13. Remaining Migration Roadmap

#### P0 — Architecture and critical decisions
1. Adopt and prove the shared Kafka consumer/outbox foundations on sticky-svc.
2. Resolve D-01 billing tenant isolation and limiter policy.
3. Resolve D-02 email and notification tenant policy.
4. Close JWT audience/claim and authz fail-fast decisions.
5. Decide region-bridge migrate versus retire.

#### P1 — Remaining service migrations
1. Implement email-worker after D-02.
2. Implement sticky-svc after DB, outbox and Kafka consumer foundations.
3. Implement notification-svc after D-02.
4. Implement telemetry-svc.
5. Implement integrations-svc.
6. Implement task-svc.
7. Implement messaging-svc by module.
8. Implement billing-svc after D-01.
9. Implement ws-gateway broadcast mode, then routed mode.
10. Implement auth-svc last.
11. Execute owner decision for region-bridge.

#### P2 — Functional parity and integration
- Capture and translate full route/contracts/tests for each target.
- Port DB operations, migrations, outbox/consumed events, Redis, Kafka, auth, FKs and scheduled work.
- Port external integrations and exact error bodies.
- Add cross-language differential suites before cutover.

#### P3 — Infrastructure and deployment
- Wire Rust overlays into deployment and Make/Jenkins flows only after a service passes parity gates.
- Add shadow/canary/rollback automation.
- Replace legacy Docker builds only one service at a time.
- Add production KEK and audit-role provisioning.

#### P4 — Testing and production readiness
- Run GitHub Actions successfully.
- Complete real TLS, large-file, load, race and failure testing.
- Enable live observability and database query diagnostics.
- Add performance baselines and alert coverage.

#### P5 — Legacy retirement
- Keep Go/Python images for rollback until shadow and soak complete.
- Remove a legacy implementation only after owner-approved cutover and rollback expiry.

### 14. Migration Completion Score

This estimate is scope-based from 13 migratable components, not a generic percentage.

| Dimension | Estimate | Rationale |
|---|---:|---|
| Rust code implementation | 15% | 2 small components plus foundation crates; 11 migrations have no Rust binaries |
| Functional parity | 10% | Strong parity only for doc-converter/sticky-relay; 11 services lack parity evidence |
| Shared libraries | 75% | 11 foundation crates exist; Kafka/outbox are implemented at primitive level and await first real service adoption |
| Infrastructure migration | 5% | Rust overlays exist, but standard runtime/deployment still builds legacy images |
| CI/CD migration | 10% | Rust workflow exists but no run and release flow unchanged |
| Test coverage | 35% | strong local service/crate evidence, weak cross-service and live CI coverage |
| Production readiness | 5% | no cutover, no shadow/canary/rollback, several critical decisions unresolved |

Weighted overall estimate: **18%**. Weighting: Rust code 20%, functional parity 20%, shared libraries 15%, infrastructure 15%, CI/CD 10%, test coverage 10%, production readiness 10%. The evidence supports this as an implementation-stage estimate, not production migration completion.

### 15. Handover Instructions for GitHub Copilot

1. Read `docs/migration/rust/MIGRATION_STATUS.md` and `docs/migration/rust/owner-decisions.md`; treat open D-items as owner decisions, not implementation assumptions.
2. Do not alter or remove `services/doc-converter` or `services/sticky-relay`; preserve legacy rollback.
3. Reuse the implemented `rust-rdkafka` and `bliss-outbox` foundations; do not introduce another Kafka client.
4. Implement `bliss-outbox` and the consumer-capable Kafka foundation before sticky-svc migration.
5. Use doc-converter and sticky-relay as the established differential-test patterns, but do not invent parity evidence.
6. Resolve D-01/D-02 before billing, email-worker and notification-svc data-access implementation.
7. Start sticky-svc only after DB, outbox and Kafka foundations are complete.
8. Execute `cargo check --workspace --locked` and targeted tests with the pinned script; do not run database mutations or production deploys.
9. Add a GitHub Actions run result and production-shadow evidence before changing a service status from `PARITY VALIDATED`.
10. Wire only one Rust service into deployment at a time, retaining the exact legacy rollback command/image.


---

## Merged record: Inventory completion matrix (16 entries)

> **Former file:** `docs/migration/rust/INVENTORY_16_COMPLETION_MATRIX.md` (last modified 2026-11-26, SHA-256 `554ece21f875dab6…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

STATUS DISCIPLINE: states used here are only `NOT_STARTED`, `AUDIT_IN_PROGRESS`, `IMPLEMENTATION_IN_PROGRESS`, `BLOCKED_BY_OWNER_DECISION`, `SOURCE_IMPLEMENTED_UNVALIDATED`, `SOURCE_COMPLETE_PENDING_REVIEW`, `RETAINED_NON_RUST_APPROVED`, `RETIRED_APPROVED`. Nothing here is `PARITY_VALIDATED`, `CI_VALIDATED` or `DEPLOYED`. **No Rust file written in the 2026-11-23 implementation phase was ever compiled, linted or executed.** Earlier evidence recorded in the older reports (unit/Postgres/differential runs for doc-converter, sticky-relay, sticky-svc and integrations-svc) predates this phase and does not cover the new source.

`SOURCE_IMPLEMENTED_UNVALIDATED` means: every legacy route/consumer/worker/job that is not listed under "Outstanding" has Rust source written to match the legacy behaviour. It does NOT mean it compiles or matches.

Programme state: **BLOCKED** (open owner decisions — see `OWNER_DECISIONS_REGISTER.md`; open validation — see `MIGRATION_STATUS.md` (section "Merged record: Next validation plan (consolidated, dev host only)")). Not COMPLETE.

### Summary

| # | Entry | Legacy | State | Blocked by owner decision | Outstanding functionality (short) |
|---|---|---|---|---|---|
| 1 | auth-svc | Python | SOURCE_IMPLEMENTED_UNVALIDATED | D-06 (default 120/min bucket), D-04, D-07 confirm, BW2-03, JWT `aud` | `GET /auth/captcha` image (no raster/font crate in the lock); slug transliteration (`deunicode`) |
| 2 | billing-svc | Python | SOURCE_IMPLEMENTED_UNVALIDATED | **D-01** (isolation layer policy not implemented) | RLS/role/`org_id` changes, rate limiting, signed internal assertion — all deliberately not added |
| 3 | doc-converter | Python | SOURCE_COMPLETE_PENDING_REVIEW | — | no behavioural gap found; zip-parser acceptance corpus to build |
| 4 | email-worker | Python | SOURCE_IMPLEMENTED_UNVALIDATED | **D-02a** | SMTP transport needs the `lettre` crate (binary refuses to start without it); template goldens |
| 5 | graph-gw | Node/TS | RETAINED_NON_RUST_APPROVED (with caveat) | — | none; no signed approval record located, see disposition |
| 6 | integrations-svc | Python | SOURCE_IMPLEMENTED_UNVALIDATED | **D-I1..D-I10** (defaults unchanged), D-I6 KMS refusal | OpenAPI routes, OTel crates, KMS provider |
| 7 | messaging-svc | Go | SOURCE_IMPLEMENTED_UNVALIDATED (with listed 501/refused items) | **BW2-03**, D-T1 (recurring meetings) | recurring meetings + series edit/top-up (501 until a time-zone resolver, D-T1); recordings and S3 media refused at boot (no crate); fleet-wide limiter, lag gauge, tracing |
| 8 | notification-svc | Go | SOURCE_IMPLEMENTED_UNVALIDATED | **D-02b** | OTel, recoverer, `ReadHeaderTimeout`; Go reference UUIDv5 vector |
| 9 | region-bridge | Go | BLOCKED_BY_OWNER_DECISION | **region-bridge migrate-or-retire** | whole entry (analysis done; no Rust code by design) |
| 10 | sticky-relay | Go | SOURCE_COMPLETE_PENDING_REVIEW | — | rerun parity on current rdkafka crate; ACL check for idempotent producer |
| 11 | sticky-svc | Python | SOURCE_IMPLEMENTED_UNVALIDATED | D-06 | OTel; `/docs/oauth2-redirect`; legacy `auth.py` version question |
| 12 | task-svc | Python | SOURCE_IMPLEMENTED_UNVALIDATED | **D-T1** (deadline rules 501), D-06, D-C1 | `resolve_deadline` for RELATIVE+DAYS and FIXED_TIME; time-zone library |
| 13 | telemetry-svc | Python | SOURCE_IMPLEMENTED_UNVALIDATED | D-06, D-C1/D-T1 (non-UTC rollup zone) | desktop sampler / ingest-token / OTLP-logs are ABSENT in the legacy tree (nothing to port); OTel |
| 14 | ws-gateway | Go | SOURCE_IMPLEMENTED_UNVALIDATED | — | Redis Cluster client, HTTP server timeouts, OTel, panic recoverer |
| 15 | delivery-svc | Go | SOURCE_IMPLEMENTED_UNVALIDATED (independent audit done) | — | 7 audit findings open/accepted (`ws-gateway/REQUESTS.md`) |
| 16 | outbox-redrive | Go | SOURCE_IMPLEMENTED_UNVALIDATED (independent audit done) | — | as 15 |

---
Per-entry detail. Common facts: all Rust source lives in `Bliss-Work/rust-services/` of the working copy `/home/blisswork/work/rust-migration-wc` and has NOT been merged to the production repo tree; "files changed" counts are new/changed files against the frozen snapshot's `SHA256SUMS.txt` (full list: `MIGRATION_STATUS.md` (section "Merged record: Unvalidated source changes")).

### 1 auth-svc
* **Legacy inspected:** `services/auth-svc/app/**` (routes, admin, routing, billing/AEIV, jobs), migrations. **Rust:** `rust-services/auth-svc/` (new lib+bin; the earlier fragment held only `tokens.rs`). Doc: `auth-svc-migration.md`.
* **Routes:** `/.well-known/jwks.json`, `/healthz`, `/readyz`, `/metrics`; `/auth/*` login/refresh/logout/sessions/me/directory/users/orgs (create, switch, mine)/members/invites (create, list, revoke, verify, accept, batch, import-parse)/ownership/org lifecycle/MFA (TOTP, backup codes, step-up)/password reset/email verify/billing (`status`, `handover`, `refresh`, AEIV webhook)/super-admin login+me/support; `/internal/*` (user lookup, audit verify, DEK rotate, reproject, org admins, outbox-events pull, file/setting audit events, exemptions check); `/admin/v1/*` (audit, exemptions, ~35 read-model routes, alerts engine, integrations, settings, CSV exports).
* **DB:** legacy migrations as-is via `bliss-db`; `audit_append()` is the only audit write path; separate read-only pools for telemetrydb/billingdb/audit-archive (`adminsrc.rs`, service-local `sqlx::PgPool`; question to owner whether `bliss-db` should provide them).
* **Kafka/Redis:** produces `auth.events` (outbox poller, lock `taskboard:auth:outbox-drain`, secret stripping, murmur2) and `routing.events.v1`; consumes `routing.events.v1` (group `auth-routing-<SITE_ID>`, only when a peer is configured). Redis: `authz:*`, `orgsusp:*`, pub/sub `authz:changed`/`orgsusp:changed`, `authrl:*` sensitive limiter (bucket-compatible), default limiter own keys.
* **Authn/z:** EdDSA minting + JWKS rotation; own-route verification re-composed from `bliss-auth`/`bliss-authz` (`RearmOnReject`); internal token routes; SuperAdmin gate.
* **Workers/jobs:** outbox poller, authz reconcile (20 s), routing consumer/capacity reporter, billing scheduler/`billing-sync`, CLIs `purge-orgs`, `audit-reconcile`, `prune-refresh-tokens`, `prune-event-tables`, `redact-expired-secrets`, `expire-pending-secrets-once`, `warn-expiring-org-deletions`, audit-archive exporter.
* **Observability:** `bliss_http_metrics::instrument` outermost, `authz_check_total`.
* **Known differences:** `EmailStr` text approximate; slugs ASCII-only; 422 bodies carry only `type,loc,msg`; HEAD on GET served (FastAPI 405); >1 MiB without Content-Length cut by axum; routing event with unparsable `occurredAt` counted `rejected_by_db`; hand-written multipart/CSV readers; capacity alerts logged only (ops webhook/email not ported); `list_users` decrypt — legacy appears to misuse its cryptor, implemented the evident intent (question).
* **Outstanding:** captcha image; compile; tests (only pure-logic unit tests exist); parity diff; SQL validation against real schemas.
* **Owner decisions:** D-06, D-04, D-07, BW2-03, JWT `aud`, D-C1 (moot here).
* **Files:** 55 new + 2 changed under `auth-svc/` (about 17,000 lines). **Status: SOURCE_IMPLEMENTED_UNVALIDATED.**

### 2 billing-svc
* **Legacy inspected:** `services/billing-svc/app/**`, 10 migrations. **Rust:** `rust-services/billing-svc/` (~8,500 new lines, ~33 modules; `config.rs`, `dec.rs`, `timeutil.rs` pre-existing). Doc: `billing-svc-migration.md`.
* **Routes:** all 24 (3 operational, 3 balance/ledger, 4 packages/pricing, 5 purchases, 3 donations, Razorpay webhook, 3 internal `/internal/v1/billing/*` with per-callee `X-Internal-Token`), legacy 404/405 `{"detail"}`, CORS, 1 MiB body, request id.
* **DB:** all SQL in `src/store/` behind `Store::begin(Scope::Org|System)`; no RLS/schema change (D-01). Order locks via `pg_try_advisory_xact_lock` on a held `Tx` (same key space as legacy session locks).
* **Kafka/Redis:** produces `billing.events.v1`, `billing.pricing_changed.v1` (outbox worker, lock `taskboard:billing:outbox-drain`, murmur2); Redis only via the authz guard (`RearmOnReject`). Outbound auth-svc `/internal/v1/admin/exemptions/check` (fail-open, 2 s).
* **Authn/z:** JWT via `bliss-auth`; internal token; Razorpay HMAC (webhook, checkout).
* **Workers/jobs:** outbox worker; `run-renewals`, `run-reconciliation`, `healthcheck` subcommands (no production unit existed in legacy).
* **Known differences:** non-UUID `org_id` in JWT → 500 on every JWT route; approximated `json_invalid`/datetime messages; added RED metrics (legacy had none); no `/docs`/redirect; `Db::connect` refuses a superuser role outside development (billing STAGING compose uses the bootstrap superuser); `Dec` is i128-based, not Python's 28-digit context.
* **Outstanding:** D-01-dependent changes only (RLS, `org_id` columns, system-scope policy, role split, rate limiting, signed assertion); compile/tests/differential with mock Razorpay/FX.
* **Owner decisions:** **D-01**. **Status: SOURCE_IMPLEMENTED_UNVALIDATED** (the isolation layer is exactly as legacy — application predicates — pending D-01).

### 3 doc-converter
* Legacy `services/doc-converter` (Python) vs `rust-services/doc-converter`. Read-only gap audit (`doc-converter-migration.md` (section "Merged record: doc-converter and sticky-relay: read-only behavioural gap audit (2026-11-23)")): no behavioural code gap. No source edited this phase.
* **Outstanding:** zip-parser differential corpus (`zipfile` vs `zip` crate acceptance); historical isolated-environment evidence (62 scenarios, sandbox 18/18) predates this phase and is not re-run.
* **Status: SOURCE_COMPLETE_PENDING_REVIEW.** No owner decision.

### 4 email-worker
* **Legacy inspected:** `services/email-worker` (pure Kafka consumer; no HTTP). **Rust:** `rust-services/email-worker/` (new, 31 files). Doc: `email-worker-migration.md`.
* **Consumers:** invite worker (`auth.events`, group `email-worker`, earliest) and relay consumer (`messaging.events.v1` + `task.events.v1`, group `email-worker-relay`, latest) — claim in `email_consumed`, 3-state claim, reaper, `mail_transport` with `covered_envelopes`, DLQ `email-worker-dlq` (3 failures / 1 for SMTP 5xx), secrets fetched from auth-svc `/internal/outbox-events/{id}`.
* **DB:** every statement ported unchanged (`pg_store.rs`); no RLS/org column (D-02a); each runs in `begin_system(CrossOrgWorker)`.
* **Redis:** `presence:u:<id>` zset read with `ZRANGEBYSCORE` (70 s window).
* **Observability:** stuck-consumer gauges (served only if `METRICS_PORT` set); file heartbeats + `healthcheck` subcommand.
* **Known differences:** tracing JSON vs structlog; time formatting via PostgreSQL; DLQ key = event id; 250 ms linger; privileged-role refusal outside development. Legacy flaws kept and flagged: DLQ deny-list leaks email, non-UUID `eventId` wedges the partition, swallowed DLQ failure advances offset.
* **Outstanding:** `lettre` crate (needs dev-host lock regeneration) — until then the binary refuses to start; Jinja template golden diff; OTel.
* **Owner decisions:** **D-02a**. **Status: SOURCE_IMPLEMENTED_UNVALIDATED.**

### 5 graph-gw
* Retained as Node/TypeScript. `mixed_fleet_and_rollback_strategy.md` (section "Merged record: graph-gw: retained Node/TypeScript (inventory entry 5)"): **RETAINED_NON_RUST_APPROVED** with the caveat that no signed approval record was found (the status is taken from `mixed_fleet_and_rollback_strategy.md` (section "Merged record: GraphQL Gateway Disposition") and the earlier tracker); upstream interfaces it consumes from auth-svc (`GET /auth/users`) and messaging-svc (`GET /api/v1/inbox/peers`) are preserved by the Rust ports (messaging `inbox/peers` keys pinned by a unit test). No Rust work.

### 6 integrations-svc
* **Legacy inspected:** whole service. **Rust:** `rust-services/integrations-svc/` (earlier work + this phase: 4 new, 8 changed files). Doc `integrations-svc-migration.md`, `decisions/D-I-integrations.md`.
* **Fixed this phase (source):** `DATA_KEK_VERSION` / `DATA_DEK_CACHE_TTL_SECONDS` ignored → read; `db_pool_*` gauges never started → `spawn_pool_gauges`; structlog JSON log format; Kafka `traceparent` only when `OTEL_EXPORTER_OTLP_ENDPOINT` set; trailing-slash 307; limiter skips unmatched routes; refresh `expires_in` strictness; murmur2 outbox partitioner.
* **D-I1..D-I10:** records written; alternatives for D-I1, D-I2, D-I7, D-I9 are compile-time constants all `false` (`legacy_exact.rs`, `workers::ORG_CONSUMER_LEGACY_OFFSET_RESET`) so defaults unchanged; D-I3/4/5/6/8/10 have no switch; D-I6 (KMS) is a hard startup refusal.
* **Outstanding:** `/docs`, `/redoc`, `/openapi.json` (404), OTel crates, KMS provider, real-provider sandboxes (earlier differential used MOCK providers). **Status: SOURCE_IMPLEMENTED_UNVALIDATED.**

### 7 messaging-svc
* **Legacy inspected:** Go `services/messaging-svc` (routes, internal routes, consumers, workers, CLIs, migrations). **Rust:** `rust-services/messaging-svc/` (new: 66 files, ~26,000 lines, five binaries: service, `prune-event-tables`, `gc-attachments`, `redrive-dead-letters`, `backfill-threads`). Doc `messaging-svc-migration.md` (route tables, workers, differences, remaining list, uncompiled-file list).
* **Routes implemented (source):** DMs (send/open/self/reply/ignore/list/messages/read/clear/hide/dismiss/delete/bulk delete/reactions/stars/unread-counts/block/unblock), threads and task chat, channels (create/list/open/mine/messages/members/join/leave/rename/delete/clear/read/roles/kick/blocks/receipts/seen-by/pins/stars/reactions/bulk delete/starred), star history, inbox + `inbox/peers` (graph-gw contract, keys pinned by a unit test) + item actions, mail (drafts, send, inbound, read state, attachments) and `/internal/mail/*`, attachments/media (signed links, MIME sniffing, ranges, hand-written multipart reader), Office previews (doc-converter client), maps proxy, forwards, calls (model/reads, signalling writes, lifecycle events, invites, join-by-link, ad-hoc conference, 30 s call sweeper, 2 s ring sweeper, LiveKit token/telemetry/webhook, call chat and notes, one-off meetings, series read/cancel/edit), internal routes (`delivered`, `hydrate`, `calls/blocked`, `calls/stints`, `channels` x3, `keys/rotate`).
* **DB:** legacy migrations as-is; org-scoped data via `bliss-db` tenant scope; forced deviation — Go widens one transaction to `app.bypass_rls` (rosters, end-call, clear-lobby, series cancel/update/top-up); `bliss_db::Tx` cannot, so these run in a second system-scope transaction with explicit org/creator checks (shared-crate request 7; the two reads are not one snapshot).
* **Kafka/Redis:** produces `messaging.events.v1` (outbox poller: LISTEN `outbox_wake` + 500 ms poll, `SKIP LOCKED`, ack before mark; FNV partitioner as Go), consumes `auth.events` (user lifecycle, `org.deleted` purge of 28 tables + blobs) and `task.events.v1` (group `messaging-svc-inbox-tasks`, dead-letters after 8 attempts, encrypted payloads). Redis: `mc:up:{org}:{user}` name cache only; fleet-wide `rl:*` limiter NOT ported (per-pod in-process limits).
* **Authn/z:** Go-compatible verifier on `bliss-auth` (`ProbeAfterWindow`, `go-http` label, Go bearer failure bodies, temporary `authdiag` logs kept, never the token); `crypto_boundary.rs` uses `bliss-crypto` unchanged. **Not promoted:** BW2-03 evidence (kid-less tokens, algorithm set, `exp:0`; Go↔Rust↔Python crypto corpus; `org_keys` advisory-lock hash `hashtext` vs Go `hashtextextended` in a mixed fleet) is not produced.
* **Known differences:** Go envelope and chi plain 404/405; ids lowercased; reads decrypt in-transaction; uploads and previews buffered in memory; reduced MIME signature table; no `Last-Modified`; `GET /mail/{id}` uncached; bad `GET /inbox` cursor is 500 (as Go); `backfill-threads` ported encryption-aware (Go tool predates column encryption) — owner question whether to retire it.
* **Outstanding:** recurring meetings / series edit / series top-up (501 behind `TimeZoneResolver`, D-T1; Go's recurrence is zone-dependent so task-svc's UTC-only approach cannot be reused); recordings (`RECORDINGS_ENABLED` fails boot) and `MEDIA_BACKEND=s3` (no crates); fleet limiter, `messaging_consumer_lag` gauge, tracing; PostgreSQL tests (none exist), compile, differential.
* **Owner decisions:** BW2-03, D-T1/D-C1. **Status: SOURCE_IMPLEMENTED_UNVALIDATED** (messaging cutover remains blocked by BW2-03 sign-off).

### 8 notification-svc
* **Legacy inspected:** Go `services/notification-svc` (migrations in `internal/db/migrations`). **Rust:** `rust-services/notification-svc/` (new, 22 files). Doc `notification-svc-migration.md`.
* **Routes (11):** healthz, readyz, metrics, 6 notification routes (bare array + paged/base64url cursor), 2 device routes. Go error envelope `{"error":{code,message,requestId}}`, Go plain bearer errors, HTML-escaped output with trailing newline. **No internal routes and no rate limiter in legacy; none added.**
* **Kafka:** consumes `task.events.v1`, `auth.events`, `messaging.events.v1`, `billing.events.v1` (group `notification-svc`, latest, batches 200 / 25 ms, DLQ `notification.events.v1.dlq`, savepoint isolation, seek-back); outbox → `notification.events.v1` keyed by recipient (FNV default partitioner); `org.deleted` purge.
* **Other:** FCM HTTP v1 (reqwest + ring RS256), 4 workers, retry once, deletes unregistered tokens; `prune-event-tables`; `healthcheck`.
* **DB/D-02b:** no RLS; recipient sees notifications across orgs; `device_tokens` upsert reassigns across users — ported as legacy behind `repo.rs`/`access.rs`; HTTP routes use tenant scope, consumer/purge/outbox use system scope.
* **Known differences:** failed batch retried in-process (legacy stopped the process); one drainer (advisory lock) vs concurrent `SKIP LOCKED`; unmatched routes labelled `unmatched`; `bliss-auth` also requires `iat`/`sub`; `go-http` metric label kept.
* **Outstanding:** OTel, panic recoverer, `ReadHeaderTimeout`; Go reference vectors for UUIDv5 dedup ids; real FCM/Kafka tests. **Owner decisions:** **D-02b**. **Status: SOURCE_IMPLEMENTED_UNVALIDATED.**

### 9 region-bridge
* **Legacy inspected:** all Go (2,767 lines). **Rust:** none (by design). Docs: `region-bridge-migration.md`, `region-bridge-migration.md` (section "Merged record: Region-bridge — migrate versus retire").
* **Evidence (repository only):** not in `docker-compose.prod.yml` (never, per git history); opt-in overlay; gateway compose file absent; example env commented out; prod routing consumer dormant; a prior `docker ps` audit found no container; only `routing.events.v1` / `region-bridge-dlq` topics exist in prod Kafka. The repository cannot prove the negative for other hosts.
* **Recommendation:** verify read-only (containers, `BRIDGE_PEER_REGIONS`/`SITE_ENDPOINT_MAP`, consumer-group offsets, topic traffic, firewall 7222, product intent) → retire if no use, migrate if an active mesh exists (needs a NATS JetStream client not in the lock and a two-cluster acceptance environment). Go stays as the reference and rollback.
* **Status: BLOCKED_BY_OWNER_DECISION.** Nothing may be ported or retired until the owner decides.

### 10 sticky-relay
* Read-only audit: no behavioural gap; no source edited. **Outstanding verification:** the earlier parity evidence does not record which Kafka client was used, so rerun it against the current rdkafka-based crate; confirm the production ACL permits `IDEMPOTENT_WRITE` (idempotent producer is new vs kafka-go). Producer stays on the FNV `Hash` partitioner (legacy kafka-go). **Status: SOURCE_COMPLETE_PENDING_REVIEW.**

### 11 sticky-svc
* **Fixed this phase (source):** request/response size summaries (service-local `http_size.rs`, shared wiring spec in REQUESTS.md); **invalid W3C `traceparent` bug** (u128 span id formatted `{:016x}`) → env-gated, valid `trace.rs`; `/docs`/`/redoc`/`/openapi.json` outside production (hand-written, never diffed against FastAPI); 405 `Allow`, trailing-slash 307, CORS preflight/`Vary: Origin`, 413 body drain, limiter skips unmatched routes, `includeUnpinned` t/y/f/n; consumer edge cases (`org.deleted` unparsable id, Python truthiness for ids, `statusVersion` int4); config aggregation, pydantic empty-string semantics, structlog logs; murmur2 outbox partitioner.
* **Outstanding:** OTel, `/docs/oauth2-redirect`; which legacy `auth.py` the Rust must match for invalid UUID claims (working copy lacks the UUID validation present in the production checkout's uncommitted change). **Owner decisions:** D-06. **Status: SOURCE_IMPLEMENTED_UNVALIDATED.**

### 12 task-svc
* **Fixed/added this phase (source):** HTTP middleware stack (request id, security headers, body cap, CORS, JSON 404/405, rate limit); double bearer verification (double-counted `authz_check_total`) removed via `CachedAuth`; **outbox partitioner → murmur2**; production config validators; `/readyz` 3 s bound; consumer reconnect backoff; empty-username fallback; `py_strip`; `prune-event-tables`; the four analytics routes (`analytics.rs`), export (`export.rs`, 5000 rows), SCHEDULED/RECURRING creation (`deferred.rs`), schedule worker (`schedule_worker.rs`), `calendar.rs` (only Rust-side calendar maths; UTC-aware, D-C1 governs it).
* **D-T1 effect, exactly:** `POST /tasks` with any `recurrence.deadline` answers 501 after other validation; worker occurrences needing `resolve_deadline` (RELATIVE+DAYS, FIXED_TIME) roll back and are parked/retried every 60 s — nothing is created with a wrong deadline. Everything else (SCHEDULED, no-deadline series, RELATIVE minutes/hours) is served. Unblock = one `impl TimeZoneResolver` + one line in `main.rs`. (Correction to the D-T1 packet: recurrence maths is not zone-dependent in legacy.)
* **Outstanding:** D-T1 resolver, PostgreSQL tests for the schedule worker and analytics handlers, unverified fingerprint serialization of `scheduledFor`/`deadlineAt`, invalid-UUID `channel_id` 404 vs legacy forward. **Owner decisions:** D-T1, D-06, D-C1. **Status: SOURCE_IMPLEMENTED_UNVALIDATED.**

### 13 telemetry-svc
* **Fixed/added (source):** whole HTTP envelope (`http_layer.rs`: CORS, six security headers, request id, 1 MiB cap, principal pre-verification, default limit, JSON 404/405); **startup bug** (`meeting_sync_state` wrongly required FORCE RLS → service would refuse to start); `/readyz` envelope; `/telemetry/intervals` pydantic-shaped validation (`interval_wire.rs`); rate limits at legacy numbers/scopes (`ratelimit.rs`, 600 default, beacon 120, intervals 60, export 10); env-gated tracing helpers (`trace.rs`).
* **Desktop sampler / ingest-token / OTLP-logs:** the legacy tree has only 12 routes; `ingest_tokens` appears only as DDL/RLS/purge; modules referenced by `otel-collector.yaml` and tests (`routes/agent.py`, `otlp_bridge`, `otlp_logs`, `sessionizer`) **do not exist** and the tests skip via `importorskip`. Nothing was invented. Question to owner: is the production image built from another source?
* **Known differences:** org purge omits `meeting_stints`, `activity_devices`, `activity_ingest_counters` (legacy gap copied); HEAD on GET answered; no `/docs`; panics not turned into 500 envelope; pydantic JSON/datetime/UUID message approximations.
* **Outstanding:** OTel crates; non-UTC `ROLLUP_TIMEZONE` (D-T1); tests driving the assembled middleware. **Owner decisions:** D-06, D-C1/D-T1. **Status: SOURCE_IMPLEMENTED_UNVALIDATED.**

### 14 ws-gateway
* **Closed this phase (source):** replay Redis-read failure semantics; `normalizeAddr`; request-id/security-headers/CORS middleware in Go order; `/healthz` with `IMAGE_TAG`, `/readyz` 3 s Redis ping; Redis TLS options (`bliss_redis::TlsOptions`, **unverified redis-rs API**); refuse a multi-node Redis URL at startup.
* **Open (documented in `ws-gateway-migration.md`):** Redis Cluster client (`bliss-redis` is single node), HTTP server timeouts, OpenTelemetry, panic recoverer. **Status: SOURCE_IMPLEMENTED_UNVALIDATED.**

### 15 delivery-svc and 16 outbox-redrive
* Independent audit against the Go source: **27 findings, 20 fixed in source, 7 open/accepted** (`ws-gateway-migration.md` (section "Merged record: delivery-svc / outbox-redrive independent audit (inventory entries 15 and 16)")). Major fixes: no tracing subscriber installed (all error logs were discarded); redrive wrote empty outbox entries for invalid base64 (data-integrity); broadcast consumer never reconnected after a Kafka read error; probable compile break (`Arc<RawValue>` needs serde `rc`); outbox bytes differed from Go (compaction/key sort/HTML escaping) which would duplicate entries in a dual run; `-apply` flag form rejected; mistyped `-topic` exited 0; invented `REDIS_CLUSTER_URLS` switch; startup topic check too strict; stuck-consumer signal refresh. Open: group eviction after >5 min Redis outage (needs a `bliss-kafka` consumer option), narrower refusal rule (only WRONGTYPE), OTel/HTTP timeouts/Go runtime metrics, accepted JSON-case differences; 8 MiB / 50,000-recipient push cap inherited.
* **Status: SOURCE_IMPLEMENTED_UNVALIDATED** (both).
