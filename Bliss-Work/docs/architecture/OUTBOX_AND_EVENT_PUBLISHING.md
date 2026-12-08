# Outbox and event publishing

## Purpose

Single reference for how BlissWork services publish Kafka events from PostgreSQL outbox tables: the table shape, the lease/fencing
protocol, per-key ordering, crash-recovery behaviour, the forward-only lease migrations, what was verified against which kind of
infrastructure, the Phase 6 / 6B distributed-systems verification findings, and what is still open.

Status vocabulary: **Implemented / verified** (executed, evidence named) · **Implemented / unverified** (in source; no execution
evidence) · **Not implemented** · **Blocked** (cannot run in the available environment) · **Unknown**. Nothing in this document is
**Deployed**: the lease work is uncommitted source (`git status` shows the seven `*_outbox_publish_leases.sql` files as untracked) and
no source claims it was rolled out to production.

## Scope

In scope: the transactional outbox in the Go, Python and Rust services; the shared Python/Rust/Go helpers; the Phase 5 / 6 / 6B
verification record (crash recovery, failure injection, WebSocket load, ws-gateway startup stability, worker metrics, offline PyPI).
General throughput/latency benchmarks (Redis operation rates, profiling methodology) belong to
[../performance/PERFORMANCE_PROFILING_AND_BENCHMARKS.md](../performance/PERFORMANCE_PROFILING_AND_BENCHMARKS.md); only the Kafka
batch-publish numbers that justified a design decision are kept here. WebSocket protocol design is in
[WEBSOCKET_ARCHITECTURE.md](WEBSOCKET_ARCHITECTURE.md); Redis usage in [REDIS_AND_SCALABILITY.md](REDIS_AND_SCALABILITY.md).

## Headline status (2026-12-05)

* Lease protocol: **Implemented** in all seven outbox-owning services, now including **owner-fenced lease renewal** and **release-on-cancel** in the Python, Rust and Go workers. Real-PostgreSQL evidence exists for claim contention, lease expiry/reclaim, stale-owner fencing, renewal, per-key ordering after a crash, and live worker-process fault injection for all five Python pollers (task-svc's under the full scenario set, billing/sticky/integrations/auth under the frozen-broker scenario), plus Rust and Go OS-process SIGKILL (section 6.8). All of it ran on isolated local stacks against uncommitted source.
* Delivery semantics are **at-least-once**. Exactly-once is not claimed anywhere. Consumers must deduplicate by event id.
* Phase 6B: **BLOCKED — CRITERION 10 NOT FULLY VERIFIED; Phase 7 not authorized** (state after the thirteenth pass, 2026-12-05). Exit criteria: **12 verified (some on historical evidence), 0 partially verified, 1 not asserted verified (criterion 10: no known failing suite, confirmatory full-matrix run outstanding)**. This supersedes the earlier "8/13 verified, 4 partial" count; the programme record is in [../ENGINEERING_STATUS.md](../ENGINEERING_STATUS.md) §3.
* Still not verified: consumer-lag backpressure, reconnect storms, multi-node gateway, admin-token behaviour with Redis down; frozen-broker injection of the Go and Rust workers as separate processes (covered by OS-kill, stop-signal and renewal tests instead); Rust messaging-svc's own poller has no per-key live-lease skip (section 8).

## 1. The outbox pattern in this system

A service writes its domain change and an `outbox` row in the **same database transaction**. A background poller in the same service
claims unpublished rows, publishes them to Kafka (`acks=all`, lazy producer connection, idempotent producer, key-compatible partitioning),
and marks them published only after the broker acknowledges. Kafka is therefore never written inside a request path
(task-svc docstring: the poller "is the ONLY path that emits events to Kafka").

### 1.1 Table shape

Base table (task-svc `001_init.sql`; other services equivalent): `id uuid PK`, `topic text`, `kafka_key text`, `payload jsonb`,
`created_at timestamptz DEFAULT now()`, `published_at timestamptz`. Added later:

| Column | Added by | Meaning |
|---|---|---|
| `publish_attempts integer NOT NULL DEFAULT 0` | per-service `*_outbox_dead_letter` migration (task-svc `008`, messaging-svc `0017`, auth `0011`, billing `0005`, integrations `0011`) | failed drains so far |
| `dead_lettered_at timestamptz` | same | row set aside; never claimed again, never deleted |
| `publish_error text` | same | last failure reason, truncated to 500 chars (`_MAX_REASON`) |
| `lease_owner text` (nullable) | `*_outbox_publish_leases` migrations (section 3) | unique per-claim fencing token (uuid) |
| `lease_until timestamptz` (nullable) | same | lease expiry, `now() + 30 s` at claim |
| `next_attempt_at timestamptz` | messaging-svc `0042`/`0043` only | per-row retry backoff (Go/Rust messaging pollers) |

Indices: partial `idx_outbox_unpublished`/dead-letter index from the earlier migrations, plus the recovery index added by every lease migration:
`idx_outbox_lease_recovery ON outbox (lease_until, created_at) WHERE published_at IS NULL AND dead_lettered_at IS NULL`.
Consumer-side dedup table in task-svc: `consumed_events(event_id uuid PK, consumed_at)`.

### 1.2 Lease protocol (every rule)

Reference implementation: `services/shared/outbox_dlq/outbox_dlq.py` (`claim_rows`, `complete_rows`, `release_failed_rows`, `drain_lock`); Rust:
`rust-services/crates/bliss-outbox` (`claim_with_lease_tx`, `mark_published_with_lease_tx`, `record_publish_failure_with_lease_tx`) driven by
`bliss-outbox-worker`; Go: `services/messaging-svc/internal/store/outbox_drain.go`, `services/notification-svc/internal/outbox/outbox.go`.

1. **Claim** — one short transaction selects unpublished, non-dead-lettered rows whose lease is absent or expired
   (`lease_until IS NULL OR lease_until <= now()`), `ORDER BY created_at LIMIT :limit FOR UPDATE SKIP LOCKED`, then `UPDATE`s them with a fresh
   random `lease_owner` token and `lease_until = now() + 30 s` (`LEASE_SECONDS = 30`; Rust `OutboxTx::LEASE_SECONDS = 30`; Go literal `interval '30 seconds'`).
   The caller **commits before any Kafka/network I/O**.
2. **Oversize check** — rows over the publish limit are quarantined (`dead_lettered_at`, `publish_error`) before reaching the producer, inside the claim transaction.
3. **Publish outside any DB transaction.** No row lock and no transaction is open across the Kafka round trip.
4. **Complete** — a separate short transaction: `UPDATE … SET published_at = now(), lease_owner = NULL, lease_until = NULL WHERE id = ANY(:ids) AND lease_owner = :owner AND published_at IS NULL AND dead_lettered_at IS NULL`. `published_at` is written only after broker acknowledgement. The ownership predicate means a worker whose lease was reclaimed
   updates **zero rows** (fencing).
5. **Failure** — same ownership predicate: `publish_attempts + 1`, `publish_error`, clear the lease, and set `dead_lettered_at` when `publish_attempts + 1 >= MAX_PUBLISH_ATTEMPTS`
   (600; Python `outbox_dlq.py`, Rust `DEFAULT_MAX_PUBLISH_ATTEMPTS`, Go notification `maxPublishAttempts`; "about five minutes of continuous failure at 500 ms ticks").
   A failed owner's stale update affects zero rows.
6. **Release the rest of the claim (6B fix).** Publishing stops at the first failure, so the unattempted tail of the claim has its lease cleared
   (owner-fenced, **no attempt charged**). Before the fix, one failing row stalled every row behind it for 30 s per failure.
7. **Crash** — a dead worker leaves an expired lease; the next worker reclaims it automatically (after up to 30 s).
8. **Per-key order (6B fix).** A row is **not claimable while another live lease exists on its `kafka_key`**
   (`WITH live AS MATERIALIZED (SELECT DISTINCT kafka_key … lease_until > now() AND published_at IS NULL AND dead_lettered_at IS NULL) … AND NOT EXISTS (SELECT 1 FROM live WHERE live.kafka_key = outbox.kafka_key)`).
   Only that key waits for lease expiry; other keys keep flowing. An earlier correlated `NOT EXISTS` form was quadratic (20,000-row test 42 s); the materialised form takes 0.6 s.
9. **Cancellation (Go, 6B fix).** On context cancellation mid-publish the lease is released on a detached 5 s context (`context.WithoutCancel` + timeout) and **no attempt is charged** (cancellation is not a broker verdict). Previously the release used the cancelled context, failed, and a restarted worker published nothing for 30 s. (Rules 13-14 add renewal and the Python/Rust equivalents; rule 12 the Go claim lock.)
10. **Single-drainer lock (B-AUTH-16).** To keep per-key publish order across replicas, one replica drains per cycle: a **session-level** `pg_try_advisory_lock(hashtext(key)::bigint)` on a dedicated AUTOCOMMIT connection
    (`drain_lock` in Python; `bliss_db::Db::try_session_advisory_lock` in Rust) for the whole cycle; `False`/`None` means skip this cycle. A dead process or connection drops the lock. Leases protect a crashed worker's rows; the lock protects order
    (`SKIP LOCKED` alone would let replica B publish newer rows of a key while A is still sending/retrying older ones).
    Python lock keys: `taskboard:task:outbox-drain`, `taskboard:billing:outbox-drain`, `taskboard:sticky:outbox-drain`, `taskboard:integrations:outbox-drain`, `taskboard:auth:outbox-drain`; Rust keys are `DRAIN_LOCK_KEY` (auth-svc) / `OUTBOX_LOCK_KEY` (sticky, integrations) constants and `WorkerConfig.lock_key` for the shared worker.
    Go messaging-svc and notification-svc take **no whole-cycle lock**; they rely on leases plus the per-key live-lease skip, **plus a transaction-scoped `pg_advisory_xact_lock(hashtext('<svc>:outbox-claim'))` around the claim only** (rule 12) **[tree: `outbox_drain.go` l.92, `outbox.go` l.171]**.
11. **Backoff** — poll interval 500 ms (`_POLL_INTERVAL`, Rust `DEFAULT_POLL_INTERVAL`); on publish failure exponential backoff capped at 30 s (`_BACKOFF_CAP`, `DEFAULT_BACKOFF_CAP`); consecutive-failure logging is throttled (every 10th). Batch size 100 (Python `claim_rows(db, 100)`, Rust `DEFAULT_BATCH_SIZE`); Go messaging claims up to 500 per batch.
12. **Claim lock in the Go services (6B, 2026-12-04).** Claim → lease-UPDATE → commit are separate round trips, so a second replica cannot see the first's *uncommitted* lease and the live-key filter (rule 8) did not exclude the key: messaging-svc published a key out of order in 4 of 8 two-replica runs (HEAD 0/8). A transaction-scoped advisory lock around the claim only (dies with the claim or the process; does not serialise publishing of different keys) fixed it: 16/16 runs, 0 inversions; the notification ordering test fails 6/6 without it. Per-key order after the claim commits still depends on rule 8.
13. **Lease renewal (6B seventh pass; Python `renew_lease`/`start_lease_renewal`, Rust `renew_lease_with_lease_tx` + `RenewalGuard` with `WorkerConfig.lease_renew_interval`/`DEFAULT_LEASE_RENEW` = 10 s, Go `renewLease` in messaging `Store.Drain` and notification `publishBatch` **[tree]**).** While a batch is being published a background task/goroutine extends `lease_until` every 10 s (a third of the lease) with an owner-fenced `UPDATE … WHERE lease_owner = :token AND published_at IS NULL AND dead_lettered_at IS NULL`, each in its **own short statement/transaction** (nothing open across Kafka). It stops when the publish ends (also on cancellation and every error path), stops by itself on 0 matched rows (claim completed, released or **reclaimed by another owner**) and after a maximum (300 s Python/Rust, 5 min Go: `leaseRenewMax`); a failed renewal is retried on the next tick. Renewal never publishes or completes, so ordering and at-least-once are unchanged. Before it, a publish longer than 30 s was protected only by the whole-cycle drain lock (Python/Rust) or not at all (Go: another replica could take the rows after 30 s).
14. **Release on cancellation / shutdown (6B fifth-sixth pass).** On cancellation the rows already acknowledged are marked published and the rest of the claim is released **without charging an attempt**, owner-fenced: Rust `OutboxTx::release_claim_with_lease_tx` (the publish races the shutdown signal in `bliss-outbox-worker`); Python shared `outbox_dlq.release_claim` (task-svc) and `release_on_cancel` (billing, sticky, auth, integrations; shielded `except asyncio.CancelledError`); producer `stop()` bounded to 5 s in every Python poller. A hard SIGKILL still waits for lease expiry (about 30 s).

Publish limit: Python `MAX_PUBLISH_BYTES = 1 << 20` (1 MiB, "must stay at or below the broker's `message.max.bytes`"); Rust `DEFAULT_MAX_PUBLISH_BYTES = 900_000`. See discrepancies in section 8.

### 1.3 Delivery semantics and consumer duty

At-least-once. A worker can publish, then die (or lose the completion commit) before `published_at` is written; a later worker republishes **the same row identity**.
Consumers dedupe on event id (task-svc `consumed_events`, sticky-svc consumer dedup). Per-key order is preserved for first occurrences; duplicates can reappear later.

### 1.4 Python publish strategy (task-svc)

`TASK_SVC_OUTBOX_CONCURRENT_PUBLISH` (env, default `0`): `0` = strict serial `send_batch_stop_on_failure` (HEAD semantics, nothing behind a failed row is offered to the broker);
`1` = key-aware concurrent `send_batch_and_wait` (different keys concurrent, a key's rows strictly serial, stop a key at first failure, tail returned as `NotAttempted`).
Owner decision (6B second pass): **stays opt-in**. Both live chaos runs under the concurrent sender passed, but that was judged insufficient to flip the default. The Phase 6 "3.29x" headline therefore does **not** apply to the default Python path.
Only task-svc reads this flag (grep).

## 2. Implementation matrix

Status per the outbox implementation matrix and final readiness reports, adjusted for the 6B follow-ups. "Lease migration" = section 3.

| Service / runtime | Source | Behaviour | Status | Lease migration |
|---|---|---|---|---|
| Shared Python helper | `services/shared/outbox_dlq/outbox_dlq.py` | claim/complete/release/drain_lock/quarantine | Implemented / verified (shared suite 35 → 50 → 51 → **53** PG tests incl. `release_claim` and renewal/stale-renewal; `test_outbox_lease_pg.py`) | — |
| Python task-svc | `services/task-svc/app/outbox.py` | shared helper, `drain_lock`, serial default | Implemented / verified (offline suite **539 passed + 1 Docker-socket error**, 2026-12-04 (538 was the earlier second-pass count); the error test passes in a disposable Docker daemon, 5/5 task-svc testcontainers group 2026-12-05; live chaos runs) | `021` |
| Python billing-svc | `services/billing-svc/app/outbox_poller.py` | shared helper, `drain_lock` | Implemented / verified (own suite 173 passed 2026-12-05 (289 before donation tests were removed); `test_outbox_cancel_release.py`; live frozen-broker run) | `0013` |
| Python sticky-svc | `services/sticky-svc/app/outbox.py` | shared helper, `drain_lock`, release-on-cancel, renewal | Implemented / verified (suite green 2026-12-05; PG cancel test; live frozen-broker run) | `006` |
| Python integrations-svc | `services/integrations-svc/app/outbox_drain.py` | shared helper, `drain_lock`, release-on-cancel, renewal | Implemented / verified (suite green; PG cancel test; live frozen-broker run) | `0023` |
| Python auth-svc | `services/auth-svc/app/events/poller.py` | shared helper, redaction retained, `drain_lock` | Implemented / verified (Python auth suite 1571 passed in one invocation 2026-12-05; PG cancel test; live frozen-broker run; the 146/126 PG figures are the **Rust** auth-svc suite) | `0040` |
| Rust shared worker | `rust-services/crates/bliss-outbox-worker/src/lib.rs` (+ `bliss-outbox`) | lease claim, fenced complete/fail, whole-cycle session lock, depth sampling | Implemented / verified at unit level (clippy `-D warnings`); PG verification only via auth-svc | needs lease columns in each consumer schema |
| Rust task-svc, billing-svc, notification-svc | use `bliss-outbox-worker` | shared protocol | Implemented / verified for `OutboxWorker` itself (billing-svc PG test binary: live metrics, two-replica order, abort recovery, stop-signal, renewal, OS-process SIGKILL, stale renewal); task/notification call sites compile + unit | task `021`, billing `0013`; notification: `008` (Go notification-svc migration; that the Rust service uses the same database is not confirmed here) |
| Rust auth-svc | `rust-services/auth-svc/src/events.rs` | lease claim, redaction outside txn, session lock | Implemented / verified (146/146 on real PG 17 on 2026-12-04 incl. 5 new multi-replica/lock tests; 126/126 on 2026-12-05) | `0040` |
| Rust integrations-svc | `rust-services/integrations-svc/src/workers.rs` | lease claim, session lock | Implemented / verified on PG 17 (33 tests 2026-12-04, re-run 2026-12-05); the session-lock call site is statically reviewed + compile-checked | `0023` |
| Rust sticky-svc | `rust-services/sticky-svc/src/workers.rs` | lease claim, session lock | Implemented / verified on PG 17 (1 test 2026-12-04/05); session-lock call site statically reviewed + compile-checked | `006` |
| Rust messaging-svc | `rust-services/messaging-svc/src/outbox_poller.rs` | **legacy-style poller**, not the shared worker: claim on every replica, `next_attempt_at` + lease, retries forever, quarantines only never-fitting rows | Implemented / unverified; reference lease design. Source claim query has **no per-key live-lease skip** (grep) | `0050` |
| Go messaging-svc | `services/messaging-svc/internal/kafka/outbox.go`, `internal/store/outbox_drain.go` | lease claim before `WriteMessages`, fenced complete/fail, detached-context release | Implemented / verified (store, kafka package ×5, renewal, OS-process kill; full messaging suite **24 packages ok** 2026-12-05 after test-harness fixes) | `0050` |
| Go notification-svc | `services/notification-svc/internal/outbox/outbox.go` | lease claim, fenced complete/fail, detached release, `Enqueue` | Implemented / verified (`internal/outbox` 5/5 on PG 17: cancellation, two-replica ordering, metrics scrape, renewal, stale renewal; 5 packages ok 2026-12-05) | `008` |
| Go sticky-relay | `services/sticky-relay/internal/emit/producer.go` | producer only, no DB outbox | Not an outbox | n/a |
| Rust email-worker relay | `rust-services/email-worker/src/relay.rs` | durable claim/release relay, not a Kafka outbox | Not an outbox | n/a |
| ws-gateway redrive/delivery | `rust-services/ws-gateway/src/redrive.rs`, Go delivery paths | delivery/redrive state | Not an outbox (needs its own protocol review) | n/a |

The Rust services reuse the Python/Go service migration files (the repo has no separate Rust `.sql` with lease columns).
Services directly publishing outside an outbox (direct workers) exist; the inventory report only says "active Kafka publication exists across Rust, Go, and Python outboxes and direct workers".

## 3. Migrations (operationally relevant)

All seven are forward-only, idempotent (`ADD COLUMN IF NOT EXISTS`, `CREATE INDEX IF NOT EXISTS`), byte-identical in body
(identical sha256 `a977214f…ef7` for six of them; task-svc `021` differs only by a leading comment) and add exactly: `lease_owner text`, `lease_until timestamptz`, and the partial recovery index above.

| Service | File |
|---|---|
| task-svc | `services/task-svc/migrations/021_outbox_publish_leases.sql` |
| billing-svc | `services/billing-svc/migrations/0013_outbox_publish_leases.sql` |
| integrations-svc | `services/integrations-svc/migrations/0023_outbox_publish_leases.sql` |
| sticky-svc | `services/sticky-svc/migrations/006_outbox_publish_leases.sql` |
| auth-svc | `services/auth-svc/migrations/0040_outbox_publish_leases.sql` |
| messaging-svc | `services/messaging-svc/migrations/0050_outbox_publish_leases.sql` |
| notification-svc | `services/notification-svc/internal/db/migrations/008_outbox_publish_leases.sql` |

**Rollout order and hazards**

* Columns are nullable and unused by old code, so the migration is backward compatible at the schema level. The hazard is behavioural: an **old worker that holds a transaction/row lock across the Kafka publish** must not run concurrently with new lease workers against the same outbox (they cannot see each other's leases). Drain or stop old workers (and old replicas) before starting lease workers. Migrate first, then roll workers.
* Rollback: the columns can stay; reverting the code is safe once no lease-holding worker is running. Outstanding `lease_owner/lease_until` values on rows only delay claims by at most 30 s for lease-aware code and are ignored by old code. No source documents a column-drop rollback; none is needed.
* **Mixed Python/Rust fleet**: the Rust ledger checksum must equal the Python one for every migration file (`rust-services/crates/bliss-db/tests/migration_checksums.rs`, reference data `tests/data/py_migration_checksums.json`, >= 150 entries). The registry was regenerated for the lease migrations (all seven present; `0050` checksum matches the file on disk). Test result reported: 2 checksum tests passed (when the registry was regenerated).
* **Edited applied migrations — RESOLVED 2026-12-04 (fifth pass).** `services/messaging-svc/migrations/0046_ext_mail.sql` and `0047_ext_mail_hardening.sql` had uncommitted edits (the inline `DO $rls$` org-isolation loop replaced by `apply_org_isolation()` calls, deliberate FUNC-07 remediation; one earlier edit also removed an unmatched `$rls$;` terminator). The runner (`store.go` `migrationAlreadyApplied`, unit-tested by `TestMigrationAlreadyAppliedRejectsChangedChecksum`) compares a SHA-256 per file with `schema_migrations` and refuses to start on a mismatch, and has no allowlist. Fix: both files **restored to the committed bytes** (`git diff HEAD` empty **[tree 2026-12-05: neither file is modified]**) and the same remediation shipped as new additive `0051_ext_mail_org_isolation_helper.sql` (re-applies the idempotent helper to all 12 tables: 8 + 4), plus two explicit `GRANDFATHERED_INLINE_RLS` entries in `scripts/check-migrations.mjs` (`npm run check:migrations` passes). **Upgrade verified (sixth pass, isolated PG 17, NOSUPERUSER/NOBYPASSRLS role):** phase A applied the HEAD migrations up to 0049 and seeded an `ext_mail_audit` row; phase B ran the working-tree migrations on the same database — `Migrate` OK, ledger checksums of 0046 (`f3831e84bdcb…`) and 0047 (`1bf60c22d102…`) accepted unchanged, 0050 and 0051 applied, all 12 tables have exactly one `org_isolation` policy with ENABLE+FORCE RLS, the row survives and isolates (bypass 1, own org 1, other org 0, no org 0), second run idempotent. **Open:** owner confirmation of the `0051` number; which migration state production has applied is still **Unknown** (never inspected).* The earlier `0040_outbox_retry_recovery`, `0042_outbox_wakeup_and_backoff`, `0043_outbox_row_rejections` (messaging) define the `next_attempt_at`/rejection columns the Go/Rust messaging pollers use; they are not part of the lease work.
* Messaging migration `0049` (opt-in snapshot) is intentionally one-shot and protected by the migration ledger; running it as raw repeated DDL (as the test harness did) is invalid (see section 8).

## 4. What was verified against what

| Evidence | Infrastructure | Result | Date / source |
|---|---|---|---|
| Lease claim contention (two concurrent txns, one row) | **real PostgreSQL 17** (isolated container) | exactly one lease won, other got 0 rows | Phase 5 |
| Lease expiry / reclaim; stale-owner completion | real PostgreSQL 17 | B reclaims after A's lease expires; A's `complete` updates 0 rows; B completes; final `published`, no owner | Phase 5 |
| Migration checksum parity | no DB | 2 tests passed | Phase 5/6 |
| `services/shared/outbox_dlq/tests/test_outbox_lease_pg.py` (claim, expiry, fencing, 40-row concurrent claims never overlap, poison dead-letter, release-rest-of-claim ×2 regressions, per-key order) | real PostgreSQL 17 | shared suite 35/35 (supplied status in the final 6B report; not repeated in the continuation pass) | 6B |
| Python lease SQL on asyncpg | real PostgreSQL 17 (offline wheelhouse) | original `(:seconds || ' seconds')::interval` raised `expected str, got int` on every non-empty claim; fixed to `:seconds * interval '1 second'`; regression test added | 6B |
| task-svc offline suite (real PG 17 + real Redis 7.4, `--internal` network) | real PG/Redis, no Kafka | 538 passed, 0 failed, 1 error (`test_migration_014_cleans_only_expired_orphans…` uses testcontainers; no Docker socket offline); first run 20 failed | 6B |
| Rust auth-svc PostgreSQL suite | real PG 17 | 141/141 then 146/146 (supplied status) | 6B |
| task-svc `OutboxPoller` as live OS processes | **real PG 17 + real Kafka 3.9**, Docker `--internal` network | see section 5 (chaos runs) | 6B second pass |
| messaging-svc store outbox tests | real PG | pass; Go `TestDrain_InterruptedWorkerLeavesRowsForTheNext` verified by its PG test | 6B |
| notification-svc | none (no tests) | compile/vet only | 6B |
| Kafka broker suite (Rust `bliss-kafka` `tests/broker.rs`) | real Kafka 3.9.0 KRaft single node | 8 passed, 1 flaky (SCRAM-SHA-512 transport failure). Covered: wrong password, unknown topic, unreachable broker, empty batch, listener isolation, PLAIN, SCRAM-256, SCRAM-512, Kafka-Go partition ordering | Phase 6 (re-run blocked in 6B by memory guard) |
| sticky-svc consumer dedup + per-key order | real PG + real Kafka | 1/1 passed | Phase 6 |
| Task participant behaviour (set-based `unnest(uuid[])` insert, `ON CONFLICT (task_id, assignee_id) DO NOTHING`, one `executemany` outbox insert in the caller's transaction) | real PG 17.11, non-superuser role, RLS active | focused task suite incl. `test_add_participants.py` passed; no rollback defect found | Phase 5 |
| Go channel creation (single txn, `unnest(uuid[])` member insert) | real PG 17.11, `messaging_phase5` NOSUPERUSER NOBYPASSRLS | 6 tests passed | Phase 5 |
| Rust shared Kafka/outbox/worker units | none | 23 passed (Kafka 18, outbox 3, worker 2) | Phase 6 |
| Python modified pollers (auth/billing/sticky/integrations) | real PG 17 + Redis 7.4 (sandbox runner) | superseded: suites run from the third pass (billing 288 → 173, sticky 107/108, integrations 224/225, auth 685 + 624 → 1571 in one invocation) plus new `test_outbox_cancel_release.py` ×4 (publish hangs after one record → cancel → 5 unpublished, 0 leased, 0 attempts; replacement publishes all 5 in order; **discriminating**: billing fails with the handler disabled) | 6B passes 3-11 |

**Retained but non-authoritative:** Phase 5/6 reports disagree about the crash matrix. The Phase 5 crash-recovery reports say scenarios
beyond lease/fencing/contention were "not executed / Kafka unavailable"; the Phase 6 reports mark A–H "VERIFIED" at unit/integration level. The honest reading: only the PG-level lease/fencing/contention scenarios were real-DB at Phase 5;
the broker-level scenarios were later executed live for task-svc only (section 5). Where a Phase 6 report says "Verified (unit)", it means a fake producer, not a broker.

## 5. Crash-recovery behaviour

### 5.1 Scenario matrix (current best evidence)

| Scenario | Behaviour | Evidence |
|---|---|---|
| Crash before claim commit | transaction rolls back; row stays claimable | protocol review only |
| Crash after claim commit, before publish (worker death after lease) | rows stay unpublished; reclaimable after lease expiry (30 s) | **real PG 17, SQL level** (B cannot claim while lease live, reclaims after expiry, no row lost); **live** task-svc SIGKILL run: 6,000/6,000 delivered, recovery 28.4–32.8 s |
| Crash during publish | lease expires; duplicate possible, row durable | live SIGKILL run (duplicates 52–100) |
| Publish succeeded, crash/failure before completion | row republished with the same identity | SQL level (same id claimed and "published" twice); **live** PG restart: 100 duplicates (rows whose completion commit was lost) |
| Old worker completes/fails after reclaim | ownership predicate rejects it (0 rows) | real PG 17 |
| Completion transaction failure | row stays unpublished, lease eventually expires | live PG restart run (recovery 30.5 s = lease length) |
| Competing workers | `SKIP LOCKED` + leases + (where present) advisory lock; second claim returns `[]` | real PG 17 (40 rows, never overlap) |
| Kafka broker down / restart mid-drain (live worker) | worker stays alive; rows pending/leased; no error loop (0 `outbox_poll_error`); drains after broker returns | **live**: 400 rows, 15 s stop; 400/400, 0 missing, 0 duplicates, order intact, 0 stuck leases, 0 dead-lettered; recovered 4.4 s after broker return. Concurrent sender, 20,000 rows: 20,000/20,000, recovered 13.3 s |
| PostgreSQL connection exhaustion (27 of 27 non-superuser slots held) | worker alive, 1 logged error (log suppression holds), no connection growth | live; 300/300, 0 dup, order intact; recovered within 30 s backoff cap |
| Poison row | dead-lettered at attempt MAX, never claimed again, row retained | real PG 17 |
| Per-key order after a crash | survivor must not publish newer rows of a key before the dead worker's older rows | first live SIGKILL run **violated** order; fixed (section 1.2 rule 8); re-run order **true**; Python PG tests 35/35, Rust auth 146/146, messaging store outbox tests |
| Lease expiry during a long publish | **lease renewal (rule 13)** keeps the in-flight batch's lease at ≈29 s; a stale worker whose claim was reclaimed cannot renew or complete | live 50 s frozen-broker run, 2 replicas: lease sampled 28.9-29.8 s through the pause (it expired at 30 s before renewal), 2,000/2,000, 0 duplicates, converged 1.3 s after unpause; Rust billing PG test 30.0 → 29.9 s four seconds into a slow publish; stale-renewal tests in Python, Rust and Go (section 6.8) |
| Worker shutdown (SIGTERM) | graceful stop waits 5 s; Go releases leases on a detached 5 s context; Python/Rust release on cancel (rule 14) | live: healthy broker exit 0.2-0.4 s, 0 leases; **frozen broker exit ≈10 s (was >45 s), 0 leases** (section 6.8) |
| Worker killed (SIGKILL, OS process) | rows stay leased; replacement gets 0 until lease expiry; recovers in order; the dead worker's written rows are republished (duplicates) | Python task-svc 6,000 rows ×2 replicas 28.4-32.8 s; **Go 30.0 s, Rust 30.5 s** (5 rows, 0 stuck leases) |
| Network-level ack loss | producer retries internally; lease held by renewal | TCP proxy, 50 s of dropped broker→client bytes: 400/400, order intact, 0 stuck leases; **no duplicate observed**, so the duplicate path rests on the seam-level injection (3 lost acks → exactly 3 duplicates) |

Live-run method (task-svc only): `services/task-svc/scripts/outbox-chaos.py` runs the real `OutboxPoller` as separate OS processes against real PG 17 and real Kafka 3.9 on a Docker `--internal` network (own `chaos-*` containers, removed afterwards; worker role `task_app` NOSUPERUSER NOBYPASSRLS); faults via `docker stop/start/restart` and `kill -9`; correctness read **from the Kafka topic itself** (every row present, per-key first-occurrence order gapless, duplicates counted). Raw JSON in `~/ws-load-test-keys/results/chaos-*.json` (outside the repo, not retained in the tree).
Flawed runs discarded: `pgrep`/`pkill` absent in the slim image (kill silently did nothing; connection holder crashed on the limit); a verification read of Kafka racing the broker restart returned 0 messages although end offsets were 400 (reader, not data loss; verifier now retries once).

### 5.2 Defects found by the live/offline runs (all fixed in uncommitted source)

1. Python lease SQL never worked on asyncpg (above).
2. One failed row left its whole claim leased 30 s (Python `release_failed_rows`, Rust `record_publish_failure_with_lease_tx`; surfaced as two "pre-existing" Rust auth-svc failures originally blamed on DNS).
3. Cross-replica single-drainer advisory lock (B-AUTH-16) had been removed from the five Python `_drain_once`s; restored as the session-level `drain_lock`. Rust whole-cycle lock restored (`bliss-outbox-worker`, auth-svc, sticky-svc, integrations-svc): PG-verified only for auth-svc, compile-checked for the rest.
4. `send_batch_and_wait` continued past failures and could publish a key's rows out of order or twice; replaced by key-aware sender + strict serial `send_batch_stop_on_failure`.
5. Per-key order violated after a crash (rule 8).
6. Go workers cancelled mid-publish left rows leased 30 s (rule 9).
7. (Third pass, regressions in the lease rewrite) messaging-svc and notification-svc could publish a key out of order with two replicas (rule 12); notification-svc left a failed batch leased 30 s because `recordPublishFailure` bumped the attempt counter but never cleared `lease_owner/lease_until` (found by the new notification outbox tests).
8. Python and Rust workers did not release on cancellation and could not stop while the broker was frozen (SIGTERM not honoured in 45 s; a forced stop left ≤100 rows leased ≤30 s): fixed in the fifth/sixth pass (rule 14). A killed worker's buffered write can still land **after** its replacement's rows (a duplicate "behind" newer rows) — inherent to lease takeover without broker-side fencing; consumers must dedupe on event id.

`_drain_once_legacy` methods remain defined in task, billing, sticky and auth Python pollers; grep finds no caller. Treat as dead code to remove, not as an alternative path.

## 6. Phase 6 / 6B findings

### 6.1 Kafka batch publishing (Phase 6, historical)

Isolated Kafka 3.9.0 KRaft single node, 6 partitions, topic `bk-test`, 100-byte payloads, 40 distinct keys, plaintext, Rust `bliss-kafka` Producer, `acks=all`, idempotence on.
Throughput (msg/s) for the concurrent batch sender: batch 1 = 12; 10 = 129; 50 = 279; **100 = 495 vs 151 sequential = 3.29x**; 500 = 408. Sequential was measured at 100 only.
Caveats: Rust producer only; the Python `send_batch_and_wait` was "structurally equivalent" and **never benchmarked against a real broker**; the Python default is now serial. No production benchmark was fabricated. Redis operation benchmarks of the same phase are in the performance doc.

### 6.2 Offline PyPI / wheelhouse (6B) — Implemented / verified (mechanism)

Problem: task-svc PG tests could not run offline; `requirements.txt` is version-pinned not hash-pinned and pulls 15 local `../shared/*` path packages.
`services/task-svc/scripts/wheelhouse.sh` + `services/task-svc/wheelhouse.lock.txt` (committed contract; 86 `name==version --hash=sha256:` entries, matches `grep` count):

| Command | Network | Effect |
|---|---|---|
| `scripts/wheelhouse.sh build` | connected, once | in the digest-pinned `python:3.13-slim` (CPython 3.13, linux/amd64) `pip wheel -r requirements.txt -r requirements-dev.txt setuptools wheel` into `$TASK_SVC_WHEELHOUSE` (default `~/.cache/bliss-wheelhouse/task-svc-cp313-linux-amd64`); rewrites the lock |
| `scripts/wheelhouse.sh verify` | none | re-hash wheels vs lock (`locked=86 present=86 missing=0 hash_mismatch=0`) |
| `scripts/wheelhouse.sh test [pytest args]` | none (`docker network --internal`) | starts Postgres 17 + Redis 7.4 siblings; proves no egress (TCP to pypi.org and `pip download` fail); `pip install --no-index --find-links /wh --require-hashes -r wheelhouse.lock.txt`; installs `shared/*` from source (`--no-build-isolation --no-deps`); `pip check`; runs pytest with `TEST_DATABASE_URL`/`AUTHZ_TEST_REDIS_URL`; never falls back to PyPI |

Gotchas: stale gitignored `build/` and `*.egg-info/` directories in `services/shared/*` made setuptools silently install an **old** `outbox_dlq.py` (the script strips them in its working copy; the directories currently exist in `services/shared/outbox_dlq`); the repo mount is read-only so the build copies `services/` into the container.
Not done: wheel files not committed (rebuilt by `build`); CI wheelhouse cache job (recommended, not wired); the other four Python services have **no hash-locked wheelhouse**; since the third pass (2026-12-04) their suites run through `tools/dev/python-svc-sandbox.sh` (CPython 3.13 container; connected `pip install --target` of the pinned requirements into `~/.cache/bliss-svc-site/<svc>-cp313`, **not hash-locked**; tests on an `--internal` network with throwaway PG 17 + Redis 7.4; repo read-only; no Docker socket). The 1 remaining task-svc error is the testcontainers test (needs a Docker socket); it passes in a disposable Docker daemon (2026-12-05, see ENGINEERING_STATUS ENV-DOCKER) after one stale migration-order assertion was corrected in the test.
Host limits found later: host CPython is 3.14.4, pytest is absent from system Python and auth-svc's venv, wheelhouse targets CPython 3.13; no Go toolchain on host; Rust Redis-live/SCRAM suites need MemAvailable >= 12 GiB (repo guard; observed 11.18 GiB) and must not be bypassed.

### 6.3 ws-gateway stability (6B) — Implemented / verified in the isolated stack

* The "intermittent restarts" report was wrong: the container had `RestartCount=0`, `OOMKilled=false`, `ExitCode=0`, 21 h up; its only stop was a harness `docker compose up` recreate (SIGTERM). No restart policy was added; no gateway code changed.
* The "routed mode starts" claim was never true. `WS_FANOUT_MODE=routed` without `WS_GATEWAY_PUSH_VERIFY_KEY_DELIVERY_SVC` exits 1 in ~4 ms by design (also needs `WS_ADVERTISE_ADDR`). A single-gateway load stack uses `WS_FANOUT_MODE=broadcast` with a stable `WS_BROADCAST_GROUP_ID` (`ws-gateway-load-1`) so a restart resumes from committed offsets.
* **Security defect found and fixed in the test stack:** the load compose's `auth-svc` mounted `./keys`, the **production Ed25519 signing key** directory (gitignored; same dir `docker-compose.prod.yml` mounts), so tokens minted with it would verify against production. Replaced by a static-JWKS container serving only the public half of a throwaway key stored outside the repo (`~/ws-load-test-keys/`). `.env.ws-load` holds a dev token literal and must never be committed (ignored by anchored `/.env.ws-load`; verified not staged).
* `kafka-topic-init` created a single unused topic and exited 1; now creates the five the gateway consumes (`messaging/task/notification/integration.events.v1`, `auth.events`; auto-create is disabled).
* Earlier load failures `ws origin rejected origin=""`: the gateway rejects empty `Origin`; the old `ws-loadgen` sent none.
* Startup repeatability (`rust-services/tools/ws-load/startup-cycles.sh`): 6 graceful + 4 SIGKILL cycles, `/healthz` 0.25–0.28 s, `/readyz` 0.27–0.30 s, authenticated WS `ready` frame 0.32–0.36 s, RestartCount 0, OOMKilled false (a weaker first 5-cycle probe was discarded).
* Handshake/authz checks (`handshake-check.py`, `failure-injection.py auth_expiry authz_stale`): valid token+origin → 101 + `ready`; no/garbage/tampered token → 401; foreign or empty Origin → 403; token expired > 30 s → 401 (a token 2 s past `exp` is **accepted**: `WithAcceptableSkew(30s)` in `services/ws-gateway/internal/auth/auth.go`); `av=1` vs server authz version 5 → 401; 0 leaked connections after close; graceful shutdown with 12 connections exits 0.
* `/readyz` checks **Redis only** (a Kafka-dead gateway still reports ready); broadcast mode warns that parking is disabled (`WS_FANOUT_PARK_TOPIC` empty).

### 6.4 WebSocket load (6B) — Implemented / verified within stated limits

Environment: isolated compose project `ws-load-test` (the `ws-load` profile of `docker-compose.yml`; formerly `docker-compose.ws-load.yml`) on the **same VM that hosts production** (22 GiB, no swap) — figures are lower bounds, not production telemetry. One Go ws-gateway, Redis 7.4, single-broker Kafka 3.9 (6 partitions/topic), `broadcast` fan-out, loopback (no network latency, no TLS, no proxy). Auth is real: EdDSA JWTs minted with a throwaway key, one distinct identity per connection, 10/20/20 random-UUID tenants. Events are real `message.created` records on `messaging.events.v1`, half to connected users, half to decoy UUIDs. Tools: `rust-services/tools/ws-loadgen` (rewritten; the previous version sent every message twice, no `Origin`, and measured send time) and `rust-services/tools/ws-load/ws-load-run.py`. Raw results `~/ws-load-test-keys/results/ws-{100,500,1000}.json` (outside repo).

| Metric | WS-100 | WS-500 | WS-1000 |
|---|---:|---:|---:|
| Established / failed | 100 / 0 | 500 / 0 | 1000 / 0 |
| Unexpected disconnects | 0 | 0 | 0 |
| Ramp / hold | 20 s / 40 s | 40 s / 40 s | 60 s / 40 s |
| Handshake ms p50/p95/p99/max | 1/1/7/8 | 1/1/6/13 | 1/1/6/18 |
| Events to connected users / delivered correctly | 300 / 300 | 600 / 600 | 1000 / 1000 |
| Lost / misdelivered / decoy received / duplicates | 0 | 0 | 0 |
| Delivery ms p50/p95/p99/max | 7/9/20/41 | 7/17/88/140 | 7/8/10/48 |
| Gateway peak RSS | 34 MiB | 55 MiB | 83 MiB |
| Peak goroutines / FDs | 383 / 187 | 1583 / 603 | 3083 / 1370 |
| Peak container CPU % (2 s samples) / CPU s | 11.77 / 3.2 | 20.23 / 7.2 | 27.93 / 12.3 |
| Redis used_memory before → peak | 1.6 → 2.9 MiB | 1.7 → 10.7 MiB | 2.5 → 9.1 MiB |
| Kafka consumer lag before/after | 0 / 0 | 0 / 0 | 0 / 0 |
| Leaked connections 12 s after close | 0 | 0 | 0 |

Delivery latency = client receive time − publisher `sentAtMs` (includes the producer's 5 ms linger; same host/clock). Scaling roughly linear: RSS 35→57→87 MiB, ≈3 goroutines and ≈1.3 FDs per connection. Gateway never restarted. **Maximum verified stable concurrency: 1,000** (largest profile run, no bottleneck reached — not a ceiling). Further measured rows (identical across the three profiles unless a number is given): `ready` frame ms p50/p95/p99/max 0/0/0/0–1; peak `ws_connections` = clients; Redis peak clients 57 / 325 / 325; foreign-org frames, foreign-recipient frames, `ready` identity mismatches, duplicate event ids, decoy events received, rejected/shed connections: all 0; gateway `RestartCount=0`, `OOMKilled=false`; 1,900 events addressed to connected users in total (300 + 600 + 1,000; the decoy count is not tabulated in the source); PostgreSQL N/A. Events were injected with `kafka-console-producer` (`message.created`, `messaging.events.v1`); peak CPU % is `docker stats` at 2 s sampling. Method date 2026-12-04; raw JSON is outside the repo and not durable.
**Not measured:** latency over a real network/TLS; > 1,000 clients; holds longer than ~2 min; reconnection storms; cross-pod `routed` fan-out; per-connection high-rate throughput; heartbeat-failure counts; `WS_MAX_CONNS_PER_USER` (default 20; each connection used its own user); PostgreSQL (not a gateway dependency).

### 6.5 Cross-system failure injection, WebSocket side (6B) — PARTIALLY VERIFIED

12 synthetic clients per scenario, real Kafka records, isolated `ws-load-test` project (containers verified by label before each run), driver `rust-services/tools/ws-load/failure-injection.py` (scenarios `kafka_outage redis_outage gateway_kill gateway_graceful auth_expiry authz_stale`; refuses to run outside the `ws-load-test` compose project). Recovery times are on a loopback stack sharing a host with production — indicative only.

| Fault | Observed | Result |
|---|---|---|
| Kafka down 15 s | all 12 connections up; `/healthz` 200, **`/readyz` stayed 200**; first delivery 24.5 s after publish (consumer reconnect); 0 lost/misdelivered/duplicated | PASS (note readyz) |
| Redis down 12 s | `/readyz` 503, `/healthz` 200; 12/12 stayed connected; new ordinary-member handshake accepted (documented fail-open for non-admins; **admin fail-closed path not tested**); readiness back 1.65 s after Redis start | PASS |
| Redis restart without persistence (`--appendonly no`) | `authz:ready` sentinel had to be re-seeded by the harness; live delivery fine; replay-cache/presence contents **not inspected** | PARTIAL |
| Gateway SIGKILL (12 clients) | disconnects seen ≤ 0.04 s; reconnect 0.11 s; events published while down delivered after restart; **24 s** until restarted consumer joined group (dead member's session timeout); 0 lost/dup | PASS |
| Gateway graceful stop (SIGTERM) | reconnect 0.13 s; down-time events replayed 1.0 s after reconnect; 8.4 s total | PASS **with the hydrate stub** |
| Invalid/expired auth, stale `av` | 401, no replay | PASS |
| Replay hydration failure (hydrate dependency down) | capable client: `replay.failed {reason: unavailable, retryable: true, retryAfterMs: 11107}` in 0.22 s, socket stays open, no partial replay; legacy client closed in 0.17 s; live event during failed replay delivered in 0.0 s; after restore replay of 4 outbox events in 0.5 s then `replay.done` | PASS |
| `TestLifecycle_RedisOutageThenProcessRestart` (real Redis + Kafka) | live delivery continued, nothing committed while Redis down | PASS (316 tests in `internal/server`) |

Test-harness corrections (first runs were invalid and discarded): a `makefile()` reader died after one socket timeout ("0 clients connected, 12 lost"); the "24 lost" graceful-restart result was the stack lacking `messaging-svc` (reconnect replay of `message.created` calls `POST /internal/messages/hydrate`). A **test stub** `hydrate-stub.py` (container `messaging-svc`) now answers it — no auth or storage; replay was exercised, not messaging-svc.
The apparent "30 s live stall behind a failed replay" was a harness artefact: a legacy client is closed by design, a capable client gets a retryable `replay.failed` in 0.22 s, so **no gateway change was needed** (owner decision resolved).

### 6.6 Worker metrics (6B) — Implemented / verified for outbox workers (live scrapes, 2026-12-04); earlier implementation was invalid and reverted

**What the earlier "IMPLEMENTED — NOT VERIFIED" state actually was (do not trust any numbers from it):** CPU "seconds" were wall-clock time (Python never incremented its counter; Rust `round()` of wall seconds; Go added wall seconds); Go "RSS" was `MemStats.TotalAlloc` (cumulative bytes allocated); queue depth was `BATCH_SIZE` or `0` depending on whether the last poll found work; Python edits sat above `from __future__ import annotations` (syntax error) in two files; the Rust edit mixed inner/outer doc comments and mutated through `&self`; the Go edit used an undeclared field and `MustRegister` in a constructor (panics on second `New`); nothing was compiled or run; nothing was exposed on any Rust `/metrics`. It was reverted (`task-svc/app/{deadlines,schedule_worker}.py`, `messaging-svc/.../syncer/worker.go`, `task-svc/src/schedule_worker.rs`; patches kept in the session scratchpad). `services/messaging-svc/internal/extmail/syncer/worker.go.bak2` still exists, differs from HEAD, and was not deleted (deletion blocked) — remove by hand if unwanted.

Current implementation (real CPU/RSS, bounded depth, idempotent registration; only labels `service`, `worker`, `runtime`; metrics `worker_queue_depth`, `worker_cpu_seconds_total`, `worker_rss_bytes`; authoritative definitions in `docs/WORKER_METRICS.md`, which is not otherwise linked here):

| Runtime | Location | Verification |
|---|---|---|
| Python | `services/shared/outbox_dlq/worker_metrics.py`, hooked via `claim_rows(service=…)` in the five pollers | 9 unit tests + 5 real-PG tests (bounded count, saturation, rate limit, SAVEPOINT isolation, claim hook) |
| Go | `services/shared/workermetrics`; messaging-svc, notification-svc pollers | 7 tests under `-race`; builds + `go vet` |
| Rust | `rust-services/crates/bliss-worker-metrics`; `OutboxWorker` (task, billing, integrations) | 10 unit tests, clippy and fmt clean; `OutboxTx::pending_count` SQL now executed on PG 17 (sticky-svc `--test postgres`: 1 → 0 across `mark_published`) and by the live scrape below |

Properties verified by tests: CPU does not advance while idle and does while busy; RSS plausible; counters monotonic; unmeasurable values emit no series; depth rises/falls/returns to 0; registration idempotent; concurrent updates race-free (Go).
**Live scrape, Python task-svc (second pass; Go and Rust scrapes follow the table below)** (`services/task-svc/tests/integration/test_worker_metrics_live.py`: real `OutboxPoller._drain_once`, real PG 17, prometheus_client HTTP exporter, Kafka stand-in): idle depth 0, CPU 3.114 s, RSS 114.8 MB; burst of 250 rows → depth 250 at first claim, 150 after the first batch; broker down → depth 50 and stays 50; recovered → 0; burning 0.3 s CPU raised the counter by 0.306 s; 1 test passed. Depth is claim-time backlog (includes the batch being claimed); saturates at 10,000.
**Live scrapes added 2026-12-04 (third/fourth pass), same method — the real worker on real PostgreSQL 17 with a stand-in broker, read through the real exposition path:**

| Worker | Test | idle → broker down + backlog → recovered | CPU / RSS |
|---|---|---|---|
| Go messaging-svc | `internal/kafka/outbox_metrics_live_db_test.go` (real `OutboxPoller` goroutine, real `promhttp` handler; depth sampler 100 ms in the test, 5 s in production) | depth 0 → 40 (still 40 half a second later) → 0 | CPU 0.574 → 0.604 → 0.643 s, then **+0.41 s** after a 0.4 s burn; RSS 95.0 → 101.9 MB |
| Go notification-svc | `internal/outbox/outbox_db_test.go` (service had no outbox tests; needed a `messageWriter` interface for testability), ×3 | depth 0 → 30 → 0 | CPU 0.236 → 0.668 s across the 0.4 s burn; RSS 26-31 MB |
| Rust `OutboxWorker` | billing-svc `outbox_worker_live_metrics_then_failure_injection` (read via `PrometheusHandle::render()`) | depth 0 → 30 → 0 | `worker_cpu_seconds_total` = 3 (1 s resolution, 15 s process sampler), RSS 15.3 MB; only labels `service/worker/runtime`. The sampler is a once-per-process task bound to the first worker's runtime (test artefact; production has one runtime) |
| Python task-svc (second pass) | table above | 0 → 250 / 150 → 50 (stays 50) → 0 | CPU 3.114 → 3.591 s |

Go shared package `go test -race` 7/7. **No deployed service was scraped; no collection-overhead measurement; these CPU/RSS values are test-process numbers, not baselines for production sizing.** Not done: schedule/deadline workers, Kafka consumers, telemetry/email/token-refresh workers, the Go ext-mail syncer and Rust messaging/auth/sticky pollers have no worker metrics (only five Python outbox pollers, two Go outbox pollers and Rust `OutboxWorker` do); Rust CPU has 1-second resolution (u64 counters); no dashboards/alerts; no idle/normal/burst/backlog baselines outside the one Python scrape.

### 6.7 What remains trustworthy (summary)

| Item | Trust |
|---|---|
| Lease/fencing/contention results on real PG 17 (Phase 5, 6B) | Trustworthy, real PG; narrow SQL-level scenarios |
| Live task-svc chaos results (Kafka restart, PG restart, SIGKILL, connection exhaustion) | Trustworthy for the **Python task-svc poller only**; first SIGKILL run's FAIL is real and was fixed |
| 6B WS load WS-100/500/1000 and gateway startup cycles | Trustworthy as local, single-gateway, synthetic, loopback, shared-host results |
| 6B WS failure injection | Trustworthy after re-runs; first invalid runs discarded; hydrate was a stub |
| Phase 6 Kafka 3.29x and Redis numbers | Real but isolated and historical; Rust producer only; not re-run in 6B |
| Phase 6 "WebSocket load: tool ready / deferred" and "auth-svc 52 DNS failures" | **Superseded**: load was executed in 6B; the auth failures were a real lease bug, not DNS |
| Earlier worker CPU/RSS/queue-depth metrics | **Bogus, reverted**; ignore |
| Earlier ws-load stack (production key mounted; no `Origin`; double-send loadgen) | **Defective**, replaced; any result from it is void |
| Go/Rust worker metrics at runtime | **Live-scraped 2026-12-04** (section 6.6); local test processes only |
| Phase 6 criteria table (7/13) and the 6B interim counts (8/4/1, 10/2/1, 11/1/1) | Superseded by the thirteenth-pass count (12 verified / 0 partial / 1 not asserted, criterion 10) — [../ENGINEERING_STATUS.md](../ENGINEERING_STATUS.md) §3 |
| 6B frozen-broker, OS-kill, ack-loss and lease-renewal results (section 6.8) | Trustworthy as local, isolated-stack, uncommitted-source results; first invalid harness runs discarded |

### 6.8 Live failure injection of the outbox workers, third to ninth pass (2026-12-04) — Implemented / verified (local isolated stacks)

Harness: `services/task-svc/scripts/outbox-chaos.py` + `chaos_worker.py` (real task-svc `OutboxPoller` as a separate OS process), `chaos_worker_svc.py` (the same for billing/sticky/integrations/auth via `CHAOS_SVC=`; DB role is a throwaway superuser because the outbox carries no RLS), `chaos_tcp_proxy.py` (for `CHAOS_PROXY=1 ack_loss_network`: a TCP proxy carries the broker's advertised name; while a drop file exists client→broker bytes pass — the broker receives the produce request — but broker→client bytes are discarded; with the proxy alias the controller quorum voter must use the real alias or Kafka crashes; no probing through the advertised address during the loss, it hangs). Real PG 17 + Kafka 3.9 on a Docker `--internal` network; containers `chaos-*`; correctness read from the Kafka topic. Serial sender (production default).

| Scenario (third pass, task-svc poller) | Observed | Integrity | Result |
|---|---|---|---|
| In-process pool exhaustion (the worker's own 5+5 engine checked out by other code for 40 s, pool_timeout 30 s; 3,000 rows) | hog won the last slot after 30.3 s; worker alive, **1 error line**, no tight loop; progress frozen (400 published / 100 leased); PG connections 11 (cap, no growth) | converged 3.4 s after release; 3,000/3,000; **100 duplicates** (the batch on the wire when its completion could not get a connection) | PASS |
| Kafka ack ambiguity (broker writes the middle record of a batch but the worker is told the send failed; 3 batches; injected at the sender seam, not aiokafka's timeout path) | backs off, retries, 1 error line | converged 5.6 s; 600/600; **exactly 3 duplicates**, max attempts 1, per-key order intact in every delivery | PASS |
| SIGTERM mid-batch, healthy broker (6,000 rows) | exits 0.2 s, 0 leases; replacement drains the rest in 4.5 s | 6,000/6,000, 0 duplicates, order intact | PASS |
| SIGTERM mid-batch, broker frozen (`docker pause`; 100 rows leased) | **third pass: did NOT exit within 45 s** (`stop()` waits 5 s, cancels, then producer `stop()` blocks flushing to the frozen broker); forced kill left 100 rows leased. **Fifth pass (fixed): exits 10.5 s, 0 leases**, replacement drains in 1.3 s | 1,000/1,000, 32 duplicates (rows written, never acknowledged), first-occurrence order intact | PASS after fix |
| Delayed delivery 15 s (`docker pause`, 2,000 rows) | publishing frozen, worker alive, 0 error lines | converged 2.3 s; 0 duplicates | PASS |
| Delayed delivery 50 s, 2 replicas (pause > 30 s lease and > 40 s request timeout) | **before renewal:** lease expired mid-pause but replica B did not take it (the drain lock held by A for the cycle) — safe only because of the lock. **With renewal (seventh pass):** lease sampled 29.6/29.4/29.1/28.9/29.8 s across the pause | 2,000/2,000, 0 duplicates, converged 0.2-1.3 s after unpause | PASS |
| Earlier second-pass scenarios (Kafka restart 15 s 400 rows; PG restart; SIGKILL ×2 replicas 6,000 rows; PG connection exhaustion; concurrent sender 20,000 rows) | see section 5.1 | see section 5.1 | PASS (SIGKILL FAIL → fixed, rule 8) |

**Frozen-broker run against the real pollers of the other four Python services (ninth pass, `CHAOS_SVC=<svc> … frozen_broker_renewal_and_shutdown`; 600 rows, 10 keys; at ≥100 published pause the broker; sample the in-flight batch's lease every 10 s for 40 s (past the 30 s lease); SIGTERM while frozen; thaw; start a replacement; one isolated stack per service with the service's real migrations):**

| Service | Lease left at t=10/20/30/40 s | SIGTERM exit while frozen | Leases after exit | Replacement converged | Kafka |
|---|---|---|---|---|---|
| billing-svc | 29.6 / 29.4 / 29.3 / 29.1 | 10.2 s | 0 | 1.3 s | 600/600, 0 missing, 1 duplicate, order intact |
| sticky-svc | 29.6 / 29.5 / 29.3 / 29.1 | 10.3 s | 0 | 2.4 s | same |
| integrations-svc | 29.6 / 29.5 / 29.3 / 29.2 | 10.3 s | 0 | 2.3 s | same |
| auth-svc | 29.6 / 29.4 / 29.2 / 29.1 | 10.2 s | 0 | 3.4 s | same |

Reading: without renewal the lease would have expired at 30 s; shutdown is bounded (5 s task wait + 5 s bounded producer stop ≈ 10 s, inside the 20 s `docker stop` grace); the single duplicate is the row the frozen worker had written but not acknowledged. "No transaction open across the broker call" was measured live only in Go (`idle in transaction` = 0 during a blocked publish, notification test); in Python/Rust it holds by construction (the claim commits before the send; every renewal is its own short transaction) and was not sampled.

Rust and Go (billing-svc PG test binary `rust-services/billing-svc/tests/postgres.rs`; Go store/outbox tests): `OutboxWorker` aborted mid-publish leaves rows leased and a replacement recovers 20 rows in 29.8 s (before the fifth-pass fix the worker also did not stop while a publish never returned); two replicas, one key, 150 events → exactly once, in order; OS-process SIGKILL: replacement got 0 for 3 s and recovered all 5 rows in order **30.5 s** after the kill, 0 stuck leases; stale-worker renewal test (worker A renewing with its old token after B reclaimed 3 rows: B keeps 3/3, B's lease not extended, B completes, no lease re-created) — all pass. Go OS-process kill 30.0 s (section 5.1). notification-svc renewal tests 5/5 package, including renewal restoring a lease shortened to 1 s to ≥25 s with the same owner token, and a stale token ending on 0 rows.

**Reading the duplicate/order columns.** After any whole-batch replay (pool exhaustion, frozen-broker takeover, killed worker) replayed rows arrive after the batch's later rows of the same keys, so "every delivery non-decreasing" is false by construction while "first occurrence per key ordered and gapless" holds. Consumers must dedupe on event id; anything applying events without dedupe would see an old event again after newer ones. **At-least-once, not exactly-once.**

Harness defects found in the injection tooling itself and discarded before any result was accepted: `kill -0` succeeds on an exited-but-unreaped zombie (liveness is now a `/proc` state check); the first pool-exhaustion run was invalid because the injected hog died on the pool's own 30 s timeout holding 8 connections and leaked them; `pgrep`/`pkill` absent in the slim image (section 5.1). A `pkill -f` pattern that matched its own shell once killed the agent's shell during the migration-upgrade probe; no other process was affected.

## 7. Operational instructions

All commands below are for isolated/test use. None touches production.

* Run task-svc PG suite offline (**[WRITE]** creates and removes Docker `--internal` network/containers): `services/task-svc/scripts/wheelhouse.sh test [pytest args]`; first-time **[WRITE]** `wheelhouse.sh build` needs network and writes `~/.cache/bliss-wheelhouse/…` and the lock; `wheelhouse.sh verify` is read-only.
* Outbox chaos (**[WRITE]** creates/removes `chaos-net-*`, `chaos-pg-*`, `chaos-kafka-*`, `chaos-tb-*` containers): `python3 services/task-svc/scripts/outbox-chaos.py [kafka_restart pg_restart worker_kill pg_connection_exhaustion ack_ambiguity pool_exhaustion_inprocess sigterm_mid_batch_healthy sigterm_broker_paused delayed_delivery_short delayed_delivery_long ack_loss_network frozen_broker_renewal_and_shutdown]` (`CHAOS_PROXY=1` for `ack_loss_network`, `CHAOS_SVC=billing|sticky|integrations|auth` for the per-service frozen-broker run); `TASK_SVC_OUTBOX_CONCURRENT_PUBLISH=1` exercises the concurrent sender. Go outbox PG tests: `scripts/go-pg-tests.sh <messaging-svc|notification-svc> [pkg] [flags]`; Rust: `bash rust-services/billing-svc/tests/run-postgres-tests.sh` (not executable, forwards no filters). Use uniquely identified isolated resources, record evidence, clean up only what the run created.
* WS load / injection (**[WRITE]** docker stop/start inside the `ws-load-test` project): `rust-services/tools/ws-load/ws-load-run.py --connections N [--tenants T] [--ramp S] [--hold S] [--events E] [--out FILE]`; `failure-injection.py [scenario …]`; `startup-cycles.sh`; `handshake-check.py`; `gen-test-keys.py` and `mint-tokens.py` produce throwaway keys/tokens in `~/ws-load-test-keys/` (keep outside the repo). The stack shares a host with production: do not run during incidents; the repo has a 12 GiB MemAvailable guard for heavy Rust jobs and the VM has powered off under parallel heavy work before.
* Watching a live outbox in PostgreSQL (read-only): rows pending = `published_at IS NULL AND dead_lettered_at IS NULL`; stuck leases = pending rows with `lease_until > now()` for much more than 30 s; quarantined = `dead_lettered_at IS NOT NULL` (inspect `publish_error`); never delete dead-lettered rows (kept for inspection). Dead-letter metric: `outbox_dead_lettered_total{service,reason}` with reasons `oversize` and `poison`.
* Before rolling lease workers: apply the lease migration for the service, then stop any old non-lease worker for the same outbox (section 3).

## 8. Known limitations, unresolved issues, unverified

**Phase 7 is not authorized** (state after the thirteenth pass, 2026-12-05; programme record in [../ENGINEERING_STATUS.md](../ENGINEERING_STATUS.md) §3). Open items:

1. Failure injections not executed: consumer-lag backpressure, reconnect storms, multi-node gateway, admin-token behaviour with Redis down; frozen-broker injection of the Go and Rust workers as separate processes (OS-kill, stop-signal and renewal tests exist instead); the network-level ack-loss run produced no duplicate, so the ambiguous-ack duplicate path rests on the seam-level injection.
2. Live outbox runs now exist for all five Python pollers, Rust `OutboxWorker` and the Go workers (section 6.8). The Rust whole-cycle drain lock call sites in sticky-svc, integrations-svc and `bliss-outbox-worker` are PG-verified only through auth-svc and the session-lock tests (6/6); they are otherwise statically reviewed and compile-checked.
3. Lease renewal is **Implemented / verified** (rule 13); remaining Phase 7 scope is tuning only (renewal metrics, per-service renewal-interval configuration). A SIGKILLed worker's rows still wait up to the 30 s lease.
4. Regression state: no known failing suite after the thirteenth pass (messaging 24 packages, notification 5, app 2755/0, Python suites, Rust PG suites), but **no confirmatory end-to-end run of the full matrix on the final tree** has been done; the bliss-redis, bliss-kafka, shared-outbox and Go suites were last run in earlier passes.
5. `/readyz` of ws-gateway is Redis-only; a Kafka-dead gateway advertises ready. Behaviour is by design but flagged.
6. After SIGKILL the gateway's restarted consumer needs ~24 s (dead member's group session timeout); graceful stop avoids it.
7. Worker-metrics coverage is outbox workers only (6.6). The older Phase 6 reports were audited in the fourth pass (12 stale statements corrected in ENGINEERING_STATUS).
8. Messaging-svc migrations `0046`/`0047` were restored to HEAD and the remediation moved to `0051` (section 3); the migration state applied in production is **Unknown**; owner to confirm the `0051` number.
9. Kafka broker test SCRAM-SHA-512 was flaky (8/9) in Phase 6; after the `--dns-search=.` test-network fix it passed 3 consecutive 11/11 runs and again on 2026-12-04; cause was never proven (name resolution is the working hypothesis).
10. OAuth-dependent integration tests: **Blocked — OAuth credentials pending** (Microsoft/Google); unrelated to outbox.
11. Test environments share the production VM; no network/TLS, no dedicated load host; PostgreSQL pool-wait/transaction histograms and app-level p50/p95/p99 were never collected (Phase 5: only synthetic PG transaction averages).

**Discrepancies found while cross-checking sources against the tree**

* Publish size limit differs by runtime: Python `MAX_PUBLISH_BYTES = 1 << 20`; Rust `DEFAULT_MAX_PUBLISH_BYTES = 900_000`; Rust messaging uses its own `MAX_PAYLOAD_BYTES`. Reports do not mention this.
* The lease protocol report says "per-key ordering remains sequential" and the 6B report says the per-key live-lease skip was applied to Python, Rust `bliss-outbox` and Go messaging/notification. Rust messaging-svc's own poller (`outbox_poller.rs`) has no `live`/`NOT EXISTS` clause and takes no advisory lock (its own header says it claims on every replica); Go messaging/notification take only the claim-scoped transaction lock (rule 12). Per-key order across replicas after a crash for Rust messaging-svc is therefore **Unverified**.
* The lease protocol report's "existing publish timeouts are bounded below the lease" was not re-verified per service here.
* Reports cite "`BLISSWORK_WEBSOCKET_PROFILING_REPORT`", "REDIS_PROFILING_REPORT", "WORKER_RESOURCE_REPORT", "MASTER_OPTIMIZATION_BACKLOG", "NEXT_PHASE_READINESS" as Phase 6 outputs; they are outside this document's scope.
* Test counts differ across reports and dates (task-svc 538 → 539; auth-svc 141 → 146 → 126; billing Rust PG 14 → 9, billing Python 289 → 173, app 2830 → 2755 tests). 538/539 and 141/146 are successive runs, not conflicts; the 2026-12-05 decreases in billing are attributed to donation tests removed by another change, while the auth-svc Rust PG 146 → 126 and app test-count drops are **unexplained** in the sources. "Kafka 9/9" vs "8 passed, 1 flaky" is resolved by the later 11/11 runs.

## Related documentation

(Merged from) `BLISSWORK_KAFKA_OUTBOX_REPORT`, `BLISSWORK_OUTBOX_CRASH_RECOVERY_REPORT`, `…_CRASH_RECOVERY_VERIFICATION`, `…_FINAL_MIGRATION_REPORT`, `…_FINAL_READINESS`, `…_IMPLEMENTATION_MATRIX`, `…_LEASE_PROTOCOL`, `…_MIGRATION_REPORT`, `…_POSTGRESQL_VERIFICATION`, `BLISSWORK_PHASE5_POSTGRESQL_VERIFICATION_REPORT`, `BLISSWORK_PHASE6B_{FAILURE_INJECTION,FINAL_COMPLETION,OFFLINE_PYPI,WEBSOCKET_LOAD,WORKER_METRICS,WS_GATEWAY_STABILITY}_REPORT`, `BLISSWORK_AUTONOMOUS_{BLOCKERS,DECISION_LOG,EXECUTION_STATE,PROGRAMME_ROADMAP,VERIFICATION_MATRIX}` (thirteen passes, through 2026-12-05), `BLISSWORK_PHASE6_{BEFORE_AFTER_BENCHMARKS,COMPLETION_REPORT,DISTRIBUTED_SYSTEMS_REPORT}`.

* [WEBSOCKET_ARCHITECTURE.md](WEBSOCKET_ARCHITECTURE.md) — gateway fan-out, replay, `routed` vs `broadcast`.
* [REDIS_AND_SCALABILITY.md](REDIS_AND_SCALABILITY.md) — Redis usage and scaling.
* [SERVICE_ARCHITECTURE.md](SERVICE_ARCHITECTURE.md) — service inventory and event flow.
* [../performance/PERFORMANCE_PROFILING_AND_BENCHMARKS.md](../performance/PERFORMANCE_PROFILING_AND_BENCHMARKS.md) — general benchmark numbers and profiling method.
* `docs/OBSERVABILITY-ALERTS.md`, section "Worker metrics (merged from WORKER_METRICS.md)" — authoritative worker-metric definitions.

## Last verified

2026-12-05 — updated from the Phase 6B passes 3-13 (renewal, release-on-cancel, claim lock, live injection, migration `0051`, criterion-10 closure). Additionally re-checked by grep/ls only on 2026-12-05: `renew_lease`/`start_lease_renewal`/`release_claim`/`release_on_cancel` in `outbox_dlq.py` and the four/five pollers; `DEFAULT_LEASE_RENEW` (10 s) and `LEASE_RENEW_MAX` (300 s) in `bliss-outbox-worker`; `renewLease` in messaging `outbox_drain.go` and notification `outbox.go`; the claim-scoped `pg_advisory_xact_lock` lines in both Go services; migration `0051` present and `0046`/`0047` unmodified against HEAD; `services/auth-svc/tests/__init__.py`; the chaos/proxy/sandbox/go-pg scripts and `docker-compose.ws-load.yml`; Rust messaging `outbox_poller.rs` still lacks a live-lease skip; `docs/WORKER_METRICS.md` absent. No tests were run for this update; every result is carried from the reports with its date and none was reproduced.

2026-12-04 — consolidated from 19 source documents. Re-checked against the working tree by grep/read only (no builds, tests or containers run): the seven lease migration files and their contents; `outbox_dlq.py` (claim/complete/release SQL, `LEASE_SECONDS`, `MAX_PUBLISH_*`, `drain_lock`); Python poller `drain_lock` use; `TASK_SVC_OUTBOX_CONCURRENT_PUBLISH`; Rust `bliss-outbox` constants and live-key claim queries; `try_session_advisory_lock` call sites; Go messaging/notification claim SQL, 30 s lease, detached-context release; ws-gateway `WithAcceptableSkew(30s)`, `/readyz`, env var names; existence of the tools, compose file, wheelhouse lock (86 hashes) and checksum registry; git status of messaging `0046`/`0047`. All test results, benchmarks and live-run outcomes are carried from the source reports and were not reproduced; they are not verified against a live system.
