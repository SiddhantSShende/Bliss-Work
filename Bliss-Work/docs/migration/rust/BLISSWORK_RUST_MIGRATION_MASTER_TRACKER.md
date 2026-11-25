> **Superseded for the 2026-11-23 implementation phase by `INVENTORY_16_COMPLETION_MATRIX.md` (the single per-entry tracker) and `MIGRATION_STATUS.md`.** This older tracker is kept for history; its notification-svc 'Go' row and NOT_STARTED rows are stale.

# BlissWork Rust Migration Master Tracker

Last updated: 2026-11-20

Classification ladder:
`NOT_STARTED` -> `INVENTORY_COMPLETE` -> `IMPLEMENTATION_IN_PROGRESS` -> `CODE_COMPLETE` ->
`PARITY_VALIDATION_IN_PROGRESS` -> `PARITY_VALIDATED` -> `DEPLOYMENT_PENDING` ->
`SHADOW_VALIDATED` -> `MIGRATED`

`BLOCKED` is an explicit status and may coexist with an inventory or implementation phase.
Shared libraries are not migrated microservices.

## Verified 16-item migration inventory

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

## Programme totals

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

## Recovered dependency-aware sequence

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

### Decision packets and next eligible target (2026-11-19)

Evidence-backed owner recommendations are recorded in:

- [D-01 billing tenant isolation](decisions/D-01-billing-tenant-isolation.md)
- [D-02 email and notification isolation](decisions/D-02-email-notification-tenant-isolation.md)
- [BW2-03 messaging auth/crypto](decisions/BW2-03-messaging-auth-and-crypto.md)
- [region-bridge disposition](decisions/region-bridge-disposition.md)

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

## Per-service tracker

| Service | Legacy location | Rust location | Implementation | Parity | Deployment | Dependencies | Outstanding blockers | Next action |
|---|---|---|---|---|---|---|---|---|
| auth-svc | `services/auth-svc` | none | NOT_STARTED | NOT RUN | NOT STARTED | authz, JWT, Redis, Kafka, RLS | JWT audience and D-04 | inventory contracts; defer until later phase |
| billing-svc | `services/billing-svc` | none | BLOCKED | NOT RUN | NOT STARTED | D-01, PostgreSQL, Kafka, Redis, Razorpay | billing RLS/role/rate-limit decisions; see [D-01 proposal](decisions/D-01-billing-tenant-isolation.md) | obtain owner answers; no production policy change |
| doc-converter | `services/doc-converter` | `rust-services/doc-converter` | PARITY_VALIDATED | PASS | DEPLOYMENT_PENDING | LibreOffice | shadow/cutover approval | preserve |
| email-worker | `services/email-worker` | none | BLOCKED | NOT RUN | NOT STARTED | D-02, PostgreSQL/emaildb, Kafka, SMTP, Redis, auth-svc, messaging-svc, integrations-svc | `email_consumed` / `mail_transport` have no reliable org attribution; see [D-02 proposal](decisions/D-02-email-notification-tenant-isolation.md) | owner selects operational-global vs approved schema redesign; non-DB work may proceed |
| graph-gw | `services/graph-gw` | retained | NOT_STARTED | NOT RUN | PRODUCTION RETAINED | downstream REST services | none for migration (retention decision) | do not migrate without a new owner decision |
| integrations-svc | `services/integrations-svc` | `rust-services/integrations-svc` | IMPLEMENTATION_IN_PROGRESS | PARTIAL: unit 40/40, real PostgreSQL/RLS 33/33, Kafka/Redis outage + shutdown | PARTIAL: live differential vs real legacy image, 215 steps, 210 identical, 26 accepted, 0 unexpected (providers mocked) | PostgreSQL/RLS, Kafka, Redis, crypto, auth, external providers (NOT available: real sandboxes) | real-provider parity, Docker image build rerun, Prometheus HTTP series, KMS KEK, no legacy webhook receiver exists (D-I10), decisions D-I1..D-I10 | obtain provider sandbox credentials; confirm D-I decisions; rebuild image; then shadow plan |
| messaging-svc | `services/messaging-svc` | none | BLOCKED | NOT RUN | NOT STARTED | BW2-03 auth root cause, crypto interop, PostgreSQL, Kafka, Redis, media | 401 source is not reproduced; crypto is not evidenced as causal; direct Go/Rust interop not run; see [BW2-03 proposal](decisions/BW2-03-messaging-auth-and-crypto.md) | correlate request diagnostics, deterministic refresh reproduction, and Go/Rust vectors |
| notification-svc | `services/notification-svc` | none | BLOCKED | NOT RUN | NOT STARTED | D-02, PostgreSQL, Kafka, FCM, auth | recipient-keyed cross-org behavior and global device-token reassignment need owner disposition; see [D-02 proposal](decisions/D-02-email-notification-tenant-isolation.md) | record separate notification decision before DB access model |
| region-bridge | `services/region-bridge` | none | BLOCKED | NOT RUN | NOT STARTED | NATS, Kafka | active production use is unverified; migrate-vs-retire owner decision; see [disposition proposal](decisions/region-bridge-disposition.md) | owner supplies read-only deployment/peer/traffic evidence, then chooses disposition |
| sticky-relay | `services/sticky-relay` | `rust-services/sticky-relay` | PARITY_VALIDATED | PASS | DEPLOYMENT_PENDING | HTTP, Kafka | sticky-relay evidence predates rdkafka replacement; rerun client parity | preserve until rerun |
| sticky-svc | `services/sticky-svc` | `rust-services/sticky-svc` | IMPLEMENTATION_IN_PROGRESS | PARTIAL | NOT STARTED | PostgreSQL/RLS, Redis, Kafka, outbox | rebalance, seek, DLQ, crash, shadow, cutover | remain tracked separately; do not block other implementations |
| task-svc | `services/task-svc` | `rust-services/task-svc` | IMPLEMENTATION_IN_PROGRESS | PARTIAL | NOT STARTED | PostgreSQL/RLS, Kafka, crypto, auth | task creation and remaining workflows; Kafka/outbox, crypto, Redis, and live differential validation | continue business routes, then differential and dependency integration |
| telemetry-svc | `services/telemetry-svc` | `rust-services/telemetry-svc` | IMPLEMENTATION_IN_PROGRESS | PARTIAL (isolated PostgreSQL 2/2; no differential) | NOT STARTED | PostgreSQL/RLS, Kafka, Redis, crypto, auth, integrations, task-svc | beacon/settings-write, member/timeline/session/analytics/export routes, Kafka consumer, sweeper/rollup/reconciliation/prune/purge, crypto and live differential | continue remaining business routes, then consumer and workers; retain Python rollback path |
| ws-gateway | `services/ws-gateway` | `rust-services/ws-gateway` | IMPLEMENTATION_IN_PROGRESS | PARTIAL | NON-PRODUCTION OVERLAY | Redis, auth/JWKS, delivery-svc, outbox, signed push | auth renewal/expiry, membership presence, REST routes, signaling/acks, push signing and differential tests | implement signed push/replay protection and omitted Go protocols; then run valid-token WebSocket and differential suites |
| delivery-svc | ws-gateway routed entrypoint | `rust-services/ws-gateway` | IMPLEMENTATION_IN_PROGRESS | PARTIAL | NON-PRODUCTION OVERLAY | Redis, Kafka, gateway `/internal/push` | real rebalance/manual-commit/outage tests; multi-node parity | validate with throwaway Kafka+Redis and Go differential harness |
| outbox-redrive | ws-gateway operator binary | `rust-services/ws-gateway` | IMPLEMENTATION_IN_PROGRESS | PARTIAL | NON-PRODUCTION OPERATOR OVERLAY | Redis, Kafka parked topic | real Kafka/Redis crash recovery and replay-order tests | exercise redrive against isolated Kafka+Redis |

### Main ws-gateway implementation evidence (current increment)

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

### task-svc implementation evidence (current increment)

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

### telemetry-svc implementation evidence (current increment)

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

## Shared Rust foundation

Usable now:
`bliss-crypto`, `bliss-db`, `bliss-error`, `bliss-config`, `bliss-observability`,
`bliss-kafka`, `bliss-internal-auth`, `bliss-redis`, `bliss-authz`, `bliss-auth`,
`bliss-outbox`.

Workspace check/test/Clippy evidence is recorded in the sticky-svc migration report.
The shared foundation has adoption gaps but is not to be rebuilt for a completed
service. Shared changes require backward compatibility and one implementation per
cross-service need.

## Exact remaining email-worker blocker

D-02 questions 8-12 remain open. The email database has no RLS policy in the
repository, and `email_consumed` / `mail_transport` have no tenant identity model
in their current schema. The proposal recommends treating these as narrowly
granted worker-only operational tables unless the owner approves a redesign with
trusted org attribution; it does not assign historical rows to an org.

No production cutover or DB migration is proposed. Email-worker can proceed only
for inventory, contract capture and non-DB scaffolding until D-02 is resolved;
the exact unblock is an explicit owner answer to D-02 question 9 and cutover posture.
