# Outbox Pattern and Background Jobs

Sections 10.2 and 5.9 of the design brief.

## 1. Existing pattern (AUDIT-VERIFIED, Phase 1 §8/§12, BW-04)

Nearly every service pairs an `outbox` table (transactional-outbox, written in the same transaction as the business change) with `consumed_events`/`idempotency_keys` tables on the consume side — a consistent, system-wide pattern, implemented independently per service per language (Python and Go each have their own poller code today, not shared). telemetry-svc is the one exception found with no `outbox` table — it appears to be a pure consumer/sink (INFERRED, not contradicted by any phase).

## 2. Target design: one shared `bliss-outbox` crate, not one implementation per service

**Decision**: a single `bliss-outbox` crate implements the poller loop once — `OutboxPoller::run(pool, kafka_producer, table_name)` — reused by every Rust service with an `outbox` table, instead of being reimplemented per service as today. This directly closes the Phase 1 §8 (BW-04) risk: "a Rust migration must reimplement this pattern per-service correctly... or risk silently reintroducing duplicate-delivery bugs this system has clearly already fixed once."

### Poller behavior (preserves exactly)
1. Poll for unpublished outbox rows (`published_at IS NULL`) on an interval.
2. Publish each to its target Kafka topic.
3. Mark `published_at` on confirmed delivery.
4. Exponential backoff (`next_attempt_at`, 1s doubling to ~4 minutes — the exact policy found in `messagingdb`'s `0042_outbox_wakeup_and_backoff.sql`, AUDIT-VERIFIED Phase 5 §11) for rows Kafka rejects for a reason about the row itself, so a handful of permanently-unpublishable rows cannot starve the queue behind them — retried forever, never silently dropped, never blocking healthy rows.

### Optional latency acceleration
Where the owning database has `outbox_wake_after_insert` (messagingdb only, confirmed) or a future equivalent is added, the Rust poller may additionally `LISTEN outbox_wake` and poll immediately on notification, matching the existing ~400ms p95 latency improvement this trigger was built for (AUDIT-VERIFIED measurement, Phase 5 §11: pre-trigger p50 159ms/p95 425ms/max 482ms). This is **optional** per `postgres_trigger_preservation.md` — a Rust port that only polls (no `LISTEN`) is still correct, just slower than the current best case; `rust_acceptance_criteria.csv` row 8 requires only that p95 not regress past the pre-trigger baseline, not that the trigger be used.

## 3. Idempotent-consumer side

Each service's `consumed_events`/idempotency-key table pattern is preserved per-service, via `bliss-kafka`'s consumer wrapper: before processing a message, check-and-insert into the service's own idempotency table in the same transaction as the business effect (or, where the existing design uses a separate dedup table read before the transaction, preserve that exact ordering rather than assuming the two are interchangeable — confirm per service during its migration gate).

## 4. Dedicated worker binaries — kept as separate binaries, not folded into main servers

| Current binary | Service | Rust target |
|---|---|---|
| email-worker's 2 Kafka consumers (invite, relay) | email-worker | 2 Tokio tasks in `rust/apps/email-worker`'s single binary (preserves today's single-process design) |
| `outbox_poller.py` | billing-svc | Uses `bliss-outbox` directly inside `rust/apps/billing-svc` |
| `refresh_worker.py`, `outbox_drain.py` | integrations-svc | Tokio background tasks inside `rust/apps/integrations-svc` |
| `schedule_worker.py` | task-svc | Tokio background task inside `rust/apps/task-svc` |
| `sweeper.py`, `reconcile.py` | telemetry-svc | Tokio background tasks inside `rust/apps/telemetry-svc` |
| sweep/redrive split (sticky-svc/sticky-relay) | sticky-svc, sticky-relay | Preserved as two separate services, exactly as today |
| `cmd/outbox-redrive` | ws-gateway | Separate small Rust binary `rust/apps/outbox-redrive` |
| `cmd/backfill-threads`, `cmd/prune-event-tables`, `cmd/gc-attachments`, `cmd/redrive-dead-letters` | messaging-svc | Separate small Rust binaries within `rust/apps/messaging-svc`'s crate, each its own `[[bin]]` target |
| Cross-service org-deletion purge (`org_purge_tables`/`org_purge.py` family) | auth-svc, task-svc, telemetry-svc, notification-svc | Each service's own Rust purge job, coordinated via events exactly as today — no central orchestrator introduced |

**Decision, per brief §5.9**: no new job-queue system (no Sidekiq/Celery-equivalent, no new scheduler) is introduced. Kafka-driven processing and the database outbox pattern are already sufficient for every background-job need found in the audits; adding a second messaging/job-queue system is explicitly not justified and not done.

## 5. Background job authentication and tenant context

Every background job above that touches an RLS-protected table must call `bliss-db::with_org_context` per org, exactly as request-path code does (`rls_and_tenant_isolation_design.md` §2, item 8) — a maintenance binary that needs to act across all orgs (e.g. `gc-attachments`) iterates per-org, setting context each time, rather than running under a bypass role.
