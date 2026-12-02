# BlissWork Optimization Roadmap

Audit date: 2026-11-30. This is a remediation plan, not an implementation. No code, configuration or infrastructure was changed. Sequence items by dependency; do not start a later phase before its verification gate passes.

## Phase 0 — Establish truth and guardrails (before any optimization)

| Order | Action | Depends on | Verification criteria |
|---:|---|---|---|
| 0.1 | Record live implementation digest per service (`docker compose ps`, image IDs/manifest, `.deploy/rust-active`, `.deploy/last-good`) | None | Written fleet matrix matching one of the deploy paths in `Makefile:456-469` |
| 0.2 | Confirm no mixed Rust/legacy replicas for drain-listed services | 0.1 | Single implementation per service; `Makefile:463-467` rate-limiter incompatibility respected |
| 0.3 | Add instrumentation listed in `BLISSWORK_PERFORMANCE_ROOT_CAUSE.md` | 0.1 | p50/p95/p99, DB tx/lock/pool, outbox lag, Kafka/Redis latency, frontend long tasks available |
| 0.4 | Fix CI blockers so changes are verifiable | None | `cargo fmt --check`, strict clippy, `npm run check:migrations`, frontend typecheck/lint/test all runnable |

## Critical fixes

| ID | Finding | Action | Depends on | Regression risk | Verification |
|---|---|---|---|---|---|
| FUNC-07 | Inlined RLS policy blocks and failed migration check | Replace 3 blocks with `apply_org_isolation`; add schema guard where needed | 0.4 | M | `npm run check:migrations` passes; fresh DB cross-schema RLS test |
| FUNC-06 | Rollback can leave mixed fleet | Add `rust_drain` to rollback paths and assert `RUST_ACTIVE` | 0.2 | M | Rollout/rollback simulation with rate-limit counters |
| FUNC-05 | Refresh reuse race | Add `replay_granted_at` under row lock in Python and Rust together | 0.4 | H | 8-way burst test in both implementations; family ends revoked with at most one grace sibling |
| FUNC-01/02/03 | Migration parity gaps | Keep auth/billing/task on legacy until full parity; port direct-webhook flag, donation state machine and time-zone resolver | 0.1, 0.2 | H | Route matrix + mocked Razorpay/AEIV + recurring-task differential |
| SEC-02 | Postgres host exposure | Verify DOCKER-USER rule; bind to private interface if possible | 0.1 | M | External port scan; firewall rule review |

## High-impact performance improvements

| Order | Finding | Action | Depends on | Verification criteria |
|---:|---|---|---|---|
| 1 | PERF-02 | Stop holding DB transactions/advisory locks across Kafka publish; use claim/commit + completion or short lease | 0.3 | DB tx duration and advisory-lock wait drop; outbox lag ≤ historical p95 425 ms baseline (`0042_outbox_wakeup_and_backoff.sql:6`) under equivalent load |
| 2 | PERF-03 | Cache Kafka partition count off the hot path, bound metadata wait, pipeline/concurrent sends with preserved key ordering | 1 | No blocking metadata call in async profile; 500-row batch no longer scales with one ack RTT per record |
| 3 | PERF-04 | Remove global authz lock from DB/Redis I/O; coalesce flushes; skip scan when watermark unchanged | 0.3 | Lock wait near zero under concurrent mutation load; auth mutation p95 improves measurably |
| 4 | PERF-05 | Add admission control around Argon2 `spawn_blocking`, cap blocking threads, move verification outside DB tx | 0.3 | Login burst from varied IPs: bounded RSS/blocking threads, no pool exhaustion, 401/200 semantics unchanged |
| 5 | PERF-06 | Single-flight FX fetch per currency; fetch/cache before opening purchase tx | 0.3 | TTL expiry under concurrent quotes causes one provider call, not N; DB tx duration drops |
| 6 | PERF-12 | Shard ws-gateway hub locks and batch fanout without changing delivery order | 0.3, historical pprof baseline | Re-run `loadtest/k6/websockets.js` at 0/500/1500/2400 connections; per-connection memory and fanout lag no worse than Go baseline |

## Database optimizations

| Order | Finding | Action | Depends on | Verification criteria |
|---:|---|---|---|---|
| DB-1 | PERF-13 | Batch task-assignee insert with `unnest`, one clock read, batched outbox inserts | 0.4 | 500-assignee request executes O(1) statements instead of ~1500; API contract unchanged |
| DB-2 | PERF-14 | Batch file-audit dedup/chain/clock reads while preserving advisory lock semantics | 0.4 | 100-event batch statement count drops; tx holds lock for shorter time; chain integrity tests pass |
| DB-3 | PERF-15 | Use existing `roles_by_user_id` helper for membership responses | 0.4 | One roles query per response regardless of membership count |
| DB-4 | PERF-23 | Set server-side `statement_timeout` in Go pgx pools | 0.4 | `pg_stat_activity` shows bounded query duration during fault injection |
| DB-5 | Suspected index gaps | `EXPLAIN (ANALYZE, BUFFERS)` for admin `ILIKE '%...%'`, workspace `strpos`, channel roster ordering, billing counts, call-list CTE; add targeted indexes/trigram only where measured | 0.3 | No sequential scan on large tables for common admin/search paths; write-amplitude reviewed |
| DB-6 | PERF-09 duplicates | Verify migration runner semantics; renumber only with ledger compatibility | 0.4 | Fresh and existing DB migrations produce identical checksums |

## Rust optimizations

| Order | Finding | Action | Depends on | Verification criteria |
|---:|---|---|---|---|
| RS-1 | PERF-07 | Prefer `ProbeAfterWindow`; keep `RearmOnReject` only where exact Python parity is required | 0.2 | Redis blip + steady traffic recovers without manual pause |
| RS-2 | PERF-08 | JWKS single-flight refresh; release state mutex during network retry | 0.3 | Concurrent token checks with stale/unknown `kid` do not serialize behind one fetch |
| RS-3 | PERF-09 | Redis single-flight reconnect with generated connection handle; do not clear connection on every transient failure blindly | 0.3 | Outage/recovery under authz load shows one reconnect and bounded lock wait |
| RS-4 | PERF-10 | Resolve messaging-derived names/members before opening DB tx in task-svc | 0.3 | Throttled messaging no longer holds DB tx >5s; task create/add semantics unchanged |
| RS-5 | PERF-11 | Replace notification `try_send` drop with bounded backpressure/dead-letter; single-flight OAuth token refresh | 0.3 | >2048 burst produces no silent loss; slow OAuth does not stall all workers |
| RS-6 | PERF-24 | Batch bounded telemetry/call-invite loops where hot; single-flight meeting-limit cache; move heartbeat fs to blocking task only if measured | 0.3 | Max-size request tests show reduced statement counts; no behavior change |
| RS-7 | Verification debt | Fix `cargo fmt` diffs and 3 strict clippy lints in auth-svc test code | 0.4 | All three checks exit 0 |

## Frontend optimizations

| Order | Finding | Action | Depends on | Verification criteria |
|---:|---|---|---|---|
| FE-1 | PERF-18 | Cap/paginate task-discussion ids or move to POST body; invalidate only affected task ids | 0.3 | URL < proxy limit at 2000 tasks; no 414/431; refetch count proportional to affected tasks |
| FE-2 | PERF-19 | Batch replay dispatch and coalesce `setQueryData`, not only `invalidateQueries` | 0.3 | 100-200 event replay causes bounded cache callbacks; no visible long task >50 ms in profile |
| FE-3 | PERF-20 | Stabilize mobile hook array identity so memoized screens do not reparse on every render | 0.3 | Keystroke profile with several loaded pages shows no full-thread reparse |
| FE-4 | PERF-21 | Memoize availability transforms on `users`/`data`; compute hidden/busy slices once | 0.3 | 5k-user fixture renders in bounded time; 30s poll does not trigger full recompute unnecessarily |
| FE-5 | PERF-22 | Avoid duplicate envelope parse in web chat; narrow sticky invalidations | 0.3 | `parseChatEnvelope` call count halves for media bubbles; Ack/Ignore no longer triggers 8 overlapping refetch roots |
| FE-6 | Bundle verification | Restore deterministic frontend toolchain, run clean production build and re-measure chunks | 0.4 | Clean build succeeds; initial JS < current 790 KiB main + 259 KiB react baseline or regression explained |

## Infrastructure optimizations

| Order | Finding | Action | Depends on | Verification criteria |
|---:|---|---|---|---|
| INF-1 | PERF-01 | Unify host-build and registry deploy paths or explicitly document which is authoritative | 0.1 | One approved artifact/digest set per environment |
| INF-2 | PERF-22 | Add CPU and hard memory limits to application services; keep `memory.low` reservations for stateful services | Capacity test | No CPU throttling under normal load; no OOM kills; dashboards show headroom |
| INF-3 | Redis sizing | Replace stale 7-day/2000 replay assumptions with measured `INFO memory` + `ZCARD`; move off-host before exceeding 8k weekly actives | 0.3 | Redis memory headroom maintained; `noeviction` failures alert before presence/rate-limit impact |
| INF-4 | SPOFs | Plan managed Redis, multi-broker Kafka RF≥3, ws-gateway scale-out/routed mode, redundant LiveKit | Capacity test | Controlled restart of one component does not drop sessions or lose replay |
| INF-5 | External TLS edge | Verify shared nginx-proxy HSTS/keep-alive/TLS settings outside this repo | 0.1 | External config reviewed; HSTS and HTTP/2/keep-alive confirmed |
| INF-6 | Observability | Restore Prometheus reload/rules, Alertmanager sink, cAdvisor visibility (historical staleness in `docs/operations/DEPLOYMENT_AND_INFRASTRUCTURE.md:86-121`) | 0.3 | All intended rules loaded; alerts deliver to valid sink |

## Code cleanup

| Order | Finding | Action | Depends on | Verification criteria |
|---:|---|---|---|---|
| CL-1 | Dependency hygiene | Fix npm override comparator, restore frontend lockfile install, re-run npm audit | 0.4 | Typecheck/lint/test/audit run with deterministic versions |
| CL-2 | Obsolete artifacts | Remove verified backups, empty k6 tokens file, unreferenced result JSONs, blank line at EOF | Owner check | No referenced path breaks; docs updated |
| CL-3 | Documentation drift | Update Rust migration status/parity docs after live fleet confirmation | 0.1 | Docs match `Makefile:461-462` and exceptions file |
| CL-4 | Donation duplication | Owner decision: port parity or retire AEIV code and duplicate helpers | FUNC-01 | One supported donation path; no dead compatibility shim without explicit 410 contract |
| CL-5 | Complexity | Refactor high-cyclomatic functions under tests only | Test coverage exists | Behavior-equivalent tests pass; no API change |

## Long-term architectural improvements

1. Finish or formally retire the Rust migration per service; remove exceptions only after differential parity tests pass.
2. Replace cross-service HTTP dependency inside DB transactions with pre-fetched data or event-driven local projections.
3. Introduce a shared internal contract layer for rate limiting, authz versioning and donation state so Python/Rust parity is enforced by tests, not conventions.
4. Move ws-gateway from broadcast singleton to routed mode with multiple gateways only after `delivery-svc` and partition assignment are benchmarked.
5. Establish continuous load testing with the pprof and outbox baselines as regressions gates; never infer improvement from isolated microbenchmarks.
6. Adopt a single deploy artifact path with immutable digests, clean-tree enforcement and automated mixed-fleet detection.

## Dependencies between phases

```text
Phase 0 -> Critical fixes -> High-impact performance -> DB/Rust/Frontend/Infra -> Cleanup -> Long-term architecture
```

Do not enable Rust auth-svc, billing-svc or task-svc while FUNC-01 through FUNC-03 remain open. Do not claim latency improvement without Phase 0 instrumentation and post-change p50/p95/p99 comparison. Do not remove compatibility layers before an owner-approved parity or retirement decision.
