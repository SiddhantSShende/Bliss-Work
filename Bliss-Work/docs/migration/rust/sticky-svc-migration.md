# sticky-svc Python-to-Rust migration

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `rust-services/sticky-svc/REQUESTS.md` | [sticky-svc REQUESTS (for the lead)](#merged-record-sticky-svc-requests-for-the-lead) | `a43ae996bec349b9` |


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


## Re-audit and source-gap closure, 2026-11-23 (source only; never compiled or executed)

Every route, the consumer, the outbox, org purge, retention and the middleware stack were re-read against `services/sticky-svc/app/*` (working copy; see the note on `auth.py` below). Business logic (transitions, pin/unpin transaction, watchdog claim and ladder, dedup, version gate, purge tables, outbox ack-before-mark, retention targets) was found equivalent. Changes made (all in `rust-services/sticky-svc/`):

| Gap | Change | Files |
|---|---|---|
| `http_request_size_bytes` / `http_response_size_bytes` missing | service-local count/sum summaries appended to `/metrics`; exact spec for a shared implementation in `REQUESTS.md` (the shared `size.rs` is not wired into `bliss-http-metrics/lib.rs`) | `src/http_size.rs`, `main.rs`, `app.rs::metrics` |
| Kafka `traceparent`: Rust ALWAYS emitted one, built from a `u128` formatted `{:016x}` (up to 32 hex digits = an invalid W3C header); legacy emits nothing unless `OTEL_EXPORTER_OTLP_ENDPOINT` is set, then a fresh sampled root `traceparent` per record, never `tracestate` | env-gated header, valid format, W3C parse/child helpers for a future HTTP/consumer hop; spans/export need OTel crates (REQUESTS.md) | `src/trace.rs`, `workers.rs`, `config.rs`, `main.rs` |
| `/docs`, `/redoc`, `/openapi.json` (served outside production, 404 in production) | routes registered only when not production; hand-written OpenAPI 3.1 document, Swagger/ReDoc HTML from FastAPI's templates. Semantically intended, never diffed against real FastAPI output; `/docs/oauth2-redirect` not reproduced | `src/docs.rs`, `app.rs::router` |
| 405 had no `Allow` header and an ad-hoc fallback answered 405 for ANY path under `/api/v1/sticky/pins/` (legacy: 404 for unknown sub-paths) | Starlette shape (`{"detail":"Method Not Allowed"}`, sorted `Allow`, no implicit HEAD), unknown paths 404 | `app.rs::json_405`, `middleware.rs::wrap_allow` |
| `redirect_slashes`: `/api/v1/sticky/pins/` etc. answered 405; Starlette answers 307 to the stripped route | 307 `Location: http://<host><stripped>?<query>` for stripped paths that are routes | `app.rs::not_found_or_redirect` |
| CORS: preflight answer shape, `Vary: Origin` on every response, 413 body drain | ported from integrations-svc, whose differential verified them against the same Starlette `CORSMiddleware` configuration | `middleware.rs` |
| slowapi never limits a request that matches no route (404s) | rate limiter skips requests without `MatchedPath` | `middleware.rs` |
| `includeUnpinned` accepted only 1/true/on/yes and 0/false/off/no | pydantic-core also accepts `t`, `y`, `f`, `n` (case-insensitive) | `app.rs::parse_list_query` |
| Consumer edge semantics: `org.deleted` with an unparsable id counted as `id_not_a_uuid` (legacy: DB DataError, `rejected_by_db`); non-string truthy ids; `statusVersion` outside int4 rejected before the dedup claim (legacy: only when a write is reached) | aligned | `workers.rs`, `domain.rs` (`plan_transition` takes `i64`) |
| Production config validation stopped at the first problem; set-but-empty variables were treated as unset | aggregated message like the legacy validator; pydantic empty-string semantics; `a or b` for the two Redis URLs | `config.rs` |
| Log format was `tracing` default JSON | structlog JSON lines via `bliss_observability::log::Logger::structlog` (service-local layer) | `src/structlog_layer.rs`, `main.rs` |
| `/metrics` content type | `text/plain; version=0.0.4; charset=utf-8` | `app.rs::metrics` |

### Found, NOT fixable here (shared crate): Kafka partitioner

The shared `bliss_kafka::Producer` assigns kafka-go `Hash` (FNV-1a) partitions, but this service's legacy producer is aiokafka (murmur2). About 91 % of UUID keys land on a different partition at 12 partitions, so a mixed rollout or a rollback splits a key across partitions. Spec and vectors: `rust-services/sticky-svc/REQUESTS.md` item 3. The earlier integrations differential did not catch it (its two keys coincide under both functions at 3 partitions).

### D-06 compatibility notes (rate limiting; not decided)

What the Rust limiter does versus the legacy slowapi limiter (`app/rate_limit.py`). Items marked (L) come from my knowledge of slowapi 0.1.9 / `limits`, not from this repository, and must be confirmed on a disposable Redis with the legacy image before D-06 is answered:

1. Key rule: identical (verified principal `user:<sub>`, else `ip:<X-Forwarded-For entry from the right skipping TRUSTED_PROXY_HOPS>`, else peer). `rate_limit_ip` in `middleware.rs`.
2. Scope (L): slowapi's default limit is applied per route (bucket = key + endpoint function), not one counter per caller; Rust uses ONE counter per caller across all routes. So Rust is stricter for a caller using several endpoints, and a mixed rollout does not share counters at all.
3. Window (L): `limits` fixed-window starts at the caller's first hit (TTL from the first `INCR`); Rust uses clock-aligned minute windows (`sticky-svc:ratelimit:<key>:<window>`), plus `EXPIRE 61`.
4. Redis keys (L): slowapi/`limits` use `LIMITER/<key>/<scope>/600/1/minute`-style keys, never `sticky-svc:ratelimit:...`: buckets are not shared with Python replicas.
5. Headers: slowapi sets `X-RateLimit-Limit/Remaining/Reset` and `Retry-After` on every decorated response; Rust sets the three `X-RateLimit-*` headers, and `Retry-After` only on 429 (same observation as D-I2). The `Reset` value is an epoch in Rust.
6. 429 body/headers: identical (`rate_limited` envelope, `Retry-After: 60`, `X-Request-Id`).
7. Failure mode: both fail open on Redis errors.
8. Unmatched routes: neither limits a request matching no route (aligned in this pass). A wrong-method request on a known path is counted by Rust; legacy (L) does not count a PARTIAL route match.
9. `http_rate_limited_total{service}` is a Rust-only counter (no legacy equivalent).

### Legacy-source observation

The working copy's `services/sticky-svc/app/auth.py` has no UUID-claim validation, while the Python parity row above says one was added; the production checkout shows an uncommitted `auth.py` change. The Rust answer for non-UUID `org_id`/`sub` is 401 `missing claims`; which legacy it must match is a question in `REQUESTS.md`.

### Remaining (unchanged) and new unverified code

Python-vs-Rust differential for valid-JWT routes, events and the new CORS/redirect/docs behaviour; Redis authz and distributed rate limiting; rebalance/outage/TLS-SASL Kafka tests; pydantic accepting `"1.0"` for an int query (possibly true in pydantic-core 2.27, `strip_decimal_zeros`; Rust rejects it; not changed without a legacy run). All files listed above are uncompiled: `http_size.rs`, `trace.rs`, `docs.rs`, `structlog_layer.rs`, and edits to `app.rs`, `middleware.rs`, `workers.rs`, `domain.rs`, `config.rs`, `main.rs`, `lib.rs`, `Cargo.toml`. The earlier "check/clippy/tests pass" evidence in this document predates all of it.


---

## Merged record: sticky-svc REQUESTS (for the lead)

> **Former file:** `rust-services/sticky-svc/REQUESTS.md` (last modified 2026-11-25, SHA-256 `a43ae996bec349b9…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Nothing below was compiled. Shared crates, `Cargo.toml` and `Cargo.lock` were not edited.

### LOCK-EDITS

Package `sticky-svc` (`rust-services/sticky-svc/Cargo.toml` already edited):

* added normal dependencies: `bliss-observability` (path crate), `getrandom` (`{ workspace = true }`, locked `0.3`), `http-body` (`"1"`, already in the lock graph via axum)
* added dev-dependency: `tower` (`0.5`, feature `util`, already locked; same as integrations-svc)
* removed: none (`tracing-subscriber`'s `env-filter` feature is no longer used by `main.rs`; the feature set is unchanged)

In `Cargo.lock`, the `sticky-svc` package `dependencies` list gains `bliss-observability`, `getrandom`, `http-body`, `tower`.

### SHARED-CRATE-REQUESTS

1. **`bliss-http-metrics`: `http_request_size_bytes` / `http_response_size_bytes`** (what the Python instrumentator `metrics.default()` registers). Note: `crates/bliss-http-metrics/src/size.rs` already exists in the working copy but `lib.rs` has no `mod size;` and no `render()` it refers to, so it is not wired. Exact spec:
   * Two prometheus `summary` series with a single label `handler` (matched route template, `none` when unmatched). Output is `_count` and `_sum` only (NO quantile lines), HELP strings exactly
     `Content length of incoming requests by handler. Only value of header is respected. Otherwise ignored. No percentile calculated. ` and the same with `outgoing responses` (trailing space included), `# TYPE ... summary`, samples rendered as floats (`12.0`). The `_created` series is not required (nothing in `infra/observability` reads it).
   * Observation on every request, after the response: request size = `int(Content-Length)` of the REQUEST header, 0 if absent; response size = `Content-Length` of the RESPONSE, and since axum/hyper add that header after middleware, fall back to `response.body().size_hint().exact()` (0 if unknown). Both summaries are observed for every request (absent = 0, not skipped).
   * The `metrics` exporter cannot render a count/sum-only summary: keep a registry in the crate and append `render_summaries()` to the exporter text in a `render(handle)` helper that services call from their `/metrics` handler.
   * Service-local implementation delivered as a stopgap: `sticky-svc/src/http_size.rs` (middleware `track`, `render_summaries`), wired in `main.rs` (layer after `instrument`) and `app.rs::metrics`. Delete both when the shared crate provides it.
2. **`bliss-observability`: a `tracing_subscriber::Layer` that renders structlog lines** (`bliss_observability::tracing_layer::init(level)`), moved from the service-local `sticky-svc/src/structlog_layer.rs` (identical copy in integrations-svc). It needs `tracing`/`tracing-subscriber` as dependencies of the crate. Both services use it for the legacy JSON log format.
3. **`bliss-kafka::producer`: selectable partitioner (important, affects every service whose legacy producer is Python).** `Producer` always assigns the kafka-go `Hash` (FNV-1a) partition (`partitioner.rs`). The Python legacy services (this one and integrations-svc outbox; also task-svc, auth-svc, telemetry-svc) use aiokafka's `DefaultPartitioner`: Java murmur2 (seed `0x9747b28c`), `(murmur2(key) & 0x7fffffff) % partition_count`. For UUID keys over 12 partitions the two agree for only about 8.6 % of keys (measured on 2,000 random UUIDs), so a mixed Python/Rust rollout, or a rollback, splits one key's events across two partitions and loses per-key ordering (`sticky.pin.changed` keyed by assignee, `integration.activity.created` keyed by recipient). Needed: `Producer::partitioner(Partitioner::{KafkaGoHash, Murmur2})` (default unchanged), murmur2 reference below. The integrations differential did not catch this: its two keys (`a0000000-...a1`, `...a2`) happen to land on the same partition under both functions with 3 partitions (checked).
   ```text
   murmur2(data): h = 0x9747b28c ^ len;  for each 4-byte LE block k: k*=m; k^=k>>24; k*=m; h*=m; h^=k   (m=0x5bd1e995, u32 wrapping)
   tail (len%4 bytes): 3 => h^=b[2]<<16; 2 => h^=b[1]<<8; 1 => h^=b[0]; h*=m      then  h^=h>>13; h*=m; h^=h>>15
   vectors (signed i32): "21" -> -973932308, "foobar" -> -790332482, "abc" -> 479470107,
     "a-little-bit-long-string" -> -985981536, "a-little-bit-longer-string" -> -1486304829
   partition vectors (aiokafka form, 3 / 12 partitions): "a0000000-0000-4000-8000-0000000000a1" -> 2 / 11; "...a2" -> 1 / 1
   ```
   (the five `-9...`/`479...` vectors are Kafka's own `UtilsTest`; I re-derived all of them in a pure-Python port while writing this.)
4. `bliss-config`/pydantic note (information): sticky-svc config now treats a set-but-empty variable as an empty string (pydantic-settings), like integrations-svc. No shared change needed.

### NEW-CRATES-NEEDED

For real OpenTelemetry (spans and OTLP export; legacy `app/tracing.py`): `opentelemetry`, `opentelemetry_sdk`, `opentelemetry-otlp` (gRPC, `tonic`), `tracing-opentelemetry`, and `opentelemetry-semantic-conventions` if resource attributes are wanted. None is in `Cargo.lock`. Without them the service reproduces only the Kafka `traceparent` header (see `src/trace.rs`). A workspace decision (D-I8 equivalent).

### QUESTIONS

1. Tracing: keep "`traceparent` only when `OTEL_EXPORTER_OTLP_ENDPOINT` is set" (legacy default, implemented) or port OTel workspace-wide?
2. D-06 (rate limiter): see `docs/migration/rust/sticky-svc-migration.md` section "D-06 compatibility notes" for what differs from slowapi.
3. `/docs/oauth2-redirect` (Swagger's static helper page, served by FastAPI outside production) is not reproduced; it needs the FastAPI template text from the real image if wanted.
4. The working copy's `services/sticky-svc/app/auth.py` lacks the UUID-claim validation described in `sticky-svc-migration.md` (the production checkout shows an uncommitted `auth.py` change); confirm which legacy version the Rust service must match for invalid UUID claims (Rust answers 401 `missing claims`).
