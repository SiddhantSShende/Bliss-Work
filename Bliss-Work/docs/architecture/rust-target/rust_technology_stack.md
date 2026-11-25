# Rust Technology Stack Selection

All selections are DESIGN-DECISION, evaluated against the requirements in `docs/audits/phase4/rust_migration_requirements.md` and the workload facts in `current_state_architecture.md` — not against popularity. Per-concern ADRs are in `architecture_decision_records.md` (ADR-02 through ADR-09); this document carries the comparison matrix and rationale.

## 1. Async runtime — **Tokio**

Requirements: long-lived WebSocket connections at the scale `ws-gateway`'s existing load-test profiled (0/500/1500/2400 connections, `loadtest/pprof_profiles/`, AUDIT-VERIFIED Phase 3 §9); Kafka consumer concurrency; graceful shutdown matching `hub.CloseAll()`'s existing drain behavior; structured cancellation for the RLS-session-scoped database work in `rls_and_tenant_isolation_design.md`.

| Candidate | Fit |
|---|---|
| **Tokio** | Only runtime with first-class, mature ecosystem support for every library this stack needs (axum, sqlx, redis-rs/fred, rdkafka/rust-rdkafka, tungstenite derivatives) simultaneously. Multi-threaded scheduler matches the current Go runtime's concurrency model closely enough that ws-gateway's existing invariants (per-connection goroutine → per-connection task) port conceptually, not just syntactically. |
| async-std / smol | Smaller ecosystems for Kafka/Postgres clients specifically; would force a secondary runtime bridge for at least one dependency. Rejected — adds risk with no offsetting benefit. |

**Decision: Tokio**, current stable, multi-threaded scheduler. Version policy: track the latest stable minor; pin exact patch in each service's `Cargo.toml` for reproducible builds, matching the existing Python `requirements-dev.txt`/Go `go.sum` pinning discipline already in use.

## 2. HTTP framework — **Axum**

Requirements: middleware composition equivalent to FastAPI's dependency-injection auth guards (`PrincipalDep`/`OrgAdminDep`, AUDIT-VERIFIED Phase 2 §3) and chi's middleware chain; WebSocket upgrade support (needed for `ws-gateway`); testability matching the existing 46-Go-file ws-gateway test suite's style; OpenAPI generation to formalize the ~315 currently-undocumented routes during each service's port.

| Concern | Axum | Actix Web |
|---|---|---|
| Middleware/extractor model | `tower::Layer` + typed extractors — maps directly onto FastAPI's dependency pattern (an extractor *is* a typed, composable guard) | Actor-model middleware, more ceremony for a direct FastAPI-dependency translation |
| WebSocket support | Native, via `axum::extract::ws`, used directly in `tower`-composed services | Native, via `actix-web-actors` — an additional actor abstraction layer `ws-gateway`'s port does not need |
| Ecosystem maturity | Maintained by the Tokio project itself; the most-used framework in the `tower` ecosystem this stack already needs for Tonic/gRPC-style internal calls if ever added | Mature, but a separate ecosystem from `tower` — would mean two different middleware idioms across this stack's HTTP and any future gRPC internal surface |
| OpenAPI generation | `utoipa`/`aide` integrate cleanly with Axum's typed extractors | Also supported, no material advantage |
| Performance | Comparable; neither is the bottleneck for this workload (I/O- and Postgres/Redis/Kafka-bound services, not CPU-bound HTTP parsing) | Comparable |

**Decision: Axum.** One standard HTTP framework for every Rust service, including `ws-gateway`'s WebSocket endpoints — no second framework for a special case.

## 3. Database access — **SQLx**

This is the single most consequential pick given §7.2's mandatory requirement: **reliable per-request transaction-scoped `SET LOCAL app.org_id`** for the 6 RLS-protected databases, with zero risk of a connection returning to the pool still carrying a previous request's session variable.

| Concern | SQLx | Diesel | SeaORM |
|---|---|---|---|
| Transaction control | Explicit `Transaction<'_, Postgres>` object; `SET LOCAL` is just another query issued on that transaction before the `COMMIT`/`ROLLBACK` that ends it — session state cannot leak because `SET LOCAL` is itself transaction-scoped by Postgres, and SQLx returns the connection to the pool only after that boundary | Transactions are explicit too, but Diesel's sync-first design (its async story, `diesel-async`, is a secondary layer) adds friction for this stack's otherwise fully-async services | Built on SQLx underneath, but its abstraction layer makes the "issue `SET LOCAL` as the very first statement in this transaction, unconditionally" pattern harder to enforce uniformly across every repository method it generates |
| Compile-time query checking | `query!`/`query_as!` macros check SQL against a live or cached schema at compile time — directly useful for porting ~315 under-documented routes correctly | Compile-time checking via its schema DSL (`diesel print-schema`), a different workflow from writing raw SQL, which this system's existing migrations already are | Compile-time checking is weaker than SQLx's; SeaORM favors runtime-generated queries |
| Explicit SQL / RLS fit | First-class — SQLx is "just SQL with a safety net," which matches this system's migration-file style exactly (every current trigger/RLS policy in `postgres_trigger_preservation.md` was written as raw SQL) | Possible but works against Diesel's query-builder-first design philosophy | Works against SeaORM's ORM-first design even more than Diesel |
| Multi-database (9 separate Postgres instances, one pool per service) | Trivial — one `PgPool` per service, exactly mirroring today's one-role-per-database model | Same | Same |
| Migration safety | SQLx's own `sqlx migrate` tooling is optional; this architecture recommends **keeping the existing SQL migration files and runner convention** (`scripts/check-migrations.mjs`'s CI gate) rather than adopting a new migration tool — see `database_migration_strategy.md` | n/a | n/a |

**Decision: SQLx**, `PgPool` per service, raw SQL via `query!`/`query_as!`. The per-request RLS pattern (ADR-11) is: acquire a transaction, `sqlx::query("SET LOCAL app.org_id = $1").bind(org_id).execute(&mut *tx)`, run the request's queries on `&mut *tx`, then `tx.commit()` or `tx.rollback()` — never issue `SET LOCAL` on the pool directly, and never reuse a transaction across requests. SQLx's `Transaction` type makes "forgot to scope this to one transaction" a compile error (the session-variable-setting query and the business queries must share the same `&mut Transaction` borrow), which is the single property Diesel's and SeaORM's higher-level abstractions make structurally harder to guarantee uniformly across every handler.

## 4. Redis — **fred**

Requirements: async, pooled, Lua `EVAL` support (for the `authz_publish.py`-equivalent conditional-set script and `captcha_service.py`'s Lua call), pub/sub (for `authz:changed`/`orgsusp:changed`), ZSET operations (for `ws-gateway`'s presence/outbox).

| Candidate | Fit |
|---|---|
| **fred** | Native async, built-in connection pooling and automatic reconnection, first-class pub/sub with its own task-based subscriber model (fits Tokio's task model directly), scripting support, actively maintained with Redis Cluster compatibility if `ws-gateway`'s `s.tag()` hash-tag convention (named, body never read, across all 5 audit phases — OPEN) turns out to matter for a future cluster migration |
| redis-rs (`redis` crate) + `bb8`/`deadpool` | Also viable, more manual pool wiring; `fred`'s built-in pooling and reconnection reduce custom code for the same guarantees |

**Decision: fred.** Key-string and channel-name reuse is a hard **compatibility**, not library, requirement — see `redis_architecture.md` for the literal strings that must not change regardless of client library.

## 5. Kafka — **rust-rdkafka**

Requirements: consumer groups (both the current per-pod broadcast groups and the dormant `delivery-svc` single-stable-group routed mode), manual offset commit for exactly the idempotent-consumer pattern already in use (`consumed_events` tables), partition-aware production matching the existing `outbox` + poller pattern, DLQ production matching existing `*-dlq` topics.

| Candidate | Fit |
|---|---|
| **rust-rdkafka** | A mature binding over `librdkafka` (the same C library many production Kafka deployments already trust), full consumer-group/rebalance/offset-commit control, broadly considered the production-grade choice in the Rust Kafka ecosystem |
| kafka-rust | Unmaintained; rejected outright |
| Pure-Rust alternatives (e.g. `rskafka`) | Less mature consumer-group/rebalance handling as of this evaluation; `rust-rdkafka`'s dependency on `librdkafka` (a C library, requiring it to be vendored/linked) is an accepted cost for the stronger correctness guarantees on rebalance behavior, which is exactly the untested interaction (`durable` package state vs. partition handoff) Phase 3 §9 flagged as needing validation before routed mode goes live |

**Decision: rust-rdkafka.**

## 6. WebSocket — **Axum's native WebSocket support (tokio-tungstenite underneath)**

No separate framework decision is needed beyond §2's Axum pick — `axum::extract::ws` is a thin, well-maintained wrapper over `tokio-tungstenite`. The hard requirements (64-slot non-blocking per-connection buffer, shed-and-replay, race-guarded teardown, 20s ping-tick re-authorization) are **application-level invariants to port, not framework features to acquire** — see `websocket_realtime_architecture.md` for the exact Rust-idiom translation of each one (bounded `tokio::sync::mpsc` channel in place of Go's buffered channel; `tokio::select!` with explicit drain phases in place of `writerStopWait`/`workerStopWait`).

## 7. Serialization — **Serde + serde_json**

External contracts (HTTP JSON bodies, Kafka event payloads, WebSocket frames) are JSON today and stay JSON — matching `api_compatibility_architecture.md`'s compatibility-first mandate. No binary protocol (protobuf/Cap'n Proto) is introduced; doing so would require the Python/Go services remaining in a mixed fleet to also speak it, which is strictly more migration risk for no requirement that justifies it.

## 8. Authentication and cryptography

| Concern | Crate | Notes |
|---|---|---|
| JWT (EdDSA/Ed25519) | `jsonwebtoken` (or `josekit` if EdDSA support maturity requires it at implementation time) | Must implement the **canonical** contract from `authentication_and_authorization_architecture.md`, not either existing language's current behavior |
| JWKS | hand-rolled thin wrapper over the chosen JWT crate's key-handling, with an explicit single-flight + cooldown cache matching Python's `JwksCache` (closing the unconfirmed Go-side gap, BW2-05) | |
| Argon2id (password hashing + dev KEK derivation) | `argon2` crate (RustCrypto project) | Must use the pinned parameters (`time_cost=3, memory=64MiB, parallelism=4, keyLen=32`) confirmed identical across Python/Go in `cryptography_and_key_management.md` |
| AES-256-GCM | `aes-gcm` crate (RustCrypto project, audited, used by several production KMS-adjacent Rust projects) | Must reproduce the exact framing `0x01 \|\| key_version(u16 BE) \|\| nonce(12) \|\| ciphertext \|\| tag`, AAD = org_id |
| Vault Transit client | Hand-rolled thin HTTP client (the existing Go implementation's `transit()` method is ~30 lines — not enough surface to justify a general-purpose Vault SDK dependency) | Must replicate the bulkhead pattern (small bounded connection pool, explicit timeout, `ErrUnavailable` vs. plain `ErrCrypto` distinction) from the existing Go/Python design |

No custom cryptographic primitive is implemented anywhere in this stack — every primitive above is a well-reviewed library implementation.

## 9. Background jobs — Kafka-driven + database outbox, no new job-queue system

The existing pattern (per-service `outbox` table + poller, `consumed_events`/idempotency tracking on the consume side) is kept exactly. A Rust `bliss-outbox` crate implements the poller once, shared by every service, instead of being reimplemented per service as it currently is (with Python and Go each having their own ad-hoc poller code). No new message-queue or job-scheduler system (no Sidekiq/Celery-equivalent) is introduced — Kafka and Postgres already provide every delivery guarantee this system uses. See `outbox_and_background_jobs.md`.

## 10. Observability and errors

| Concern | Choice |
|---|---|
| Structured logging | `tracing` + `tracing-subscriber` (JSON formatter), matching the existing `shared/logging_setup`/`shared/tracing` Python convention structurally |
| Distributed tracing | `tracing-opentelemetry`, exporting to the same `otel-collector` the current stack already defines (AUDIT-VERIFIED present in `docker-compose.prod.yml`, though currently not running in production — see `observability_architecture.md`'s own finding that this must be fixed independent of the Rust migration) |
| Metrics | `metrics` crate + a Prometheus exporter, matching the existing `pushgateway`/`prometheus` targets |
| Correlation IDs | `X-Request-Id` propagated through `tracing`'s span context, matching the existing cross-stack `authDiag`/`X-Request-Id` correlation convention already used to debug BW2-03 |
| Error classification | A shared `bliss-error` crate defining one closed `enum` of machine-readable error codes per the canonical contract in `error_handling_and_reliability.md` — never raw internal error text in a client-visible response (directly closes BW2-04) |

## 11. Dependency decision matrix (consolidated)

| Concern | Primary choice | Key alternative(s) considered | BlissWork fit | Decision |
|---|---|---|---|---|
| Async runtime | Tokio | async-std, smol | Only runtime with mature support across every other required library | ACCEPTED |
| HTTP framework | Axum | Actix Web | `tower` ecosystem fit, native WS support, FastAPI-dependency-shaped extractors | ACCEPTED |
| Database access | SQLx | Diesel, SeaORM | Explicit transaction-scoped `SET LOCAL`, compile-time query checking, raw-SQL fit with existing migrations | ACCEPTED |
| Redis client | fred | redis-rs + bb8/deadpool | Built-in pooling/reconnect/pub-sub/scripting | ACCEPTED |
| Kafka client | rust-rdkafka | rskafka, kafka-rust | Mature rebalance/offset-commit semantics | ACCEPTED |
| WebSocket | Axum native (tokio-tungstenite) | `ws`/standalone tungstenite server | No second framework needed | ACCEPTED |
| Serialization | Serde/serde_json | protobuf/Cap'n Proto | External contracts are JSON today; no requirement to change | ACCEPTED |
| JWT | `jsonwebtoken` | `josekit` | EdDSA support; swap to `josekit` if a maturity gap is found during implementation | ACCEPTED (contingent) |
| Password/KEK KDF | `argon2` (RustCrypto) | hand-rolled | Audited, matches pinned parameters | ACCEPTED |
| AEAD | `aes-gcm` (RustCrypto) | hand-rolled, `ring` | RustCrypto's pure-Rust implementation keeps the dependency graph consistent with `argon2`'s | ACCEPTED |
| Background jobs | Kafka + outbox (existing pattern, one shared crate) | New job-queue system | No new system justified | ACCEPTED |
| Observability | `tracing` + OTel + `metrics` | `log` crate, custom | Matches existing OTel-collector target already defined in compose | ACCEPTED |

Version policy for every crate above: pin an exact version per service's `Cargo.toml` (workspace-level `[workspace.dependencies]` for the shared crates, consistent with Cargo's standard workspace-inheritance mechanism), reviewed and bumped deliberately — matching this repository's existing per-language pinning discipline (`requirements-dev.txt`, `go.sum`) and its `dependabot.yml`/Trivy-scanning CI posture (AUDIT-VERIFIED, Phase 1 §1), which this architecture assumes extends to a new `cargo-audit`/`cargo-deny` CI job once Rust code exists (a cheap, specific addition — not evaluated further here since it is an implementation-phase CI concern, not a library selection).
