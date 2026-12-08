# Performance profiling, benchmarks and bottleneck register

## Purpose

One place for the **measurements, profiling findings, remaining bottlenecks and instrumentation gaps** produced by the
2026-11-30 performance root-cause audit and the later bottleneck-remediation / Phase 3, 5 and 6 passes. It answers: what was
actually measured (and how), what is still a problem, what is only a source-level suspicion, and what must be measured next.

It deliberately does **not** repeat what the authoritative documents already say. Read those first:

- [`../PERFORMANCE_REMEDIATION_STATUS.md`](../PERFORMANCE_REMEDIATION_STATUS.md) — the Phases 0–5.10 status (Go connection-pool starvation
  fix, `GOMAXPROCS`/sticky-relay CPU observations, the unresolved `/auth/me` p99 spike, tracing/cAdvisor/Prometheus activation gates).
- [`../architecture/REDIS_AND_SCALABILITY.md`](../architecture/REDIS_AND_SCALABILITY.md) — Redis topology, replay-outbox sizing model
  (600 B/entry, 40K-user projection), reconnect-storm measurement, `RedisRejectingWrites` alert defect.
- Sibling documents that own the topics only touched here: [`../architecture/OUTBOX_AND_EVENT_PUBLISHING.md`](../architecture/OUTBOX_AND_EVENT_PUBLISHING.md)
  (outbox leasing, fencing, Kafka publish), [`../architecture/WEBSOCKET_ARCHITECTURE.md`](../architecture/WEBSOCKET_ARCHITECTURE.md)
  (gateway, fan-out, replay), [`../architecture/AUTHENTICATION_AND_SESSION_MANAGEMENT.md`](../architecture/AUTHENTICATION_AND_SESSION_MANAGEMENT.md)
  (Argon2, authz publisher), [`../architecture/FRONTEND_LOADING_AND_NAVIGATION.md`](../architecture/FRONTEND_LOADING_AND_NAVIGATION.md)
  (frontend/desktop), [`../operations/DEPLOYMENT_AND_INFRASTRUCTURE.md`](../operations/DEPLOYMENT_AND_INFRASTRUCTURE.md) (Docker/VM resources),
  [`../OBSERVABILITY-ALERTS.md`](../OBSERVABILITY-ALERTS.md) (alert rules).

## Scope

PostgreSQL, Redis and the Kafka/outbox hand-off (brief). Cross-cutting: measurement method, before/after tables, ranked remaining
bottlenecks, regression-test and instrumentation-gap registers, open optimization backlog. Mobile applications were excluded from every
source pass.

**Status vocabulary** used below: Implemented / verified · Implemented / unverified · Deployed · Proposed · Rejected · Deferred ·
**Blocked** · **Not implemented** · **Unknown**. "CURRENT" = still a live problem; "HISTORICAL" = fixed, refuted or superseded (kept so
nobody re-investigates it). Nothing in this document is stated as **Deployed** unless the cited source says so; none of the work
described here was proven deployed.

---

## 1. Measurement environment and method caveats

### 1.1 What was and was not measurable

| Question | Answer |
|---|---|
| Production / staging p50/p95/p99, CPU, RSS, pool wait, Kafka lag, Redis latency, WebSocket fan-out, browser long tasks | **Never collected** in any pass covered here. No source claims a production latency, throughput, CPU or RAM improvement. |
| Rust vs Go/Python latency comparison | **Not possible / unsound.** Two deploy paths select different implementation families (PERF-01, section 2.1), so even a production measurement would not identify which implementation ran. No cross-implementation latency data exists. |
| Is Rust compilation/profile the cause of slowness? | **No evidence.** The 2026-11-30 audit: `cargo check --workspace --all-targets` passes, 1,427 Rust tests passed, release profile `lto = "thin"`, `codegen-units = 4`, stripped symbols (`rust-services/Cargo.toml`). The dominant waits are architectural (locks/transactions held across network I/O, N+1 statements, cache amplification). |
| Source-derived counts | Labelled "source-derived" by the audit (e.g. ~3 statements per assignee, ~1,500 for a 500-assignee request). They follow from code, not from tracing. |
| Mobile | Excluded in every pass. |
| OAuth-dependent (Microsoft/Google) integration tests | **Blocked — OAuth credentials pending.** Must not block unrelated optimization. |

### 1.2 Hardware and environments behind the numbers

| Result family | Environment | Real or synthetic |
|---|---|---|
| Synthetic SQL before/after (task participants, channel members) | Isolated PostgreSQL **17.11** container, **1 CPU-thread client, 5-second `pgbench` interval**, unlogged tables | **Synthetic reference** of the old per-row pattern vs the new set-based statement. Excludes routing, authz, RLS context, crypto, event construction, pooled connection acquisition. Not a production measurement. |
| Kafka publish throughput | Isolated **Kafka 3.9.0 KRaft single node**, topic `bk-test`, 6 partitions, 100-byte payloads, 40 distinct keys, PLAINTEXT, Rust `bliss-kafka` producer with `acks=all` + idempotence | Real broker, **Rust producer only**; the Python task-svc path was not benchmarked. Host CPU/RAM not recorded. |
| Redis micro-benchmarks | Isolated Redis **7.4-alpine**, `--save "" --appendonly no`, single node, 100-byte payloads | Real server, not production configuration (production has AOF on; see the Redis doc). Client RTT-bound (about 130 us per single command), so single-command rates describe the harness round trip as much as Redis. |
| Correctness suites (PostgreSQL / Kafka / Redis) | Throwaway containers on the production-class VM | Not resource measurements; the VM has been powered off by the hypervisor under parallel heavy jobs, so jobs run one at a time behind a MemAvailable guard (>= 12 GiB; see the Redis-live / SCRAM re-run gap in section 5). |
| Historical load-test artifacts (`loadtest/pprof_profiles`, `loadtest/results_prodlimits`) | Earlier sandbox runs; run metadata and code revision insufficient | **Historical only**; see 3.4 for the conflict about citing them. |
| Production VM | One host: `docker-compose.prod.yml` single Postgres, single Redis, single Kafka broker (RF=1), single ws-gateway, single LiveKit SFU | The only real environment; read-only inspection is the only sanctioned access from audit sessions. |

### 1.3 Ground rules inherited by every item below

- No optimization is accepted without before/after measurements, regression tests, ordering guarantees and security/RLS verification
  (never disable RLS to measure; compare plans with RLS enabled).
- Do not infer improvement from isolated micro-benchmarks. Never add concurrency to transaction-bound or ordered paths without
  preserving per-key order.
- Never claim "Deployed" from a source pass that did not query the running fleet.
- k6 / WebSocket load tools may only target a stack owned by the test operator. The Phase 6B WebSocket test compose once mounted the
  **production** signing key; it was replaced with a static JWKS and a throwaway key (a lesson, not a procedure: never mint test tokens
  with `./keys`).

---

## 2. Per-component findings

Each finding: observation, evidence (number + method + date), remediation status, CURRENT / HISTORICAL.

### 2.1 Deployment ambiguity (precondition for every comparison)

| Finding | Evidence | Status | State |
|---|---|---|---|
| **PERF-01** Host-build `make prod-deploy` and registry/preloaded release deploys select different implementation families. Six services (doc-converter, integrations-svc, telemetry-svc, sticky-svc, sticky-relay, email-worker) default to Rust on the host-build path but to legacy on the registry path (`scripts/ci/deploy-release.sh`); seven (auth, billing, task, notification, messaging, ws-gateway, graph-gw) are approved legacy exceptions (`docs/migration/rust/RUST_APPROVED_EXCEPTIONS.txt`). The host-build path refuses a dirty worktree unless `DEPLOY_ALLOW_DIRTY=1`; at audit start (2026-11-30) the tree had 121 modified, 69 untracked, 1 deleted file. | Static Makefile/Compose/release-script inspection, 2026-11-30. The only verification was a deployment path matrix; no fleet digest was read. | **Implemented / unverified** (documented, no protected state changed) | **CURRENT** — the live implementation/digest matrix is unknown until an authorized runtime check. |

### 2.2 PostgreSQL

**Instrumentation that exists** (not new here): Python pool capacity/acquire-duration/timeouts
(`services/shared/db_pool_metrics/db_pool_metrics.py`); Rust pool gauges + acquisition timing (`rust-services/crates/bliss-db/src/pool.rs`);
Go pgx pool gauges (`services/messaging-svc/cmd/server/main.go`). **Added in Phase 3:** Rust transaction lifetime and outcome metrics
`db_transaction_duration_seconds{service,pool}` and `db_transactions_total{service,pool,outcome=commit|rollback}`, attached through
`Tx::on_settle` (one monotonic-clock read, no polling, bounded labels). Names confirmed in `pool.rs`. Verification: `bliss-db` unit tests
10 passed, fmt + strict Clippy passed. **Overhead of the hook was never benchmarked** (not claimed to be zero). Status:
**Implemented / verified (unit)**, not deployed, no live series.

| # | Finding | Evidence | Remediation status | State |
|---|---|---|---|---|
| P1 | **Connection budget multiplied by replicas.** Six Python services use `pool_size=5, max_overflow=5` (10 backends); messaging-svc pgx pools primary 10 / replica 5, notification-svc 10. At two replicas the compose arithmetic is 6 services x 10 x 2 = 120 + email-worker 8 = **128 of `max_connections=200`**, no pooler (`docker-compose.prod.yml` header comment). Past about 4 replicas per service pgbouncer is needed rather than a larger `max_connections`. History: pools once summed to 121 against a Postgres that allowed 97 and surfaced as blanket 500s (`services/auth-svc/app/db.py`). | Configuration-confirmed (source). **Pool wait and utilisation never measured.** | Pools not resized; metrics exist but unscraped in this context | **CURRENT risk** (unmeasured). Long transactions consume a large share of the budget. |
| P2 | **Task assignee N+1** (`task-svc/app/routes/participants.py`): one insert + one DB-clock read + one outbox insert per added user; max batch 500, so ~1,500 statements (source-derived). | Synthetic benchmark (3.1). Real task-svc PostgreSQL participant integration suite passed on 17.11 (duplicate/channel overlap, channel-origin payload metadata, attachment, inaccessible-channel authorization, late-join fan-out, empty and stranger requests). | **Implemented / verified (correctness) + synthetic benchmark.** One `unnest(uuid[])` insert, returned ids re-ordered to request order, one executemany for outbox payloads. Still one transaction, `ON CONFLICT` idempotent. App-level latency not measured. | **HISTORICAL for the insert loop.** Still open: the per-assignee DB-clock read and "~3 statements" wording applied to the old loop; the post-commit messaging sync and the messaging HTTP calls inside the transaction (P5) remain. |
| P3 | **Channel creation seed members**: one insert per member in the creation transaction (the source also records a "2,000-statement path" for large seeds, `services/messaging-svc/internal/store/channels.go`). | Synthetic benchmark (3.2). Six focused Go store tests passed on PostgreSQL 17.11 with RLS-enforcing role properties. `CreateChannel` still commits one transaction; `ON CONFLICT (channel_id, user_id) DO NOTHING` preserves duplicate idempotency. | **Implemented / verified (correctness) + synthetic benchmark.** Creator inserted as `owner`, others `member`, single `unnest` statement. `AddChannelMembers` was already set-based. | **HISTORICAL** (fixed in source; not deployed-verified). |
| P4 | **File-audit** dedup/chain/clock reads: ~5 statements per event, cap 100 events (PERF-14, source-derived). | Source inspection only. | **Not implemented** (backlog DB-2). Must preserve advisory-lock chain semantics. | **CURRENT** (confirmed pattern, unmeasured). |
| P5 | **External messaging HTTP inside task DB transactions**: `task-svc` derived title/project (`create.rs`) and channel linking call messaging-svc with a 5 s timeout while the transaction is open; up to 5 s per call, one call per channel (PERF-10). | Source inspection. | **Not implemented** (backlog RS-4). | **CURRENT** (confirmed pattern, unmeasured). |
| P6 | **Auth membership roles**: repeated per-membership role lookups where a `roles_by_user_id` helper exists (PERF-15). | Source inspection. | **Not implemented** (backlog DB-3). | **CURRENT** (suspected N+1; needs statement-count capture). |
| P7 | **Missing/ineffective indexes** — *suspected, unmeasured*: leading-wildcard admin `ILIKE '%...%'` (`auth-svc/src/admin_reads.rs`), workspace `strpos`, channel roster ordering (`messaging-svc/src/store/channel_moderation.rs`), billing counts, call-list CTE/window query (`messaging-svc/src/store/calls.rs`). | No `EXPLAIN (ANALYZE, BUFFERS)` was run: no representative isolated dataset, no `pg_stat_statements` sample. | **Blocked** (needs fixture). **No index was added.** | **CURRENT unknown** — do not add indexes without a plan. |
| P8 | **RLS overhead** | Concern only; never compared. | Plans must be compared with RLS enabled. | **Unknown** |
| P9 | **Go pgx pools have no server-side `statement_timeout`** (PERF-23). | Grep of `services/*/internal` and `services/*/cmd` Go sources for `statement_timeout` found no match on 2026-12-04. | **Not implemented** (backlog DB-4). | **CURRENT** |
| P10 | **Migration numbering duplicates** ("PERF-09 duplicates", DB-6) | Source notes only; migration validation passed for nine migration directories and the checksum registry tests (2 passed) pass. | Renumber only with ledger compatibility. | **Unknown / low** |
| P11 | **Outbox transaction-across-publish** (PERF-02) | See 2.4. | | |

Historical, closed: Go decrypt-inside-transaction connection starvation in messaging-svc (see the status document, Appendix A).

### 2.3 Redis

Capacity model, record-size options, reconnect-storm figures (to 20K concurrent), wasted-write rate (226 of 255) and the
`noeviction` failure semantics live in the Redis architecture document. **New or contradicting content only:**

| # | Finding | Evidence | Status | State |
|---|---|---|---|---|
| R1 | Micro-benchmark rates (table 3.3): single SET about 7.6k ops/s, GET about 7.2k, MGET(100) 119k, pipeline 127.5k, ZADD+trim 2.9k, ZRANGEBYSCORE 1.7k; 20k keys = 4.75 MB. | Isolated Redis 7.4, method in 1.2. Two real-Redis functional tests passed (replay append/read + presence lookup; pipelined outbox append with exact failed-recipient reporting). | **Implemented / verified (tests)**; benchmark numbers are harness-bound. | Informational. The takeaway holds: batching (pipeline/MGET) is about 15-18x single commands; ZSET append+trim costs about 2.6x a plain SET. |
| R2 | **Command amplification outside ws-gateway** (audit, source-derived): auth rate limiter 1-3 commands per request (a Lua helper exists but is not used on that path); suspended-org keyspace `SCAN` every 1 s / 2 s; billing mutations also `SCAN` stale org keys. | Source inspection 2026-11-30. | **Not implemented.** | **CURRENT** (unmeasured). |
| R3 | **Reconnect mutex serialises callers during an outage** (`crates/bliss-redis/src/lib.rs`, PERF-09 in the audit root-cause report). Single-flight reconnect proposed. | Source inspection. | **Not implemented** (RS-3). | **CURRENT** (unmeasured). |
| R4 | **Authz fail-fast `RearmOnReject`** (`bliss-authz`) can keep strict requests failing after Redis recovers; prefer `ProbeAfterWindow` where exact Python parity is not required (PERF-07). | Source inspection. | **Not implemented** (RS-1). | **CURRENT** (unmeasured). |
| R5 | Shared instance: replay, presence, node registry, rate limits, authz cache, captcha, pub/sub; `noeviction` at 2 GB means exhaustion fails **all** writes at once (a full outbox also breaks presence, node registry, rate limits). | Compose + code. | Design accepted; alerts `RedisMemoryHigh/Critical`, `WSGatewayRedisSlow` loaded. | **CURRENT** (accepted risk). |
| R6 | Phase 6 estimate table for "100 / 500 / 1,000 users" (about 2.5 / 12 / 24 MB; 1k / 5k / 10k ops/s) | Extrapolated from the 20k-SET result at about 237 B/key and an assumed 100 keys/user. **Not measured.** It disagrees in method with the Redis doc's measured ~509 B/entry (planning 600 B) x entries-per-user replay model (a fully filled 100-entry replay key is about 60 KB). | **Rejected as a sizing source.** Use the Redis doc's model. | HISTORICAL |
| R7 | Not measured: current `INFO memory`, hit ratio, key cardinality, `ZCARD` sweep, slow commands, evictions, connected clients, Redis command latency by key prefix. | No live Redis access. Exporter + saturation alerts exist. | **Blocked** (telemetry). | **Unknown** |

Stale statements to ignore: the compose sizing comment (7-day TTL / 2000 entries / "8k weekly actives") predates the 24 h / 100 outbox
(`services/ws-gateway/internal/store/outbox.go`). The Redis document records the container limit as `3G` / `2.00` CPU; the application-service
resource caps were removed on 2026-11-25 (only doc-converter keeps its limits, `docker-compose.prod.yml`), so check the compose file rather
than that table before quoting a Redis limit.

### 2.4 Kafka / outbox hand-off (brief; details in the outbox architecture document)

| Finding | Evidence | Status | State |
|---|---|---|---|
| **PERF-02** Outbox drains held a transaction / `FOR UPDATE` rows / advisory lock across the Kafka publish. Fix: committed lease (30 s `next_attempt_at`) with owner token, publish outside the transaction, short fenced completion/failure transaction; at-least-once preserved, so consumer deduplication stays mandatory. Applied to Go messaging, Rust shared worker, Rust auth/integrations/sticky, Python task/billing/sticky/integrations/auth pollers, Go notification publisher. | Go: `go test`, `-race`, `vet` pass (Go 1.26 container) after fencing; CI race matrix (notification, messaging, ws-gateway, shared/kafkaauth, shared/internalauth) pass. Rust: fmt + strict Clippy; auth 193 passed/1 ignored, integrations 46, sticky 23. Real PostgreSQL smoke: concurrent claim (one of two claimers owns the row), lease expiry + stale-owner fencing (stale completion updates zero rows). Migration checksum tests 2 passed. | **Implemented / verified (unit + PG smoke)**; **service-level crash injection after claim/publish/ack NOT executed**; full Python cross-service PG/Kafka matrix incomplete. | **Mostly HISTORICAL as a design flaw, CURRENT as an unproven fix.** |
| PERF-02 caveat from Phase 6B (2026-12-04) | The uncommitted lease work contained real bugs that the earlier "verified" reports did not catch: Python lease SQL failed on asyncpg; a failed row left the rest of a claim leased for 30 s (Python and Rust); the single-drainer advisory lock (B-AUTH-16 ordering) was removed by mistake and was restored via `drain_lock`; Python `send_batch_and_wait` could reorder or duplicate. All were fixed afterwards. | Phase 6B reports. | Fixed; **owner decisions open**: enable concurrent Python publish (task-svc default is **serial**; `TASK_SVC_OUTBOX_CONCURRENT_PUBLISH=1` opts in, verified in `services/task-svc/app/outbox.py`); the Rust whole-cycle session advisory lock was **restored (decided 2026-12-04)**, PG-verified for auth-svc only (ENGINEERING_STATUS §2.5), so the earlier "Rust locks only the claim" exposure is closed in source; concurrent Python publish stays opt-in. | **CURRENT** (concurrent-publish default only). |
| **PERF-03** Kafka producer: blocking partition-metadata fetch inside async paths and one acknowledged send per record. Fix: partition-count cache (`PARTITION_CACHE_TTL` = 30 s, fetched via `spawn_blocking`), concurrency across partitions, sequential within a partition (per-key order kept); task count bounded by non-empty partitions in the batch. | `bliss-kafka` unit 18/18; real broker suite 9/9 (see discrepancy D2); benchmark in 3.3. Cache invalidation on partition expansion is TTL-based only. | **Implemented / verified (unit + isolated broker)**; no production load benchmark. | **HISTORICAL** (fixed in source). |
| Rust custom outbox producer-map lock (auth/integrations/sticky): the map mutex was held across the awaited publish; now `Arc` producers, lock held only for lazy lookup/creation. | Same unit counts as above. No contention benchmark or lock-wait telemetry. | **Implemented / verified (unit)** | **HISTORICAL** |
| Worker shape (inventory): Python task/auth/integrations pollers 500 ms, batch 100, one drainer via advisory lock, backoff 500 ms to 30 s; Rust sticky 500 ms / 100; Go messaging 500 ms / 500; Go notification 500 ms / 100. | Source inspection (worker resource report). Idle polling of three Python services = about 6 polls/s baseline (not profiled). | Informational. | CURRENT risks: serial Python `send_and_wait` in auth/integrations; ~~no lease renewal~~ (**fixed 2026-12-04**: owner-fenced renewal every 10 s in Python, Rust and Go; 50 s frozen-broker run kept the lease ≈29 s, 0 duplicates); worker CPU/RSS telemetry exists for outbox workers only (see 3.6, 5.2). |
| Distributed-systems evidence | Metrics exist for event age, retries, dead letters, consumer processing, WS delivery. **No production lag / duplicate-rate series was available.** Suspected, unmeasured: Kafka partition head-of-line blocking, replay amplification, Redis contention, duplicate publication rate. | | **Unknown** |
| Kafka consumer lag on `auth-routing-site-*` (benign, no members in single-site mode) | See the status document (Phase 5.3). | | HISTORICAL / accepted |

### 2.5 Other hot spots recorded by the audit (owned by sibling documents; listed so the ranking in section 4 is complete)

| Area | Finding (ID) | Status | State |
|---|---|---|---|
| Auth | Argon2id (64 MiB, 3 passes, p=4) ran via unbounded `spawn_blocking` inside a DB transaction (PERF-05). Fix: process-wide **4-permit** admission semaphore (`ARGON2_CONCURRENCY = 4` in `auth-svc/src/password.rs`); fails closed; parameters and dummy-verify unchanged. Auth password unit 3/3, strict Clippy. Waiters queue behind the gate; **4 is not tuned from telemetry**. DB transaction is still held across verification in the legacy flow per the audit. | Implemented / verified (unit) | Partially CURRENT (tuning, RSS under login bursts unmeasured) |
| Auth | Global authz publisher mutex held across DB scan + Redis `set_if_newer` + `publish_many` after every successful non-safe request (PERF-04). Fix: snapshot under the mutex, I/O outside, commit in short critical sections. Duplicate idempotent flushes remain possible (not single-flight). | Implemented / verified (compile + Clippy; existing authz tests available) | Partially CURRENT |
| Auth | JWKS state mutex held across network retry on stale/unknown `kid` (PERF-08). | Not implemented | CURRENT |
| Billing | FX fetch is not single-flight; at TTL expiry every concurrent quote may call the provider, under an open purchase transaction, 5 s timeout (PERF-06). Meeting-limit cache likewise. | Not implemented | CURRENT |
| Notification | Bounded queue (2048 / 4 workers) drops on full via `try_send`; OAuth token mutex serialises refresh (PERF-11). | Not implemented | CURRENT |
| ws-gateway | Global hub mutex; sequential per-event fan-out; per-connection `payload.to_vec()` copy (PERF-12). Existing metrics cover fan-out recipients, event age, delivery latency, Redis op duration, replay outcomes, send-buffer depth, replay truncation, connection counts (`rust-services/ws-gateway/src/ws_metrics.rs`). No live series. 64-frame per-socket queue, slow-socket shedding, replay 100 entries / 24 h with explicit `replay.truncated`. | Not implemented (no sharding attempted) | CURRENT (unmeasured) |
| Frontend | Replay events patch caches via `setQueryData` outside the invalidation coalescer; task-discussion IDs went in the query string (~74 KB URL at 2,000 tasks); availability transform O(directory) per render; chat envelope parsed twice per media bubble; mobile hooks return a new array per render (mobile excluded). Fixed: task-discussion batching (200 IDs per request, max 4 concurrent, input order preserved; handlers reject larger requests); availability memoised on source identities. | Implemented / verified for the two fixes (lint/typecheck; regression test for 1,000 IDs, though see 5.1 about the test being blocked once) | Replay/cache, chat parse, 5,000-user availability: CURRENT |
| Bundles | Existing `apps/web/dist` totals 6.1 MB: `exceljs.min` 918 KiB (lazy), `index` 790 KiB, `AddPeopleDialog` 575 KiB, `EmojiPicker` 329 KiB, react 259 KiB (from a build artifact, not a clean build). | **Unknown** until a clean production build is re-measured | Unverified baseline |
| Infra | App-service CPU/memory limits removed 2026-11-25 (doc-converter's sandbox limits kept). Single instance of Postgres/Redis/Kafka/ws-gateway/LiveKit; external shared TLS edge unverified here. | Accepted / see operations docs | CURRENT risk |

---

## 3. Before / after benchmarks

Read every number with the caveats in 1.2. "Before" = the original per-row pattern or behaviour; "after" = the change in the working tree.

### 3.1 Add task participants — synthetic PostgreSQL 17.11, 5 s `pgbench`, 1 client thread

| Items | Before avg ms | Before TPS | After avg ms | After TPS | TPS ratio |
|---:|---:|---:|---:|---:|---:|
| 1 | 1.680 | 595.35 | 1.875 | 533.22 | 0.90 (after is slightly slower) |
| 10 | 3.070 | 325.71 | 2.007 | 498.33 | 1.53 |
| 50 | 7.687 | 130.09 | 3.327 | 300.61 | 2.31 |
| 100 | 13.332 | 75.01 | 4.845 | 206.41 | 2.75 |

Insert statements before = N, after = 1 (plus one executemany for outbox payloads). Initial connection times 4.199 / 4.483 / 6.018 /
4.672 ms before vs 4.843 / 4.538 / 4.025 / 4.905 ms after (not representative of a pooled request). Before pattern = repeated
`INSERT ... ON CONFLICT DO NOTHING` in one transaction; after = one `INSERT ... SELECT ... FROM generate_series` with the same conflict
rule. Excludes FastAPI routing, authorization, channel HTTP calls, crypto, event construction, connection acquisition, task/outbox
context validation, CPU/memory, lock waits.

### 3.2 Create channel with seed members — synthetic PostgreSQL 17.11, 5 s `pgbench`, 1 client thread

| Members | Before avg ms | Before TPS | After avg ms | After TPS | TPS ratio |
|---:|---:|---:|---:|---:|---:|
| 1 | 2.894 | 345.49 | 2.781 | 359.63 | 1.04 |
| 10 | 3.688 | 271.15 | 3.052 | 327.70 | 1.21 |
| 50 | 7.828 | 127.74 | 4.075 | 245.40 | 1.92 |
| 100 | 12.678 | 78.87 | 5.536 | 180.65 | 2.29 |

Member-insert statements before = N, after = 1. Excludes the channel-row creation, authorization, RLS context setup, system-message
append, crypto, notification event construction; table unlogged; the benchmark itself does not cover organization/RLS boundaries (the
real Go tests do). Real correctness (six focused store tests): creator-only channel adds no "added-member" message; creator is owner; extra
members are `member`; duplicate and creator IDs deduplicated; exactly one added-member system message; event/member response contracts
unchanged (60-member ordering is covered by the existing set). Rollback: a pre-commit error returns to `RetryOnSerializationFailure` and
transaction rollback removes partial channel/member state.

### 3.3 Isolated infrastructure micro-benchmarks (Phase 6)

**Kafka publish (Rust producer, conditions in 1.2):**

| Batch size | Sequential `send_and_wait` per message | Concurrent batch publish | Ratio |
|---:|---:|---:|---:|
| 1 | not run | 12 msg/s | — |
| 10 | not run | 129 msg/s | — |
| 50 | not run | 279 msg/s | — |
| **100** | **151 msg/s** | **495 msg/s** | **3.29x** (drain of 100 messages about 200 ms) |
| 500 | not run | 408 msg/s | — |

The sequential baseline was measured at batch 100 only, so the "3.29x" claim is a single point; scaling is sub-linear and 100-500 is the
useful batch range. Only the Rust producer was measured; the Python `send_batch_and_wait` was verified structurally only. See section 2.4
and D3 for why this does not mean task-svc publishes concurrently today.

**Redis (isolated 7.4, 100-byte payloads):**

| Operation | Throughput | Time |
|---|---:|---|
| SET (single key) | 7,629 ops/s | 1,311 ms per 10k |
| GET | 7,155 ops/s | 1,397 ms per 10k |
| MGET batch 100 | 119,123 ops/s | 84 ms per 10k |
| Pipeline (no MULTI/EXEC) | 127,502 ops/s | 78 ms per 10k |
| ZADD + trim (simulated `AppendOutbox`) | 2,936 ops/s | 1,703 ms per 5k |
| ZRANGEBYSCORE (simulated `Replay`) | 1,731 ops/s | 58 ms per 100 |

Memory: 20k SET/GET = 20,000 keys, 4.75 MB used and peak; 5k ZADD + trim to 100 = one key, 1.19 MB.

### 3.4 Historical artifacts (not a baseline)

| Artifact | Value | Usability |
|---|---|---|
| Open-model k6 run at rate 1,000 (`loadtest/results_prodlimits`) | aggregate p95 about 10.1 s, task/inbox p95 about 20.3 s | Historical; run metadata and code revision insufficient; **the three `rate-*.json` files are deleted in the working tree** (recoverable from git history). The status document says earlier load-test artifacts were deleted on purpose and must not be cited — treat this row as "do not cite as current". |
| ws-gateway Go pprof/RSS (`loadtest/pprof_profiles`) | about 60.9 MiB at 500 connections, about 129.5 MiB at 1,500 connections (profiled process); profiles also at 0 / 2,400 connections | Described elsewhere as the only genuine load-derived baseline for ws-gateway broadcast scaling; usable as a regression gate, **not** as a current production resource measurement. |
| Outbox poll-only latency (migration `0042_outbox_wakeup_and_backoff.sql`, measured 2026-10-23) | p50 159 ms, p95 425 ms, max 482 ms | Real dated measurement; the regression baseline for any outbox-latency claim. Wake-on-commit trigger was added after. |
| Original statement counts | 500-assignee add about 1,500 statements; file audit about 5/event (cap 100); channel seed up to 2,000 statements | Source-derived. |

### 3.5 Structural before/after (no timing)

| Change | Before | After | Evidence | Limitation |
|---|---|---|---|---|
| Task-discussion ID fetch (1,000 IDs) | 5 x 200-ID requests, sequential | 5 bounded batches, max 4 concurrent, output order preserved | `client.taskDiscussions` regression test (1,000 IDs); shared TypeScript check | No wall-clock benchmark; four concurrent requests raise simultaneous network/DB pressure by design; the test proves bounding and ordering, not speed. Server handlers (Rust and Go) additionally reject larger single requests. |
| Go messaging outbox | Completion state kept across publish | UUID owner, lease committed before publish, short conditional completion/failure | unit, `-race`, vet | Needs crash injection for end-to-end recovery proof. |
| Rust custom outbox producer-map lock | Lock held across awaited publish | Lock released before publish | unit tests | No contention measurement. |
| Availability derivation | Rebuilt Map/Set and filtered directory three times per render | Memoised on directory/count/hidden-list identity | app/web lint + typecheck | A changed 5,000-user directory still costs O(n). |
| Python task-svc outbox | One awaited `send_and_wait` per row | Bounded concurrent batch (opt-in) | task-svc outbox lock test 2/2; real Kafka suite; sticky consumer 1/1 | Default is serial; see 2.4. |
| ws-loadgen | — | Created (`rust-services/tools/ws-loadgen`), builds; **rewritten in 6B** (the first version sent every message twice, sent no `Origin` header and measured send time) | Phase 6 / 6B | 100/500/1,000-connection results are in section 3.6. |

### 3.6 Phase 6B local measurements — WebSocket load, worker metrics, failure-recovery timings (2026-12-04)

**What these are.** Single-gateway, synthetic, loopback measurements on throwaway containers (compose project `ws-load-test`, the `ws-load` profile of `docker-compose.yml`; formerly `docker-compose.ws-load.yml`) **on the same 22 GiB, no-swap VM that hosts production**: no network latency, no TLS, no reverse proxy, shared CPU/RAM/disk with production, so every absolute figure is a lower bound on what a dedicated host would show. **They are not production telemetry and must not be quoted as production capacity.** One Go ws-gateway, Redis 7.4, Kafka 3.9 (single broker, 6 partitions/topic), `broadcast` fan-out; PostgreSQL is not a gateway dependency. Authentication real: EdDSA JWTs minted with a **throwaway key** (outside the repo, `~/ws-load-test-keys/`), one distinct identity per connection, 10/20/20 random-UUID tenants; events are real `message.created` Kafka records, half to connected users and half to decoy UUIDs. Delivery latency = client receive time − publisher `sentAtMs` (includes the producer's 5 ms linger; same host/clock). Tools: `rust-services/tools/ws-loadgen`, `rust-services/tools/ws-load/ws-load-run.py`. Full per-profile table (handshake, `ready`, FDs, Redis memory, lag, leak checks): [../architecture/OUTBOX_AND_EVENT_PUBLISHING.md](../architecture/OUTBOX_AND_EVENT_PUBLISHING.md) §6.4.

| Profile | Established / lost / misdelivered | Delivery ms p50/p95/p99/max | Gateway peak RSS / goroutines / FDs | Peak CPU % / CPU s |
|---|---|---|---|---|
| WS-100 (ramp 20 s, hold 40 s) | 100 / 0 / 0 | 7/9/20/41 | 34 MiB / 383 / 187 | 11.77 / 3.2 |
| WS-500 (40 s / 40 s) | 500 / 0 / 0 | 7/17/88/140 | 55 MiB / 1,583 / 603 | 20.23 / 7.2 |
| WS-1000 (60 s / 40 s) | 1,000 / 0 / 0 | 7/8/10/48 | 83 MiB / 3,083 / 1,370 | 27.93 / 12.3 |

Scaling is roughly linear (RSS 35 → 57 → 87 MiB, ≈3 goroutines and ≈1.3 FDs per connection); consumer lag 0 before and after; 0 leaked connections 12 s after close; gateway `RestartCount=0`, `OOMKilled=false`. **Maximum verified stable concurrency: 1,000 (the largest profile run; no bottleneck reached, so this is not a ceiling).** Compare, but do not conflate, with the historical pprof baseline in 3.4 (about 60.9 MiB at 500 and 129.5 MiB at 1,500 connections: a different build and rig). **Not measured:** latency over a real network/TLS; more than 1,000 clients; holds longer than ~2 minutes; reconnection storms; cross-pod `routed` fan-out; per-connection high-rate throughput; heartbeat-failure counts; `WS_MAX_CONNS_PER_USER` (default 20; each connection had its own user). Startup repeatability (6 graceful + 4 SIGKILL cycles): `/healthz` 0.25-0.28 s, `/readyz` 0.27-0.30 s, authenticated WS `ready` 0.32-0.36 s.

**Worker CPU / RSS / queue depth (live scrapes of the real outbox workers, test processes, 2026-12-04):** Python task-svc idle depth 0, CPU 3.114 s, RSS 114.8 MB; burst of 250 rows → depth 250 at first claim, 150 after the first batch; broker down → 50 and stays 50; recovered → 0; burning 0.3 s CPU raised the counter by 0.306 s. Go messaging-svc idle CPU 0.574 s / RSS 95.0 MB; backlog 40; CPU +0.41 s after a 0.4 s burn. Go notification-svc RSS 26-31 MB. Rust `OutboxWorker`: depth 0 → 30 → 0, `worker_cpu_seconds_total` 3 (1 s resolution), RSS 15.3 MB. Method, labels and coverage limits: [../OBSERVABILITY-ALERTS.md](../OBSERVABILITY-ALERTS.md) "Worker metrics". These numbers show that the metrics move correctly under idle/burst/backlog/recovery; they are **not** sizing baselines (no collection-overhead measurement; the test processes carry test-harness overhead; the Rust sampler is process-level at 15 s).

**Failure-recovery timings (isolated stacks, indicative):** gateway SIGKILL → reconnect 0.11 s but 24 s until the restarted consumer joined its group; graceful stop 8.4 s total; Redis down 12 s → readiness back 1.65 s after restart; Kafka down 15 s → first delivery 24.5 s after publish; killed outbox worker → replacement recovers after the 30 s lease (Python 28.4-32.8 s, Go 30.0 s, Rust 30.5 s); frozen broker → SIGTERM exit ≈10 s with lease renewal holding ≈29 s. Detail: outbox document §5.1, §6.5, §6.8.

---

## 4. Bottlenecks remaining / unresolved (ranked)

Ranking = potential user/impact x confidence x blocker severity. "Decision / blocker" is what unblocks it.

| Rank | Bottleneck | Why it ranks here | Decision / blocker |
|---:|---|---|---|
| 1 | **Unknown live implementation/digest matrix** (PERF-01) | Every other measurement is uninterpretable without it. | Authorized runtime read of image digests, `.deploy/rust-active`, `.deploy/last-good`; confirm no mixed Rust/legacy replicas for drain-listed services (rate-limiter incompatibility). |
| 2 | **No production/staging telemetry at all** | No claim of improvement is possible; all rankings below are structural. | Activate/verify the instrumentation in section 5.2 on a non-production stack first; Prometheus/cAdvisor/OTEL activation gates are tracked in the status document. |
| 3 | **Outbox lease protocol: now exercised live (2026-12-04 local stacks) but nothing deployed or measured in production.** Crash injection, ack ambiguity, SIGTERM mid-batch, frozen broker and lease renewal were run for the Python, Go and Rust workers (outbox document §6.8); remaining risk is at-least-once duplicates, the Rust messaging poller's missing per-key live-lease skip, and the open owner decision on concurrent Python publish | Correctness and duplicate-publish risk across 6+ workers; blocks release verification until deployed fleet is known. | Owner decisions on concurrent Python publish (stays opt-in) and Rust messaging ordering; staged rollout evidence. |
| 4 | **`/auth/me` periodic p99 spike** (about 99 ms to about 470-500 ms, 20-40 min, every 1.5-2.5 h) | Highest-priority open *user-facing* anomaly; cause unknown; decryption and KMS/Vault ruled out. | Needs span-level data (tracing activation, Gate C) and per-replica metrics; do not optimise the path again without it (the batching attempt regressed about 14x and was reverted). Full evidence in the status document. |
| 5 | **Transactions held across network calls**: task-svc messaging HTTP (5 s timeout, per channel), billing FX fetch, notification OAuth (PERF-10, PERF-06, PERF-11) | Pool/lock occupancy converts external slowness into DB stalls, with 128 of 200 connections already budgeted. | Pre-fetch before the transaction, single-flight caches; needs pool-wait data to size the win. |
| 6 | **Auth contention remainder**: authz flush not single-flight; JWKS lock across network retry; Argon2 gate (4) untuned; Redis reconnect mutex; `RearmOnReject` (PERF-04/05/07/08/09) | Every mutation/login can serialise; unmeasured. | Single-flight + stale/unknown-`kid` concurrency tests; login-burst RSS test from varied IPs. |
| 7 | **WebSocket hub mutex / sequential fan-out / replay-cache amplification** (PERF-12, FE replay) | Dominant plausible cost for large recipient counts; only historical pprof exists. | A local load rig now exists (the `ws-load` profile of `docker-compose.yml`; formerly `docker-compose.ws-load.yml`; 100/500/1,000 passed, section 3.6); extend to 1,500/2,400 connections, longer holds and a dedicated host before sharding the hub; shard only after a baseline. |
| 8 | **Batchable DB loops**: file audit (PERF-14), auth roles (PERF-15), telemetry/call-invite loops (PERF-24) | Confirmed statement amplification; bounded. | Capture statement counts; contract tests; preserve advisory-lock semantics. |
| 9 | **Suspected index gaps** (P7) | Possible sequential scans on admin/search/roster/call-list paths. | `EXPLAIN (ANALYZE, BUFFERS)` on an isolated representative fixture, RLS enabled; no indexes before a plan. |
| 10 | **Frontend**: replay `setQueryData` coalescing, selective task-discussion updates, chat envelope parse reuse, 5,000-user availability fixture, bundle budget, Electron startup/IPC | UI latency risk; no profile exists. | Browser long-task/React profile and Electron startup/IPC/RSS profile; clean production build to re-baseline chunk sizes. |
| 11 | **Worker CPU/RSS/queue-depth metrics exist for outbox workers only (live-scraped locally, section 3.6; nothing scraped in production); other worker kinds uninstrumented; sticky-relay CPU throttling (about 23-25%) and `GOMAXPROCS=2` anomaly** | Throttling findings predate the 2026-11-25 cap removal, so sticky-relay's throttling may no longer apply: **Unknown**, re-check before acting. | Worker metrics + cAdvisor visibility (cAdvisor v0.49.1 exports no Docker containers; see the status document). |
| 12 | **Infra single points of failure and Redis sizing** (single Redis/Kafka RF=1/ws-gateway/LiveKit; stale 7-day sizing comment) | Restart-time latency spikes; no HA. | Capacity test; planned managed Redis / RF>=3 / routed mode — owner decisions. |

---

## 5. Regression-test and instrumentation-gap registers

### 5.1 Regression tests that exist (and their gaps)

| Area | Test / check | Result and date context | Gap |
|---|---|---|---|
| Kafka producer (Rust) | `cargo test -p bliss-kafka --lib --offline`; `crates/bliss-kafka/tests/run-broker-tests.sh` (ordering, SASL, failure, readiness) | 18/18 unit; broker 9/9 in the audit reports and 8/9 (one SCRAM-SHA-512 flaky) in the Phase 6 reports (**D2**). Phase 6B later reports Kafka producer 15/15; the broker suite re-ran 11/11 including SCRAM-256/512 on 2026-12-04 (see D2). | — |
| Outbox | Rust outbox 3, worker 2 (Rust units total 23/23); task-svc outbox lock 2/2; scenarios A-H unit + B/H integration | Pass | Scenarios I and J (lease expiry during a slow broker; worker shutdown) were implemented and run live in 6B (lease renewal, release-on-cancel; outbox document §6.8). The task-svc matrix ran offline (539 passed). |
| Real PostgreSQL | Lease concurrent claim; lease expiry; stale-owner fencing; auth baseline suite **141 passed** (includes refresh concurrency/RLS); messaging 34 passed (+1 skipped); notification 6; integrations about 30/31 | Pass | See **D4**: a Phase 6 run reported auth 89 passed/52 failed (DNS in test containers); the later runs show 141/141 and 146/146, so the failure was environmental. Phase 6B: the 72 messaging and 1 notification baseline failures (non-idempotent migration 0049 replayed by the harness, channel-seen fixtures, call-stints schema assumption, a notification fixture) failed identically at HEAD and were fixed in test infrastructure on 2026-12-05 (messaging 24 packages ok, notification 5 ok). |
| Go | CI race matrix: `go build ./...` + `go test -race -count=1 ./...` for notification-svc, messaging-svc, ws-gateway, shared/kafkaauth, shared/internalauth | PASS (notification outbox package has no local tests, vet only) | Go toolchain absent from the host in later passes. |
| Rust workspace | fmt, strict Clippy, `cargo check --workspace --all-targets`, about 1,427 tests (audit) | PASS | Auth-svc test code had fmt diffs and 3 strict-Clippy lints at audit time (RS-7); later passes report strict Clippy green. |
| Rust auth | `cargo test -p auth-svc --lib password::tests` | 3/3 | No login-burst or RSS test. |
| Sticky | Real PG/Kafka ordered-dedup consumer test | 1/1 pass | — |
| Redis | Real Redis: replay append/read + presence; pipelined partial-failure reporting; 2 benchmarks | Pass | Rust Redis-live re-run blocked by memory guard in Phase 6B. |
| Task participants | Real task-svc PG integration suite | Pass (17.11) | No request-level latency. |
| Channels | Six Go store tests on PG 17.11 with RLS-enforcing role | Pass | No concurrency/lock benchmark. |
| Frontend | `client.taskDiscussions.test.ts` (1,000 IDs, order); shared TypeScript check; app/web lint+typecheck; Phase 6B: shared 326/326, ui 122/122, graph-gw 12/12, app 2807/2809 with 2 suites failing to transform (unrelated uncommitted analytics/telemetry work) | The Phase 3 run was **Blocked** once (Vitest could not resolve `zod`; incomplete dependency install) and later passed in a clean npm environment | Full frontend suite was not rerun after the narrow batching change (as of that report). |
| Migrations | `npm run check:migrations`; checksum tests; a stray dollar-quote terminator in `0047_ext_mail_hardening.sql` was removed so the Go migration harness could proceed | Pass | FUNC-07 inlined RLS blocks were an audit finding for CI-blocker cleanup. |
| `/auth/me` batching | `test_user_dto_batch_decrypt.py` kept after the reverted experiment | Kept as a correctness net | — |
| Python | `compileall` of changed modules; task-svc offline suite 538-539 passed (one test needs the Docker socket) | Pass | Auth/billing/sticky/integrations Python suites not run in the last pass (host CPython 3.14 vs wheelhouse for 3.13; `pytest` absent). |

Capacity regression assets (isolated stacks only): `loadtest/k6/blisswork.js` (open-model workload), `loadtest/ci-gate.sh` (CI capacity gate),
`loadtest/k6/websockets.js`, `loadtest/pprof_profiles`. In the Phase 3 pass none of the k6, `EXPLAIN ANALYZE`, Redis/Kafka/WebSocket runtime,
or Electron/browser profiling was run (**NOT RUN** / **Blocked**, no isolated stack).

### 5.2 Instrumentation gap register

| Missing or unverified signal | Exists today? | Needed for |
|---|---|---|
| Per-route p50/p95/p99 request latency and queue time, by implementation digest | Rust HTTP RED metrics exist (`crates/bliss-http-metrics`); no scraped series examined; not by digest | PERF-01 comparison, every latency claim |
| PostgreSQL pool acquisition wait, transaction duration, lock waits, deadlocks, slow-query samples | Pool gauges (Python/Rust/Go) + Rust transaction metrics (Phase 3) exist; **no lock-wait, deadlock, `pg_stat_statements`, advisory/`FOR UPDATE` wait** | P1, P5, outbox |
| Outbox backlog age, claim-to-publish duration, lease-recovery count, duplicate-publish count, dead-letter rate by service | Event age / retries / dead letters partially exist; recovery and duplicate counters absent | PERF-02 end-to-end proof |
| Kafka producer/consumer latency, consumer lag by topic/partition | Lag alerts exist (with the `auth-routing-.*` exclusion in repo only); no latency histograms | PERF-03 |
| Redis command latency by command/prefix, hit/miss, memory, evictions, connection contention, reconnect count | Exporter + saturation alerts; ws-gateway Redis op duration; no per-prefix latency | R2-R7 |
| WebSocket fan-out duration, payload copies, replay duration, delivery failures | ws-gateway metrics exist; no live series | PERF-12 |
| Worker CPU / RSS / queue depth / pool occupancy | Phase 6B added real worker metrics (Python `worker_metrics.py`, Go `workermetrics`, Rust `bliss-worker-metrics`) for outbox workers only, live-scraped from the real pollers in local stacks on 2026-12-04 (section 3.6); the earlier Phase 6 metrics were invalid (wall-clock reported as CPU, TotalAlloc as RSS, fake depth, uncompilable) and were reverted. Counter sample `worker_cpu_seconds_total`. No production scrape, no collection-overhead measurement, no dashboards/alerts. | Worker sizing |
| Browser long tasks / render counts / `setQueryData` calls / URL lengths; Electron startup, IPC, renderer RSS | None | Frontend items |
| Container CPU throttling, memory pressure, network retransmits | cAdvisor v0.49.1 exports no Docker containers on this host (status document) | INF items |
| Tracing | Gated on `OTEL_EXPORTER_OTLP_ENDPOINT`, unset in live env (status document) | `/auth/me` spike |
| Instrumentation overhead of the Rust transaction hook | Unmeasured | Phase 3 add-on |

No new instrumentation was added in the gap assessment itself: production activation and telemetry validation were out of scope. Rule for
any extension: bounded labels, narrow additions, validated on a non-production stack first.

---

## 6. Optimization backlog still open

Completed items removed (Kafka metadata cache + concurrency, Argon2 gate, authz lock narrowing, task-discussion batching, availability
memoisation, participant and channel batching, producer-map lock scope, Rust transaction metrics, outbox lease code, Redis/Kafka
micro-benchmarks, ws-loadgen creation). Dependencies run top to bottom; do not start a later phase before its gate passes.

**Phase 0 — truth and guardrails**

| Item | Action | Verification |
|---|---|---|
| 0.1-0.2 | Record live digest per service; confirm no mixed Rust/legacy replicas for drain-listed services; keep the rate-limiter incompatibility rule | Written fleet matrix |
| 0.3 | Section 5.2 instrumentation available on a non-production stack | p50/p95/p99, DB tx/lock/pool, outbox lag, Kafka/Redis latency, frontend long tasks |
| 0.4 | CI verifiability: fmt, strict Clippy, `npm run check:migrations`, frontend typecheck/lint/test all runnable | Deterministic frontend toolchain |

**Phase 1 — correctness gates:** crash-injection and stale-owner tests per outbox implementation; Python PG/Kafka matrix; mixed-version
rollout/rollback (FUNC-06: add `rust_drain` to rollback paths, assert `RUST_ACTIVE`); lease renewal / heartbeat for slow publishes.
Related correctness findings carried by the same audit (not performance): FUNC-05 refresh-reuse race (`replay_granted_at` under row lock,
Python and Rust together; 8-way burst test), FUNC-07 inlined RLS policy blocks failing the migration check, FUNC-01/02/03 parity gaps
(keep auth/billing/task on legacy until parity), SEC-02 Postgres host exposure. They are owned by the migration/security documents.

**Phase 2 — highest-impact performance**

| Order | Item | Action | Verification |
|---:|---|---|---|
| 1 | Authz flush (PERF-04) | Single-flight/coalesced flush; skip scan when watermark unchanged | Lock wait near zero under mutation load; mutation p95 improves |
| 2 | Argon2 (PERF-05) | Tune the 4-permit gate from CPU/RSS; move verification outside the DB transaction | Bounded RSS/threads, no pool exhaustion, 401/200 unchanged |
| 3 | FX / meeting limit (PERF-06/24) | Single-flight per currency; fetch/cache before opening the purchase transaction | One provider call at TTL expiry |
| 4 | Task-svc messaging HTTP (PERF-10) | Resolve derived names/members before the DB transaction | No transaction held > 5 s under throttled messaging |
| 5 | Notification (PERF-11) | Bounded backpressure or dead-letter instead of drop; single-flight OAuth refresh | > 2048 burst loses nothing |
| 6 | ws-gateway hub (PERF-12) | Shard hub locks, batch fan-out, order unchanged | Re-run k6 `websockets.js` at 0/500/1,500/2,400 connections; per-connection memory and fan-out lag no worse than the Go baseline |
| 7 | JWKS / Redis reconnect / `RearmOnReject` (PERF-08/09/07) | Single-flight refresh/reconnect; prefer `ProbeAfterWindow` where parity allows | No serialisation behind one fetch; blip + steady traffic recovers |
| 8 | Python publish (auth/integrations) | Concurrent batch publish after the owner decision; per-key order preserved | Ordering and no-duplicate tests |

**Database:** DB-1 (reconcile remaining assignee work: DB clock read, outbox batching verified), DB-2 file-audit batching (PERF-14),
DB-3 roles via `roles_by_user_id` (PERF-15), DB-4 server-side `statement_timeout` for Go pgx pools (PERF-23), DB-5 `EXPLAIN` then targeted
indexes (trigram only where measured; write amplification reviewed), DB-6 migration-number duplicates with ledger compatibility.

**Frontend:** FE-1 selective task-discussion invalidation (ids by POST body or affected-ids only); FE-2 batch replay dispatch and coalesce
`setQueryData` (target: 100-200 event replay causes bounded cache callbacks, no long task > 50 ms); FE-4 5,000-user availability fixture and
polling (30 s poll should not force full recompute); FE-5 single envelope parse per media bubble, narrow sticky invalidations (Ack/Ignore
currently triggers about 8 overlapping refetch roots); FE-6 clean production build and chunk budget (current baseline `index` 790 KiB +
react 259 KiB, to be re-measured); Electron startup/IPC profile; mobile hook identity (PERF-20) deferred because mobile is out of scope.

**Infrastructure** (needs measured data): INF-1 one approved artifact/digest set per environment (PERF-01); INF-3 replace stale Redis
sizing with measured `INFO memory` + `ZCARD`, move off-host before the weekly-active limit recorded in compose is exceeded; INF-4 SPOF plan
(managed Redis, Kafka RF>=3, ws-gateway routed mode, redundant LiveKit); INF-5 verify the external shared nginx-proxy HSTS/keep-alive/TLS;
INF-6 observability restoration (Prometheus reload + rules, Alertmanager sink, cAdvisor) as in the status document.

**Cleanup/long-term:** CL items (npm override comparator and lockfile install, obsolete artifacts, doc drift after fleet confirmation, AEIV
relay retained by owner decision, complexity refactors only under tests); long-term: continuous load testing with the pprof and outbox
baselines as gates, one immutable-digest deploy path with automated mixed-fleet detection, routed ws-gateway only after `delivery-svc`
and partition assignment are benchmarked.

**Per-item acceptance rule:** before/after measurement, regression test, ordering guarantee, security/RLS verification.

**Phase 7 entry criteria** (from the Phase 6 reports): task-svc Python integration tests runnable (offline wheelhouse), ws-gateway
load infrastructure (Redis + Kafka + JWKS), a cross-system failure-injection framework (Kafka down + Redis slow + PG overload), and worker
resource telemetry exported. Phase 6B stands, after its thirteenth pass (2026-12-05), at **BLOCKED — CRITERION 10 NOT FULLY VERIFIED, Phase 7 not authorized** (12 of 13 criteria verified, 0 partial, criterion 10 not asserted: no known failing suite, confirmatory full-matrix run outstanding; this replaces the earlier "8 of 13" count); see [../ENGINEERING_STATUS.md](../ENGINEERING_STATUS.md) §3 and the sibling
outbox/WebSocket documents.

---

## 7. Contradictions and discrepancies found while consolidating

| ID | Discrepancy | Resolution |
|---|---|---|
| D1 | The Phase 6 backlog says WebSocket load tooling is "ready" and outbox lease work is "verified" (scenarios A-H); Phase 6B (2026-12-04) found invalid worker metrics, a loadgen defect, real lease bugs and a production signing key mounted in the WS test compose | Phase 6B (later, with root-cause fixes) wins; section 2.4 and 5.2 carry the corrected state. |
| D2 | Kafka real-broker suite reported **9/9** (audit-era reports) vs **8/9, one SCRAM-SHA-512 test flaky** (Phase 6 reports) | **Resolved 2026-12-04:** after the test-network DNS fix (`--dns-search=.`) the broker suite passed 3 consecutive 11/11 runs (9 + 2 benchmarks, SCRAM-256 and -512 included) and again on a later re-run; the flake's cause was never proven. |
| D3 | "Task-svc outbox now concurrent, 3.29x" vs the tree: concurrent publish is opt-in (`TASK_SVC_OUTBOX_CONCURRENT_PUBLISH=1`, default serial) and the 3.29x figure comes from the Rust producer at batch 100 only | Code wins: no concurrent Python publishing by default; no Python benchmark exists. |
| D4 | Auth-svc PostgreSQL suite: **141/141** vs **89 passed / 52 failed** (Phase 6) | 141/141 (and 146/146 later) win; the 52 failures were DNS resolution in the test container network (environmental). |
| D5 | PERF IDs 18-22 are used inconsistently: the remediation report uses PERF-19 for availability memoisation; the roadmap uses PERF-19 for replay `setQueryData` batching, PERF-21 for availability and PERF-22 for both chat-envelope parsing and CPU/memory limits; "PERF-09" is both Redis reconnect and migration duplicates | Descriptive names are used in this document; IDs are cited only where two sources agree (01-05, 18, and 06-08, 10-15, 23-24 by the roadmap). Reconcile if IDs are ever referenced from code. |
| D6 | The performance root-cause doc quotes pools as "68/replica set"; compose comments give 10 backends per HTTP service (128 of 200 at two replicas) | Compose arithmetic (checked in tree) wins. |
| D7 | Benchmark sources cite load-test artifacts as "retained"; the status document says earlier load-test artifacts were deleted on purpose; three `rate-*.json` files are deleted in the working tree | Do not cite them as current; section 3.4 keeps the numbers labelled historical. |
| D8 | CPU-limit-based findings (sticky-relay throttling, F-03 limit sizing, GOMAXPROCS vs 1-CPU limit) assume limits that were removed on 2026-11-25 | Marked **Unknown**; re-check on the live fleet. |
| D9 | The Phase 6 Redis "100/500/1,000 users" estimates vs the Redis document's measured per-entry model | Redis document wins (R6). |
| D10 | Frontend task-discussion regression: "1 test passed" vs "BLOCKED in current checkout (Vitest could not resolve `zod`)" | Both true at different times (incomplete dependency install vs clean npm environment); status is **Implemented / verified** only in a clean install. |

---

## Known limitations

- Every percentage or ratio in sections 3.1-3.3 comes from a single short run (5 s `pgbench` intervals; one client thread; no repeated-run
  variance); the 1-item participant case shows the "after" statement is slightly slower at tiny N.
- No benchmark includes connection acquisition, application framework cost, or concurrency; their real gains depend on pool contention.
- No production claim: no latency, RAM or CPU saving is stated or implied anywhere above.

## Related documentation

Merged from the root performance/profiling reports (before/after, benchmarks, bottleneck remediation, bottlenecks remaining, channel
creation and task participant benchmarks, concurrency test/verification, database/distributed-systems/frontend/PostgreSQL/Redis/WebSocket
profiling, instrumentation gap, master optimization backlog/roadmap, optimization roadmap, performance baseline/benchmarks/optimization/
regression tests/remaining/root cause (two reports), Phase 3 observability, pre-optimization execution/readiness, resource consumption /
optimization plan, worker resource report). The authoritative companions are the status and Redis documents linked in Purpose, plus the
outbox, WebSocket, authentication, frontend, and deployment/infrastructure documents in `docs/architecture` and `docs/operations`.

## Last verified

2026-12-05 — section 3.6 and the 3/7/11 ranking, 5.1/5.2 and D2 updates were merged from the Phase 6B WebSocket-load, worker-metrics, gateway-stability and failure-injection reports (measurements dated 2026-12-04, local isolated stacks on the production-class VM; none reproduced for this document). Tree facts re-checked 2026-12-05 by `ls`/`grep`: `docker-compose.ws-load.yml`, `rust-services/tools/ws-load/*` and `ws-loadgen` exist; lease renewal constants (10 s interval) in Python/Rust/Go.

2026-12-04 — consolidated from 32 source documents; not re-verified against a live system. Cheap in-tree checks made on this date:
`ARGON2_CONCURRENCY = 4`; `PARTITION_CACHE_TTL` = 30 s; Rust transaction metric names in `bliss-db/src/pool.rs`; task-svc concurrent publish
is opt-in and default serial; no `statement_timeout` in Go service sources; compose pool arithmetic (128 of `max_connections=200`);
application resource limits retained only for doc-converter; `ws-loadgen` present under `rust-services/tools`; the three `rate-*.json`
load-test results are deleted in the working tree. No tests, builds or production access were run.
