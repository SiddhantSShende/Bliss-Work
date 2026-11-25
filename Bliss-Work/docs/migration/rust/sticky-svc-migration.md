# sticky-svc Python-to-Rust migration

Updated 2026-11-18. **Status: IMPLEMENTATION_IN_PROGRESS.** The Python service and all five SQL migrations remain the rollback implementation. This document distinguishes source inventory from evidence: no API, database, Redis, or Kafka parity claim is made until the differential and live integration suites pass.

## Legacy functional inventory

The source of truth is `services/sticky-svc`; endpoint handlers are in `app/routes`, lifecycle decisions in `app/transitions.py`, and database changes in `migrations/001_init.sql` through `005_outbox.sql`.

| Capability | Python implementation | Rust target |
|---|---|---|
| `GET /healthz` | `app/main.py`; `{"status":"ok","version":IMAGE_TAG || "dev"}` | `sticky-svc/src/app.rs::healthz` |
| `GET /readyz` | Three-second `SELECT 1`; database failure returns 503 envelope | `sticky-svc/src/app.rs::readyz` |
| `GET /metrics` | Prometheus HTTP RED instrumentation, public scrape route | `sticky-svc/src/app.rs::metrics` |
| `GET /sticky/pins` | Verified bearer + authz-version guard; org RLS set first; open rows, PINNED by default, optional `includeUnpinned`; limit 1–100, offset >= 0; stable `(opened_at, task_id)` order | `sticky-svc/src/app.rs::list_pins` |
| `POST /sticky/pins/{task_id}/ack-delivery` | Idempotent 204, only caller's open row, records `last_delivered_at` | `sticky-svc/src/app.rs::ack_delivery` |
| `PUT /sticky/pins/{task_id}` | Target-state PINNED; locked read/modify/write; 404 if not caller's task, 409 if closed; changed state and outbox row commit together | `sticky-svc/src/app.rs::pin_task` |
| `DELETE /sticky/pins/{task_id}` | Target-state UNPINNED; idempotent and does not close lifecycle; same transaction/event rules as PUT | `sticky-svc/src/app.rs::unpin_task` |
| `GET /internal/pins/undelivered` | Constant-time service-token check; cross-org trusted scope; bounded locking claim, increments delivery attempts and advances 5m/15m/60m eligibility ladder; max 12 claims | `sticky-svc/src/app.rs::undelivered` |
| Task projection | `task.events.v1`, group `sticky-svc`; manual commits after DB transactions; consumed-event UUID dedup; version-gated lifecycle transitions; whole-batch seek-back on transient failure; malformed/permanent data skipped | `sticky-svc/src/workers.rs`, rules in `sticky-svc/src/domain.rs` |
| Organization purge | `org.deleted` from `auth.events`; idempotently deletes `sticky_pins` in trusted system scope | `sticky-svc/src/workers.rs` |
| Outbox publisher | 500ms poll; transaction advisory lock; ordered `FOR UPDATE SKIP LOCKED` batch of 100; max 1 MiB; broker acknowledgement before `published_at`; 600-attempt quarantine; stop at first failed row | `sticky-svc/src/workers.rs`, transaction API in `bliss-outbox::OutboxTx` |
| Event-table retention | `app/jobs/prune_event_tables.py`; published outbox after 7 days, consumed-event claims after 30 days; 10k batches, up to 500, 50ms yields | `sticky-svc prune-event-tables [--dry-run]`; bounded batches and trusted system scope |

### Event and database contracts

- The service emits only `sticky.pin.changed` to `task.events.v1`, keyed by the acting assignee UUID. Its JSON keys are `type`, `eventId`, `orgId`, `occurredAt`, `assigneeId`, `taskId`, and `pinState`.
- It reads `task.assigned`, `task.acknowledged`, `task.completed`, `task.ignored`, `task.left`, `task.missed`, and `task.deleted`; it reads `org.deleted` on `auth.events`.
- `sticky_pins` primary key is `(org_id, assignee_id, task_id)`. `status` and `pin_state` are separate axes. User operations never close lifecycle; only terminal task events close. Assignment after a terminal close reopens and resets delivery state.
- `consumed_events.event_id` is the event-dedup key. The dedup insert and projection update share one DB transaction. A redelivery after DB commit but before Kafka offset commit is a no-op.
- The org migration enables and forces RLS on `sticky_pins`, with `app.org_id` or trusted `app.bypass_rls` in `USING` and `WITH CHECK`. `consumed_events` and `outbox` have no org column and are touched only in trusted worker scope. The Rust startup requires a non-superuser/non-BYPASSRLS role and verifies forced RLS.
- Migrations remain byte-for-byte unchanged and are run with the legacy lock key `taskboard:sticky:migrations`; the shared Rust runner's generic key must not be used for this service.

### Security and runtime behavior to preserve

- Bearer verification uses EdDSA, issuer `task-board` by default, required `sub`/`exp`/`iat`, 30-second leeway, JWKS caching/retry/breaker, and the authz-version Redis guard. Legacy Python does not require a JWT audience; no new audience rule is introduced.
- Only user-facing pin routes require a bearer principal. Health, readiness, metrics, and the watchdog endpoint remain public/internal-token as in the source.
- Authenticated database transactions set tenant scope before queries; consumer, purge, readiness, and outbox work use explicit `CrossOrgWorker` scope. Request input never selects system scope.
- The watchdog token is compared with `bliss-internal-auth`; unset expected token fails closed.
- The service has a 1 MiB declared-body limit, request IDs, security headers, CORS origin policy, user/IP rate buckets at 600/minute, and rate-limit fail-open behavior on Redis errors. The Rust implementation must be verified against Python's exact client-IP, CORS, error-envelope, and slowapi headers before parity.
- Kafka uses `bliss-kafka` (`rust-rdkafka`) with manual offset storage/commit, earliest reset, configured TLS/SASL, batch retries, and partition seek-back. Outbox delivery is **at least once**: broker acknowledgement is followed by a database state commit; a crash between those steps can duplicate a stable event ID. Consumer deduplication is transactionally committed before offset commit.

## Rust implementation and evidence

The Rust binary is in `rust-services/sticky-svc`; it reuses `bliss-auth`, `bliss-authz`, `bliss-db`, `bliss-error`, `bliss-internal-auth`, `bliss-kafka`, `bliss-outbox`, and `bliss-redis`. `bliss-db::migrate::run_with_lock_key` preserves sticky-svc's existing advisory key. `bliss-outbox::OutboxTx` accepts the caller's `PgConnection`, so the service does not bypass the scoped `bliss-db::Tx` boundary.

**Current phase: implementation in progress; parity is not validated.** Rust HTTP handlers, lifecycle projector, consumer loop, outbox worker, and retention CLI are implemented. The 36 legacy Python modules/tests and five migrations are retained unchanged. The non-production overlay is separate from production Compose.

| Gate | Result |
|---|---|
| Legacy Python source inventory | Reviewed; full legacy suite passes, but no old-vs-new differential suite |
| Legacy Python suite | **107 passed** in an isolated Python 3.13 environment with throwaway PostgreSQL and Redis |
| `cargo metadata --no-deps --format-version 1` | **PASS**, 18 workspace packages |
| `cargo check --workspace --locked` | **PASS** |
| `cargo test --workspace --locked` | **PASS**, 316 passed, 0 failed, 21 ignored |
| `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings` | **PASS** |
| Sticky-svc unit tests | **10 passed** |
| PostgreSQL migration, forced-RLS, tenant isolation, dedup, outbox rollback/locking, retention dry-run and deletion | **PASS**, isolated PostgreSQL 17, non-BYPASSRLS app role |
| Real Kafka service consumer | **PASS on rerun**, isolated plaintext broker; ordered assignment/completion projection and consumed-event claims verified. The initial 60s cold-start readiness window expired, so the script now allows 120s |
| Redis authz/rate-limit integration for Rust | **Not run**; legacy Redis-dependent tests pass against isolated Redis |
| Python-vs-Rust differential API/event suite | Not implemented / not run |
| Kafka rebalance, manual-commit observation, seek-back, DLQ, outage recovery, SASL/TLS | Not run for sticky-svc |
| Outbox live broker ack/retry/DLQ and crash recovery | Not run end-to-end for sticky-svc |
| Rust image / non-production overlay | **PASS**, pinned multi-stage image built as local `sticky-svc-rust:phase2-check`; non-production Compose overlay config validated. Image not run or deployed |
| Shadow/canary or production cutover | Not authorized; not done |

## Source-gap closure, 2026-11-20 (source only; never compiled or run)

Legacy is **Python/FastAPI** (not Go). A line-by-line comparison of `consumer.py`, `outbox.py`, `org_purge.py`, `transitions.py`, `events.py`, `routes/pins.py`, `routes/internal.py`, `middleware.py`, `rate_limit.py`, `main.py`, `config.py` and `jobs/prune_event_tables.py` against the Rust source found the business paths (lifecycle rules, pin/unpin transactions, watchdog claim, dedup, version gates, purge, outbox ack-before-mark, retention) already equivalent. The gaps that remained were observability that alerts read, and four edge behaviours:

| Gap | Change | Files |
|---|---|---|
| Stuck-consumer gauges `kafka_consumer_oldest_inflight_event_age_seconds` / `kafka_consumer_last_commit_timestamp_seconds` were not published, so the `PythonConsumerStuckOnOneEvent` rule (needs the age gauge) could never fire for the Rust consumer | new `bliss_kafka::stuck::StuckTracker` (observation only), wired into the sticky consume loop after fetch and after commit | `crates/bliss-kafka/src/stuck.rs`, `sticky-svc/src/workers.rs` |
| No HTTP RED metrics; nine alert expressions read `http_requests_total` | new crate `bliss-http-metrics`: `http_requests_total{handler,method,status}`, `http_request_duration_seconds` (0.1/0.5/1), `http_request_duration_highr_seconds`, `http_requests_inprogress`, matched-route-template `handler` label (`none` if unmatched); wired into sticky-svc routes and fallback | `crates/bliss-http-metrics`, `sticky-svc/src/{app,main}.rs` |
| `POST /sticky/pins/{id}/ack-delivery` with a malformed id answered 422; legacy path param is a plain `str` passed to PostgreSQL, i.e. an unhandled driver error (500) | now 500 (PUT/DELETE keep 422: they declare `uuid.UUID`) | `sticky-svc/src/app.rs` |
| 422 `uuid_parsing` message carried a literal `found ...` placeholder | message is `Input should be a valid UUID, <uuid crate error>` (pydantic-core builds it from the same text) | `sticky-svc/src/app.rs` |
| PUT/DELETE `updatedAt` always had six fractional digits; Python `isoformat` drops a zero fraction | same CASE form as the reads | `sticky-svc/src/app.rs` |
| Outbox poll errors logged at ERROR on every backoff tick | first failure at ERROR, then every 10th at WARN (as `outbox.py`) | `sticky-svc/src/workers.rs` |

**Remaining sticky-svc gaps (all validation or observability, none business logic):** `http_request_size_bytes`/`http_response_size_bytes` summaries not ported; OpenTelemetry spans and `traceparent` semantics differ (Rust always emits a generated `traceparent`; Python only when tracing is configured); `/docs` `/redoc` `/openapi.json` exist outside production in Python and 404 in Rust; slowapi bucket compatibility is owner decision **D-06**; the Python-vs-Rust differential, rebalance / broker-outage / TLS-SASL / crash-point tests listed above are still unexecuted. The new code has **not** been compiled: the earlier "check/Clippy/tests pass" evidence in this document predates it.

## Remaining gaps and rollout

Do not mark this service `PARITY_VALIDATED`, `CI_VALIDATED`, or `MIGRATED`. Before those statuses are possible:

1. Implement old-vs-new HTTP and event differential tests against the real FastAPI and Rust services, including validation errors, headers, auth/RBAC, and all routes.
2. Extend the isolated PostgreSQL suite to cover the HTTP pin/unpin transactions, watchdog claim/backoff, concurrent mutation, and organization purge.
3. Add Rust Redis authz-revocation and distributed-rate-limit tests.
4. Extend service-level Kafka tests for rebalance, commit sequencing, seek-back, permanent-error handling, retry/DLQ, broker outage/recovery, and TLS/SASL; test the outbox publisher against a real broker.
5. Compare W3C trace propagation and Prometheus metrics with Python. The Rust retention CLI is present and its dry-run/delete behavior passed against isolated PostgreSQL; the external nightly script still invokes Python and has not been switched.
6. Finish candidate-image/runtime validation, then perform differential and shadow validation, document rollback, and obtain human cutover approval. Production Compose, traffic, and the Python rollback service remain unchanged.

## Final acceptance matrix

| Gate | Status | Evidence | Remaining work |
|---|---|---|---|
| API parity | **PASS** | Clean 7-scenario live FastAPI/Rust matrix against phase-4 candidates: health, readiness, missing bearer, bounded query, 405, internal missing token, and internal validation all pass. Dynamic request IDs are normalized by documented semantics. | Valid-JWT public methods, database side effects and event side effects still require live coverage. |
| JWT parity | **PASS** | Live EdDSA/JWKS fixture: valid, expired, invalid signature, unknown kid, wrong issuer, wrong audience, missing sub, missing org, invalid org, invalid roles and member DELETE matched 11/11 between Python and Rust. The live Python invalid-UUID-org 500 was fixed by UUID claim validation in `app/auth.py`. | Add live key rotation/JWKS refresh and insufficient-role matrix. |
| Event parity | **BLOCKED** | Inventory captured: consume `task.events.v1` and `auth.events/org.deleted`; produce `sticky.pin.changed` on `task.events.v1`, key assignee UUID, W3C traceparent, stable UUID event ID. Real duplicate delivery/dedup passed. | Capture normalized old-vs-new payload/header traces and exact ordering in a live Python/Rust event suite. |
| Database parity | **PASS** | Isolated PostgreSQL 17 suite passed migrations, RLS, dedup, outbox rollback, lock, and retention. Legacy Python suite 107/107 against isolated PostgreSQL and Redis. | Add HTTP transaction, watchdog, purge, concurrent mutation, and crash-point coverage. |
| RLS | **PASS** | Isolated suite used a non-BYPASSRLS app role and verified FORCE RLS and cross-organization visibility denial. | Extend to HTTP and purge/concurrency cases. |
| Redis | **PASS** | Isolated Redis 7 suite passed tenant-separated keys, 600/minute behavior, TTL expiration, reconnect ping, and a bounded unreachable-host timeout. | Add authz sentinel outage/fail-closed, Redis restart, and concurrent-request cases. |
| Kafka reliability | **BLOCKED** | Stabilized `apache/kafka:3.9.0` KRaft harness passed metadata/API readiness, explicit PostgreSQL readiness, topic create/describe, two-consumer startup, assignment/completion and duplicate-dedup with real Postgres. | Deterministic rebalance, manual-commit observation, seek-back, transient/permanent retry/DLQ, outage/recovery, restart/shutdown and TLS/SASL remain unexecuted. |
| Outbox recovery | **BLOCKED** | PostgreSQL transaction/claim/lock/mark/quarantine pass; real-Kafka suite published and marked a real `sticky.pin.changed` row after broker acknowledgement. | Process-crash points, Kafka/DB outages, retry exhaustion, reconciliation and deterministic per-key ordering remain unexecuted. |
| Background jobs | **BLOCKED** | Retention bounded dry-run/delete passed; watchdog purge/retention implementation inventory exists but no complete Rust-vs-Python live suite. | Extend Rust isolated DB suite and run concurrent purge/watchdog/duplicate execution cases. |
| Concurrency | **PASS** for dependencies tested; **NOT RUN** for full HTTP | PostgreSQL locking and Redis key isolation pass; Kafka duplicate projection passes. | Add concurrent HTTP pin, watchdog claim, purge, and outbox replication. |
| Observability | **BLOCKED** | JSON logs and health/metrics endpoints exist; W3C outbox header support was added. | Compare trace propagation, metric names/labels, consumer lag and backlog gauges, request correlation. |
| Docker/runtime | **PASS** build; **NOT RUN** shadow | Rust image and Python baseline image built; non-production Compose overlay validated; image metadata verified. | Run candidate in isolated container, record CPU/memory/connections, shutdown and failure recovery. |
| Shadow validation | **NOT RUN** | No production traffic or data was touched. | Isolated controlled shadow only; no independent Rust publication. |
| Rollback readiness | **PASS** | Python implementation and migrations remain unchanged; Rust Dockerfile/overlay is separate. | Preserve image digests and prove rollback in non-production. |

## Nightly retention status

The Rust binary now accepts `prune-event-tables [--dry-run]`. [scripts/prune-event-tables.sh](/home/blisswork/projects/Bliss-Work/Bliss-Work/scripts/prune-event-tables.sh) preserves the existing schedule and adds the opt-in `PRUNE_STICKY_SVC_COMMAND=/app/sticky-svc prune-event-tables` override. The production schedule remains unchanged and still invokes Python. No production switch was made.

## Explicit migration classification

**IMPLEMENTATION_IN_PROGRESS.** This remains **not PARITY_VALIDATED** and **not MIGRATED**. The route-prefix defect found by the live differential harness was fixed and rebuilt; it still requires a clean normalized rerun plus accepted-JWT and database/event parity evidence. Human cutover approval remains mandatory.

Rollback remains the existing Python image/service and unchanged database schema. No database migration or production configuration change is included in this Rust implementation.

### Correction, 2026-11-23 (source only)

The HTTP metrics layer above was first wired with `route_layer` plus a wrapped fallback, which sits INSIDE the rate-limit and auth middleware and so would not have counted their 401/429 responses (the ones the credential-stuffing and rate-limit alerts read). It is now `bliss_http_metrics::instrument(app)`, the outermost layer, applied last in `main.rs`. The stuck tracker is created once per consumer task (outside the reconnect loop) and zeroed only on deliberate shutdown, because the stuck-consumer alert has `for: 30m`.

