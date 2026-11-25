# TEST_COVERAGE_AND_EVIDENCE

What tests exist, whether any execution evidence exists, and which source revision that evidence covers.

Provenance: audit 2026-11-24; target `/home/blisswork/work/rust-migration-wc/Bliss-Work/` (source manifest `AUDIT_SOURCE_MANIFEST.sha256`); legacy git HEAD `63ecf26b`. Read-only; nothing compiled or executed. Section text below was produced by independent per-entry auditors and spot-verified by the lead (Cargo.lock, `ssl.minimum.tls.version`, SIGTERM handling, captcha route absence, lettre absence were re-checked directly). Paths are relative to `Bliss-Work/` of the working copy unless absolute. `R/` = `rust-services/<svc>`, `G/` = legacy Go service dir.

---
# Summary

* **Executed successfully, on a revision that no longer exists unchanged:** shared crates (`bliss-crypto`, `bliss-db`, `bliss-error`, `bliss-config`, `bliss-observability`, `bliss-internal-auth`, `bliss-redis`, `bliss-authz`, `bliss-auth`, `bliss-kafka`), tools, doc-converter, sticky-relay, integrations-svc differential — all dated 2026-11-17/18 (`docs/migration/rust/evidence/**`, file mtimes = freeze). `bliss-kafka` (producer/partitioner), `bliss-redis` (TLS), `bliss-outbox-worker` changed afterwards and were never recompiled; `bliss-authz`/`bliss-auth` live tests depend on the changed `bliss-redis`.
* **Written, never run:** every service source added/changed on 2026-11-23 — auth (98+2 tests, no `tests/`), billing (50+5), email-worker (46+35), notification (33+8), messaging (165+3, **no DB/Redis/Kafka suite**; legacy has 102 DB test files), task (96+37), telemetry (99+27), ws-gateway (184+29), sticky-svc (22+5), plus `bliss-http-metrics`, `bliss-outbox`, `bliss-outbox-worker`.
* **Skipped by design:** 134 `#[ignore]` tests, 87 of which need a throwaway PostgreSQL (`tests/run-postgres-tests.sh`).
* **Blocked by missing infrastructure:** no dev host with Rust has been used; the prod host must not build (Kafka disk-full incident 2026-11-20). Real-provider (Google/Microsoft/Slack/FCM/Razorpay/LiveKit), Vault, S3, SMTP and NATS tests do not exist.
* **Blocked by owner decision:** D-T1 resolver differential (task/messaging/telemetry), D-01 RLS suite, D-06 bucket compatibility, BW2-03 crypto corpus, KMS, region-bridge.
* **Missing entirely:** HTTP-level assembled-stack tests for most services (billing `tower`/`http-body-util` dev-deps absent), WebSocket tests, security tests (JWT forgery/CSRF/replay), failure-recovery and concurrency tests for outbox single-drainer, refresh-reuse matrix, broker outage; Docker builds for 10 of 12 services; CI has never run on GitHub and its `checks` job would fail today (lock, `frames.rs:138` `.expect`, `audit.sh`, email-worker `--all-features`).
* **Historical claims in docs without artifact (DOC-ONLY):** ws-gateway "cargo check/test/clippy/docker/container smoke PASS (9 gateway lib tests, 5 binary tests)" (`ws-gateway-migration.md:116-136`), sticky-svc gate tables (316 tests, 7-scenario live matrix, 11/11 JWT parity), task-svc/telemetry "History" lines, `UNVALIDATED_SOURCE_CHANGES.md:5` "static lock check 0 problems" (contradicted by the lock).
* **Evidence binding rule applied:** an artifact was treated as covering a source file only if the artifact predates no later edit of that file; evidence files record no source hashes anywhere, so *none* is cryptographically bound to a revision.

---


## 5. Test inventory (static counts; `#[test]` / async `#[tokio|sqlx::test]` / `#[ignore]`)

| Member | tests | async | ignore | tests/ files | run-*.sh | Execution evidence (date; covers rev?) |
|---|---|---|---|---|---|---|
| bliss-crypto | 31 | 47 | 1 | 5 | interop | OK 11-17/18 (real Python both ways, real PG8) |
| bliss-db | 12 | 20 | 0 | 4 | run-db-tests | OK 11-17 + rerun 11-18 (PG17) |
| bliss-error | 6 | 4 | 0 | 2 | — | OK 11-18 |
| bliss-config | 17 | 0 | 0 | 1 | — | OK 11-18 |
| bliss-observability | 20 | 1 | 0 | 1 | — | OK 11-18 |
| bliss-http-metrics | 7 | 0 | 0 | 0 | — | **Written-never-run** |
| bliss-kafka | 15 | 9 | 10 | 2 | run-broker | OK 11-18 **pre-rdkafka** (stale); TLS/rebalance never |
| bliss-internal-auth | 3 | 0 | 0 | 1 | — | OK 11-18 |
| bliss-redis | 0 | 6 | 7 | 1 | run-redis | 6 live OK 11-18; source since changed |
| bliss-authz | 3 | 5 | 2 | 1 | run-live | OK 11-18 (depends on changed bliss-redis) |
| bliss-auth | 3 | 11 | 1 | 3 | run-live | OK 11-18 (same) |
| bliss-outbox | 3 | 0 | 0 | 0 | — | **Written-never-run**; no DB test |
| bliss-outbox-worker | 2 | 0 | 0 | 0 | — | **Written-never-run** |
| doc-converter | 41 | 14 | 0 | 1 | 3 parity | OK (evidence/doc-converter 2026-11-17; docker sandbox, parity) |
| sticky-relay | 21 | 12 | 0 | 2 | system-parity | OK 11-18 plain 26/26 + outage 9/9, **pre-rdkafka** |
| sticky-svc | 22 | 5 | 3 | 3 | pg, redis, kafka, differential | Written-never-run (no evidence file) |
| task-svc | 96 | 37 | 35 | 11 | pg | Written-never-run |
| integrations-svc | 41 | 38 | 33 | 6 | pg, differential | differential 16 scenarios/215 steps, 0 unexpected (undated; 26 "accepted"); PG suite no evidence |
| ws-gateway | 184 | 29 | 2 | 1 | redis | Written-never-run |
| telemetry-svc | 99 | 27 | 22 | 7 | pg, redis | Written-never-run |
| auth-svc | 98 | 2 | 0 | 0 | — | Written-never-run; no integration suite |
| billing-svc | 50 | 5 | 6 | 1 | pg | Written-never-run |
| email-worker | 46 | 35 | 5 | 1 | pg | Written-never-run |
| notification-svc | 33 | 8 | 7 | 2 | pg | Written-never-run |
| messaging-svc | 165 | 3 | 0 | 1 | — | Written-never-run; no DB/Redis/Kafka suite |
| tools (4) | 38 | 16 | 0 | 0 | — | OK 11-18 (`workspace-tests.txt`) |
Totals (grep): 1,056 `#[test]`, 334 async tests, 134 `#[ignore]` (87 "requires isolated throwaway PostgreSQL; use tests/run-postgres-tests.sh").
Evidence dir contents (`docs/migration/rust/evidence/`): `phase0/` (8 files 2026-11-17/18), `doc-converter/` (2026-11-17), `sticky-relay/` (system parity), `integrations-svc/differential/`. All files carry the freeze mtime. Last whole-workspace run: 2026-11-18 (`MIGRATION_STATUS.md`: 316 passed, 21 ignored, **18 workspace packages**; workspace is now 29 members, ~69k new lines uncompiled). `cargo metadata … 18 packages`/"`cargo check --workspace` PASS" therefore does not cover any of auth, billing, email-worker, messaging, notification, and not the post-11-18 changes to the other services.
Categories at workspace level: unit (partly OK, stale), integration/db/rls (shared crates OK 11-17/18; services never run), redis (crates OK; services never), kafka (stale), http/ws (none run), security (kafkaauth matrix stale), differential (integrations only; sticky-svc script exists, no evidence), failure/concurrency (outage parity relay only), docker (2 images), CI (never).

---

# Per-entry test and evidence status

## Entry 1 — auth-svc

### Test & evidence status
| Category | Status |
|---|---|
| unit | Written-never-run: 100 inline tests (keys round-trip vs `bliss_auth::jwt::decode`, TOTP RFC vectors, audit hash, rate-limit table, origin/CORS, state machine, archive chain) — no run log |
| integration / db / rls | Missing (no `tests/`, no `run-postgres-tests.sh` for auth-svc) |
| redis | Missing for auth-svc (shared `bliss-redis`/`bliss-authz` live tests exist, evidence/phase0 2026-11-18, predates auth-svc) |
| kafka | Missing for auth-svc (shared `bliss-kafka` broker test only; murmur2 vectors = Python port, Rust unrun per `UNVALIDATED_SOURCE_CHANGES.md:29`) |
| http / ws | Missing |
| security | Missing (no JWT-forgery, CSRF, lockout, replay tests executed) |
| differential / parity vs legacy | Missing (no `.parity-out`; `docs` list parity tests as remaining work #1) |
| failure / concurrency | Missing (refresh-reuse matrix, outbox single-drainer, authz propagation 503 untested) |
| docker | Written-never-built (`Dockerfile`) |
| CI | No auth-svc job; workspace `--locked` jobs cannot pass given F-auth-02 |


## Entry 2 — billing-svc

### Test & evidence status
| Category | Status |
|---|---|
| unit | Written-never-run (50 `#[test]` in 19 files) |
| integration/db | Written-never-run (`tests/postgres.rs`, 5 `#[ignore]`; runner script `tests/run-postgres-tests.sh` never executed) |
| rls | Missing (no policies exist; phase0 evidence shows 0 policies) |
| redis | Missing |
| kafka | Missing (no outbox/partitioner test in this crate; shared-crate evidence stale, see cross-cutting) |
| http | Missing |
| ws | n/a |
| security | Missing (no HMAC, internal-token, auth-order test over HTTP) |
| differential | Missing (no billing entry in `tools/parity-runner`/`golden-capture` or `evidence/`) |
| failure/concurrency | Missing (advisory-lock interlock with a Python replica untested) |
| docker/CI | Missing (image never built; no workflow job) |


## Entry 3 — Entry #3 doc-converter (Python, stdlib http.server)

### Test & evidence status
| category | status |
|---|---|
| unit | Executed OK 2026-11-17/18 (45 pass); same 45 names exist now; build inputs changed since |
| integration (hermetic http) | Executed OK 11-17/18 (10 pass); same caveat |
| http/differential vs Python | Executed OK 11-17 (control 62/62; live 62/62; golden 62/62; original Python suite 15/15) |
| security (container sandbox) | Executed OK 11-17 (18/18) |
| failure/concurrency | busy 503, timeout, output cap scenarios executed 11-17 |
| zip fuzz / canary | Missing |
| docker | image built 11-17 (762 MB); not rebuilt since |
| CI | Written, never run on GitHub |


## Entry 4 — email-worker

### Test & evidence status
| Category | Status |
|---|---|
| unit | Written-never-run (77) |
| integration/db | Written-never-run (`tests/postgres.rs`, 4 `#[ignore]`) |
| rls | n/a (no policies; migration apply evidence only, 2026-11-17, phase0) |
| redis / kafka / smtp | Missing (fakes only) |
| http | n/a |
| security | Partial unit (DLQ scrub, header safety) never run |
| differential | Missing (templates, claim semantics) |
| docker/CI | Missing; image would fail at start |


## Entry 6 — Entry #6 integrations-svc (Python/FastAPI)

### Test & evidence status
| category | status |
|---|---|
| unit (src) | Written-never-run for post-freeze edits (about 40 unit tests across modules) |
| postgres/lifecycle/delivery/oauth_flow (tests/*.rs, 33 `#[ignore]`d) | Written; earlier execution DOC-ONLY (no artifact) |
| differential vs legacy | Executed OK 2026-11-20 (mock providers, 215 steps, 0 unexpected); stale vs current source |
| security/webhook | N/A (no webhooks) |
| real-provider (Google/Microsoft/Slack) | Missing |
| KMS/Vault | Written (mock) in shared crate; never run against Vault; not wired here |
| CI | no integrations job |


## Entry 7 — messaging-svc

### Test & evidence status

| Category | Status |
|---|---|
| unit | Written-never-run: 168 inline `#[test]`/`#[tokio::test]` across 45 files (e.g. `media.rs`, `livekit.rs`, `recurrence.rs`, `events.rs`, `purge.rs`, `consumer.rs`, `config.rs`) + `tests/contract.rs` (3 tests). Zero execution logs. |
| integration / db / rls | Missing: no PostgreSQL-backed tests (doc `messaging-svc-migration.md` s7: "No PostgreSQL-backed (`#[ignore]`) tests were written"); legacy has 102 `*_db_test.go` incl. RLS (`calls_rls_test.go`), concurrency (`rotate_dek_concurrency_db_test.go`), outbox, consumer, idempotency |
| redis | Missing (no Rust redis test for the name cache; `evidence/redis-live-tests.txt` in `phase0` covers shared `bliss-redis`, not this service) |
| kafka | Missing for this service (`evidence/phase0/kafka-broker-tests.txt` is about the shared crate; evidence dated before the 2026-11-23 messaging sources and not for this crate) |
| http | Written-never-run: unit-level handler helpers only; no router-level test |
| ws | n/a |
| security | Missing (no JWT/internal-token/webhook test beyond `livekit.rs` and `auth.rs` unit tests) |
| differential | Missing: legacy-vs-Rust differential for messaging never run (`REMAINING_IMPLEMENTATION_GAPS.md:11`, matrix row 7); `.parity-out` does not exist |
| failure / concurrency | Missing (no outbox-failure, consumer-retry, DEK-race, sweeper-concurrency test) |
| docker | Written-never-built (`R/Dockerfile` header: "written without a build; never built") |
| CI | Configured workspace-wide (`.github/workflows/rust-services.yml`: clippy `-D warnings`, `cargo test --workspace`); no run record for this crate |
| Evidence/source revision | None. Every messaging source file mtime is 2026-11-23 08:31-09:33Z; `Cargo.lock` 09:33:22Z. The newest evidence directories (`doc-converter`, `integrations-svc`, `sticky-relay`, `phase0`) do not cover messaging-svc source and, by mtime ordering, predate or ignore it. Nothing transfers. |


## Entry 8 — notification-svc

### Test & evidence status
| Category | Status |
|---|---|
| unit | Written-never-run (35 `#[test]` in 11 files: api 7, push 5, text 4, gojson 4 ...) |
| integration/db | Written-never-run (`tests/postgres.rs`, 6 `#[ignore]`; common/mod.rs) incl. device-token move, org purge, cross-org read after switch, poison isolation |
| rls | n/a (no policies). Not even in the phase0 migrations evidence |
| kafka | Missing (batch/seek/DLQ loop untested against a broker) |
| http | Partial unit (`api.rs` 7 tests, using `tower`/`http-body-util` dev-deps) never run |
| security | Missing |
| differential | Missing (no notification entry in parity tooling or `evidence/`) |
| docker/CI | Missing |
Legacy: ~87 Go test funcs.


## Entry 10 — Entry #10 sticky-relay (Go to Rust)

### Test & evidence status
| category | status |
|---|---|
| unit/oracle (planner, event bytes, partition, RFC3339, HTTP client) | Executed OK 2026-11-18 (17 + 7); sources unchanged since freeze; partition test goes through bliss-kafka `hash_partition` which was edited in the same file |
| sweep loop | Executed OK 11-18 (9) |
| kafka broker (shared crate) | Executed OK 11-18T06:13Z (9/9); producer edited since |
| system parity vs Go | Executed OK 11-18 (26/26 plain, 9/9 outage); client unrecorded |
| TLS/SASL_SSL | Missing |
| CI | Written, never run |
| shadow (`DRY_RUN` cycle) | Missing |


## Entry 11 — Entry #11 sticky-svc (Python/FastAPI)

### Test & evidence status
| category | status |
|---|---|
| unit (src) | Written-never-run since edits (23 unit tests; earlier "10 pass" claim is pre-change and DOC-ONLY) |
| postgres / rls / kafka / redis (tests/*.rs + run-*.sh) | Written; earlier runs DOC-ONLY; ignored by default |
| http differential (tests/differential) | Written; no artifacts |
| security / failure / concurrency | Missing or DOC-ONLY |
| docker | image build DOC-ONLY (phase-2 era) |
| CI | no sticky-svc job |


## Entry 12 — task-svc

### Test & evidence status
| Category | Status |
|---|---|
| unit | Written-never-run (99 in `src/`: calendar, deadline_rules, deferred, validate, middleware, config, create, export, analytics...) |
| integration (PG) | Written-never-run, all `#[ignore]` (postgres, comments, reassign, availability, deadlines, schedules, analytics_export, participants, internal, consumer) via `tests/run-postgres-tests.sh` |
| db / rls | Written-never-run (`tests/postgres.rs` FORCE RLS; comments RLS). Migration-runner FORCE evidence exists for an older bliss-db revision (`evidence/phase0/postgres-suites.txt`) |
| redis | Missing (limiter has an in-process unit test only) |
| kafka | Missing (no broker test; consumer logic tested through PG handler tests only) |
| http (assembled stack) | Missing |
| ws | n/a |
| security | Missing as a category (internal token and cross-org tests exist inside PG tests, unrun) |
| differential / golden / parity runner | Missing for task-svc (tools exist in `rust-services/tools/` but no task-svc fixtures) |
| failure / concurrency | Written-never-run (`deadlines.rs`: four racing sweepers; `reassign.rs`: double click) |
| docker | Missing (image never built at this revision; older image build claimed in docs) |
| CI | Workspace `checks` only, never executed on GitHub |
Evidence date vs source: the only execution evidence is dated 2026-11-17/18 and covers shared crates / the migration runner; every task-svc source file under audit has mtime 2026-11-23 05:33–08:37Z (newer), so none of it transfers.


## Entry 13 — telemetry-svc

### Test & evidence status
| Category | Status |
|---|---|
| unit | Written-never-run (105 in `src/`: trace, ratelimit, http_layer, interval_wire, config, validate, reconcile ...) |
| integration PG | Written-never-run, `#[ignore]` (postgres, settings, beacon, analytics, timeline, consumer) |
| rls | Written-never-run (`tests/postgres.rs`); migration-runner FORCE evidence dated before the current code |
| redis | Written-never-run (limiter test moved into `ratelimit.rs`, `run-redis-tests.sh`) |
| kafka | Missing (consumer test is PG-level only) |
| http (assembled) | Missing — the doc admits it |
| security / differential / golden | Missing |
| failure / concurrency | partial: `tests/consumer.rs` poison-row isolation written, unrun |
| docker / CI | Missing / workspace checks only; audit step expected RED (F-telem-03) |
Earlier compiled slice (intervals ingest, settings read, 60/min limiter; "cargo check, clippy, 5 unit tests, PG/Redis runs passing") is described in `telemetry-svc-migration.md:186-189`; no log of it is in the repo evidence directory and the code has since changed substantially — treat as no evidence.


## Entry 14 — ws-gateway

### Test & evidence status
| Category | Status |
|---|---|
| unit | Written-never-run for current source (213 tests; frames 21, signalling 17, contract 18, renew 14, presence_service 13, router 13, push 10, peer 10, ...) |
| integration (Redis) | Written-never-run: `tests/redis.rs` 2 `#[ignore]` tests + `tests/run-redis-tests.sh` (uses docker; not run by me). Doc claims 1/1 PASS for an older revision, no artifact |
| http / ws | Written-never-run: `bin/ws-gateway.rs` tests (8 `#[tokio::test]`, local JWKS + tokio-tungstenite). Doc claims "5 binary tests passed" for an older revision, no artifact |
| db / rls | n/a (no DB) |
| kafka | Missing (no broker test for fanout/revoke/route consumers) |
| security | Partial unit tests (push.rs replay/downgrade, origin) never run |
| differential Go/Rust | Missing (doc admits none) |
| failure/concurrency/docker/CI | Missing; CI workflow untracked and workspace-wide; docker build claim in docs has no artifact |
Evidence dirs searched: `docs/migration/rust/evidence/{doc-converter,integrations-svc,phase0,sticky-relay}` - none mentions ws-gateway/delivery/redrive. Source mtimes: bin and most modules stamped 2026-11-23 05:33:25 (freeze copy time), router/park/contract/metrics/pushclient/fanout/delivery/route_consumer 08:17-08:19, Cargo.lock 09:33. Any older run predates all of these.


## Entry 15 — delivery-svc

### Test & evidence
Unit tests in router (13), park (8), pushclient (3), contract (18), delivery (2), route_consumer (2), fanout (5), retrier (2), commit_tracker (5): Written-never-run. Kafka/rebalance/outage/parking: Missing. Redis pipeline partial-failure: Written-never-run (`tests/redis.rs`). Differential vs Go: Missing. No artifact in `docs/migration/rust/evidence/`.


## Entry 16 — outbox-redrive

### Test & evidence
Unit: `redrive.rs` 4 tests (classify/report), `park.rs` decode refusal tests incl. invalid base64 (`park.rs:290`), `normalize_args` test. Written-never-run. Integration (real Kafka + Redis redrive, crash recovery, replay order): Missing. Dry-run/apply against real topic: Missing. No artifacts.
