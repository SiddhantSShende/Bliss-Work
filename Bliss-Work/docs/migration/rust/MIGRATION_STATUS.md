# Rust migration status

> **2026-11-23 implementation phase (supersedes the per-service rows below where they conflict).** Programme state: **BLOCKED** — open owner decisions (`OWNER_DECISIONS_REGISTER.md`) and no validation of any kind has been run on this phase's source. All 16 inventory entries now have a recorded disposition; see `INVENTORY_16_COMPLETION_MATRIX.md` (per-entry detail), `MIGRATION_COMPLETION_REPORT.md`, `REMAINING_IMPLEMENTATION_GAPS.md`, `UNVALIDATED_SOURCE_CHANGES.md`, `CROSS_SERVICE_CONTRACT_AUDIT.md`, `NEXT_VALIDATION_PLAN.md`. Phase states used: `SOURCE_IMPLEMENTED_UNVALIDATED`, `SOURCE_COMPLETE_PENDING_REVIEW`, `BLOCKED_BY_OWNER_DECISION`, `RETAINED_NON_RUST_APPROVED` — none is PARITY_VALIDATED, CI_VALIDATED or DEPLOYED, and the earlier ladder evidence below predates this phase and does not cover the new source. This phase's work is in the working copy `/home/blisswork/work/rust-migration-wc` (not merged into the production repo tree, not committed).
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
| 3 | email-worker | 1 | Python | NOT_STARTED | — | non-DB inventory/scaffolding can proceed; `email_consumed` / `mail_transport` ownership remains open; see [D-02 proposal](decisions/D-02-email-notification-tenant-isolation.md) |
| 4 | sticky-svc | 1 | Python | **IMPLEMENTATION_IN_PROGRESS** | — | Rust routes, lifecycle consumer, outbox worker, retention CLI, W3C headers, migration `/migrations` fix; Python invalid UUID claim bug fixed. Live API 7/7 and live JWT 11/11 pass. Stabilized Apache Kafka plus real Postgres/Kafka duplicate-dedup and outbox ack suite passes. Workspace 318/318 pass; check/Clippy pass. Event-capture, deterministic rebalance/failure injection, TLS-SASL/crash recovery, observability, shadow and cutover remain open. Python/schema remain rollback paths. See [sticky-svc migration](sticky-svc-migration.md). **2026-11-20, source only:** stuck-consumer gauges, Instrumentator-compatible HTTP metrics (new `bliss-http-metrics`), ack-delivery/UUID-error/timestamp fidelity fixes and outbox log throttling written; **uncompiled**, so the earlier check/Clippy/test evidence does not cover them. |
| 5 | notification-svc | 2 | Go | NOT_STARTED | — | recipient-keyed cross-org behavior and device-token reassignment need owner answers; see [D-02 proposal](decisions/D-02-email-notification-tenant-isolation.md) |
| 6 | telemetry-svc | 2 | Python | **IMPLEMENTATION_IN_PROGRESS** | — | Added authenticated interval ingestion and settings-read slice, per-user Redis/local rate limit, task attribution and tenant-scoped persistence. Strict Clippy passes; package tests 5/5; isolated PostgreSQL 2/2; isolated Redis rate-limit test 1/1; `bliss-auth` tests 13 passed, 1 live-Redis JWT test ignored; affected task-svc tests 3 passed. Beacon/settings-write, read APIs, Kafka/workers, crypto and live differential remain open. See [telemetry-svc migration](telemetry-svc-migration.md). **2026-11-20, source only:** every legacy HTTP route (settings write, beacon, 3 analytics, 3 timeline) plus the reconciliation engine, the Kafka consumer, sweeper, roller, rollup/prune jobs, meeting sync and org purge, written in `telemetry-svc/src/` with unit and PostgreSQL tests; **never compiled or run**, no differential, no live-broker test; see [report](telemetry-svc-migration.md) **2026-11-23, source only:** HTTP RED metrics (`bliss-http-metrics`, outermost layer) and stuck-consumer gauges (`bliss_kafka::stuck`) wired; desktop sampler, extension ingest-token paths, OpenTelemetry and D-06 limits still open. |
| 7 | integrations-svc | 2 | Python | **IMPLEMENTATION_IN_PROGRESS** | — | OAuth start/callback (state, PKCE, browser-session binding, credential snapshot), Slack/Gmail/Teams provider calls, refresh worker with claim-based race protection, connect/disconnect with provider revocation, internal send with idempotency, outbox publisher, `org.deleted` consumer, retention CLI. **Unit 40/40; real-PostgreSQL/RLS 33/33; live differential vs the real legacy image: 215 steps, 210 identical, 26 accepted differences (D-I1..D-I5), 0 unexpected, Kafka records and every Python-decrypted DB row identical; Kafka/Redis outage and graceful shutdown tested.** **Providers are MOCKED (no real sandbox credentials): real-provider parity NOT demonstrated.** Legacy has no webhook receiver (removed `7add122b`) so no webhook work exists to port. Open: real sandboxes, Docker image build rerun, Prometheus HTTP series, KMS KEK (refused), decisions D-I1..D-I10. See [report](integrations-svc-migration.md) **2026-11-23, source only:** the Prometheus HTTP-series gap is closed in source (`bliss-http-metrics`), the `org.deleted` consumer publishes stuck-consumer gauges, and every service now emits `authz_check_total` (shared `bliss-authz` default observer). A re-read of every legacy route, worker and setting found no further unported workflow (the two unused `*_internal_*` settings are dead in legacy). |
| 8 | task-svc | 2 | Python | **IMPLEMENTATION_IN_PROGRESS** | — | Project/task baseline plus acknowledge/complete/ignore/leave transitions with atomic outbox events and deadline-to-MISSED behavior; Rust package 3/3 and isolated PostgreSQL 2/2 (including FORCE RLS); legacy Python unit 216/216 is not differential evidence; task creation, remaining workflows, Kafka/Redis/crypto integration and live differential parity remain open. See [task-svc migration](task-svc-migration.md). **2026-11-20, source only:** comments, reviews, reassignment, availability, deadline sweeper, schedule list/cancel/reschedule, participants add/withdraw and the internal attribution and delete-by-title routes (plus a messaging-svc client and shared event/validation helpers) written in `task-svc/src/` with unit and PostgreSQL tests, **never compiled or run** (no non-production build host; builds on prod are prohibited), so they do not count toward any status step; see [report](task-svc-migration.md). **Also source only:** Kafka consumer, org purge, outbox worker (shared crate `bliss-outbox-worker`), the five task reads, all project routes and `POST /tasks` for immediate allocation; scheduled/recurring creation held behind D-T1, analytics/export still open **2026-11-23, source only:** HTTP RED metrics and stuck-consumer gauges wired (the 401s of the auth middleware are counted). |
| 9 | messaging-svc | 3 | Go | NOT_STARTED | — | 401 root cause remains unreproduced; source does not implicate crypto; direct Go/Rust crypto interop still required; see [BW2-03 proposal](decisions/BW2-03-messaging-auth-and-crypto.md) |
| 10 | billing-svc | 3 | Python | NOT_STARTED | — | **blocked on D-01** (owner decision); see [recommendation](decisions/D-01-billing-tenant-isolation.md) |
| 11 | ws-gateway (+ delivery-svc, outbox-redrive) | 3 | Go | **delivery-svc and outbox-redrive IMPLEMENTATION_IN_PROGRESS** | — | delivery routing/Redis replay and redrive/parked-record tests pass; real Redis replay pass; real Kafka/cross-node push/WebSocket/rebalance/outage remain open **2026-11-20, source only:** body-bound single-use Ed25519 signed internal push (verifier, replay guard, delivery-svc signer, `ws_push_received_total`) and a peer-role bug fix (`gateway-peer` vs Go's `ws-gateway-peer`) written; **uncompiled**; token renewal, presence snapshots, signalling, `/presence`, `/turn-credentials` and most metrics remain unimplemented; see [report](ws-gateway-migration.md) **2026-11-23, source only:** gateway-side peer push (signed, no unsigned fallback), signalling/call relay, the `authz:changed` Redis pub/sub watcher, an ordered per-connection worker for hello/renewal/relay, token renewal, batched presence transitions with grace, broadcast/routed mode, revoke wiring and the missing `ws_*` series written; **never compiled or run, no differential**; production refusal kept |
| 12 | auth-svc | 4 | Python | NOT_STARTED | — | last; JWT `aud` decision, D-04 |
| 13 | region-bridge | — | Go | NOT_STARTED | — | **owner decision required** (migrate vs retire); repository proves opt-in capability, not active production use; see [disposition proposal](decisions/region-bridge-disposition.md) |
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
| `cargo deny check` | not rerun after `rdkafka`; supply-chain policy entries remain in [owner-decisions](owner-decisions.md) (D-08, D-09) | `deny.toml` |
| `cargo audit` (via `tools/dev/audit.sh`) | passes; the lock-file-only ignores are re-verified against the build graph on every run | |
| Live suites | Kafka 9/9, Redis 6/6, authz 6/6 (5,336 cases), auth 1/1 (1,238 cases) + 6 fetcher + 1 JWKS-scenario, Postgres 10+7+2+13 | [evidence/phase0/](evidence/phase0/) |
| System parity, sticky-relay | plain 26/26, outage 9/9 | [evidence/sticky-relay/](evidence/sticky-relay/) |
| GitHub Actions | **never executed** (workflow now has `checks`, `doc-converter`, `shared-crates` (+ Kafka/Redis/authz live suites), `sticky-relay` (build both images, system parity plain + outage)) | `.github/workflows/rust-services.yml` |

Honest caveats on "local = CI": the workflow's jobs call the same scripts, but they have not run on GitHub runners (cold caches, Docker Hub pulls of `apache/kafka:3.9.0`, `redis:7-alpine`, `python:3.13-slim`, runner resource limits). The live-suite scripts now pre-build on the default network and run offline on the internal one so a cold cache works; that path is unproven off this machine.

## Owner decisions

See [owner-decisions.md](owner-decisions.md) for the exact open questions (D-01/D-02 questions 1 to 12, and D-03 to D-09). Summary:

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

* `cargo_workspace_design.md` places the workspace at `rust/` with `apps/` and `crates/`; the brief requires `rust-services/` with services as direct children. **The brief was followed.**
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

