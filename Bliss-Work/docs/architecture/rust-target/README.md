# BlissWork Rust Target Architecture

## Purpose

This is the consolidated target architecture for replacing BlissWork's Python/FastAPI, Go and (in part) Node/TS backend with Rust, **service by service, behind unchanged external contracts**, without breaking existing frontends, data, security guarantees or business workflows. It records the design decisions (principles, crate structure, authentication and authorization, database and RLS conventions, Kafka/Redis/WebSocket contracts, observability, error handling), the ADRs, the open owner decisions, and which parts are implemented in `rust-services/` versus still only a design.

Operational rules for running a mixed Go/Python/Rust fleet (cutover order, rollback, gates, acceptance criteria, API/frontend compatibility, test layers) live in [mixed_fleet_and_rollback_strategy.md](mixed_fleet_and_rollback_strategy.md). Per-service migration status, evidence and test counts live in [MIGRATION_STATUS.md](../../migration/rust/MIGRATION_STATUS.md) and [SERVICE_MIGRATIONS.md](../../migration/rust/SERVICE_MIGRATIONS.md); owner decisions (D-01 to D-10 and later) in [OWNER_DECISIONS_REGISTER.md](../../migration/rust/OWNER_DECISIONS_REGISTER.md). **This document does not duplicate migration status.**

## Scope

Covers the 14 backend components (13 services plus the `services/shared` library tree) and their target Rust design. Frontends (`apps/web`, `apps/desktop`, `apps/mobile`, `packages/shared|app|ui`) are the compatibility constraint, not a migration target. The directory also holds three CSV artifacts, kept as-is and referenced here rather than reproduced: `service_catalog_and_disposition.csv` (every component to its target disposition), `service_dependency_matrix.csv` (who calls whom), `service_migration_sequence.csv` (the 14-row order, risks, prerequisites, exit criteria), `rust_architecture_risk_register.csv` (RA-01 to RA-15), and the diagram `target_system_architecture.mmd`.

## Document status and how to read it

- The design was written 2026-11-13 and finalized 2026-11-26 as a **design-only phase**: no Rust, Python/Go source, schema, manifest, Docker or infra change was made to produce it. The Rust workspace has since been built in `rust-services/`; section 18 compares the design to what exists. Where the design and the code differ, the code is the current truth and the divergence is stated.
- Nothing in this document says anything is **deployed**. Deployment status is in MIGRATION_STATUS and the Rust-first deploy documentation.
- Baseline when written: branch `Prod-Sid`, commit `63ecf26b`; no Rust or Go toolchain installed in the analysis environment (so no dynamic verification then). The source audits cited by tag (Phase 1 `forensic_audit.md`; Phases 2-3 `forensic_audit_phase2/`, `forensic_audit_phase3/`; Phases 4-5 `docs/audits/phase4/`, `phase5/`) were not re-verified in the consolidation.

Evidence legend (used throughout; a claim without a tag inherits the tag of its table or paragraph):

| Tag | Meaning |
|---|---|
| **AUDIT-VERIFIED** | Directly supported by one of the five prior audit phases |
| **SOURCE-VERIFIED** | Confirmed by the design phase reading repository source/migrations directly |
| **DESIGN-DECISION** | A new decision made in the design phase |
| **OWNER-DECISION** | Needs explicit business/security owner approval before it is settled |
| **ASSUMPTION** | Required because evidence was unavailable; flagged, not treated as fact |
| **OPEN** | Not resolved by any phase |

### The one finding that changed the evidence base

Phases 1-5 never found a Go equivalent of `services/shared/crypto/crypto.py`, leaving cross-language ciphertext compatibility **NOT VERIFIED**. The design phase located it: it is per-service, at `services/messaging-svc/internal/crypto/crypto.go` (834 lines), shipped with a committed interop test (`crypto_interop_vectors_test.go`, git commit `0747291e`, 2026-10-27) paired with `services/shared/crypto/tests/test_crypto_interop_vectors.py`; both assert **identical fixed hex vectors**. Status: **SOURCE-VERIFIED (static)**, never executed in the design environment (no Go toolchain). Dynamic evidence since then for the Rust side is recorded in MIGRATION_STATUS (`bliss-crypto` verified against the real deployed Python `Cryptor`); see section 7.5. Lesson recorded as RA-14: "never found in `services/shared`" conclusions are provisional until a repository-wide search is done.

---

## 1. Principles and disposition

**Guiding principle (DESIGN-DECISION).** Preserve service boundaries, database ownership and the language-independent database-enforced invariants (RLS, triggers) exactly. Replace Python/Go **application code** with Rust, service by service, behind unchanged external contracts. Do not consolidate databases, do not collapse service boundaries "because Rust makes it easy", and do not redesign the realtime core's invariants: port them. Grounds: database-per-service is real and strongly enforced (9 physically separate Postgres databases, each with its own narrowly-privileged role, superuser granting `CONNECT` only; AUDIT-VERIFIED Phase 2 s4a); the realtime core's race handling is deliberately engineered and documented in source comments (Phase 1 s7); six of nine databases already have a working, CI-enforced, language-independent RLS mechanism that a Rust service inherits by connecting with the same restricted role (Phase 5 s7).

**Architectural style (ADR-01).** One independent, deployable Rust binary per existing service boundary, sharing library crates for cross-cutting concerns. Alternatives and why not:

| Style | Verdict |
|---|---|
| Independent Rust services per existing boundary | **Chosen.** Matches the verified topology; each service stays independently deployable, scalable and portable (one service can move while 12 stay Python/Go). |
| Modular monolith | Rejected as default. It would force one pool across formerly isolated RLS contexts (the `app.org_id` leakage risk) or recreate per-module isolation in-process. The only real coupling (messaging-svc's chat/calls/mail/maps sharing one 40-table schema) is handled as **internal modules** of one crate, not separate deployables. |
| Dedicated workers | Kept where they exist today: email-worker, sticky-relay and the maintenance binaries (`backfill-threads`, `prune-event-tables`, `gc-attachments`, `redrive-dead-letters`, `outbox-redrive`) stay separate binaries. |
| API gateway / service mesh | None added. graph-gw remains the only gateway; service-to-service calls stay direct HTTP. |
| New event bus | None. Kafka remains the async backbone; no schema registry (see 10.4). |

Each Rust service replaces its predecessor at the same `DEPLOY_CORE_SERVICES` / `DEPLOY_CORE_HEALTH_SERVICES` entry (AUDIT-VERIFIED allowlist model, Phase 2 s13); porting one service never requires redeploying another.

### 1.1 What becomes Rust

| Disposition | Components |
|---|---|
| Migrate to Rust | auth-svc, billing-svc, integrations-svc, sticky-svc, task-svc, telemetry-svc, email-worker, messaging-svc, notification-svc, ws-gateway (+ its `delivery-svc`/`outbox-redrive` binaries), sticky-relay, doc-converter (12) |
| Retain Node/TS by default | graph-gw: stateless read-composition BFF (ADR-16; see the disposition in the mixed-fleet document). Not a permanent exclusion. |
| Owner decision pending | region-bridge (migrate or retire; ADR-17, Deferred). Not deployed in production (AUDIT-VERIFIED Phase 1 s3), zero current production risk either way. |
| Not migrated | `apps/web`, `apps/desktop`, `apps/mobile`, `packages/shared`, `packages/app`, `packages/ui` |
| Consolidate during migration, not after | The 4 duplicated Python/Go shared packages (`authz_version`/`authzver`, `internal_auth`/`internalauth`, `jwks_auth`/`jwtauth`, `kafka_security`/`kafkaauth`) collapse to one Rust crate each, closing BW-05 rather than adding a third implementation |

Counts: 14 components inventoried; 12 recommended for Rust; 1 retained (graph-gw); 1 owner-decision (region-bridge). Target Rust service families: 12 (14 counting `delivery-svc` and `outbox-redrive` as ws-gateway's extra binaries). Recommended first service: **doc-converter** (no database, no RLS, no pending decision, smallest surface, exercises the sandboxed-untrusted-file boundary in isolation). Sequence in `service_migration_sequence.csv`: doc-converter, sticky-relay, email-worker, sticky-svc, notification-svc, telemetry-svc, integrations-svc, task-svc, messaging-svc, billing-svc, ws-gateway (broadcast), ws-gateway routed mode, auth-svc (last, by blast radius not difficulty), region-bridge (parallel, owner decision).

### 1.2 Domain boundaries and write ownership (unchanged from today)

| Domain | Owning service | Entities |
|---|---|---|
| Identity, authentication, orgs, authorization | auth-svc | users, orgs, identities, roles, refresh tokens, MFA, invites, `org_keys`, `org_owner_assignments`, `audit_log`, `authz_version`; org lifecycle, ownership transfer, purge orchestration, admin console, billing handover |
| Tasks and projects | task-svc | tasks, assignees, comments, schedules, projects, channels, `availability_hidden` (8 FKs) |
| Messaging and collaboration | messaging-svc | channels, conversations, threads, reactions, calls (LiveKit), internal mail, attachments, maps/geocoding (40-table schema) |
| Realtime | ws-gateway (+ delivery-svc) | WebSocket fan-out, presence, WebRTC signaling relay; no persistent storage (Redis + Kafka only) |
| Notifications | notification-svc | push registration, feed/read-state, outbox-driven fan-in |
| Integrations | integrations-svc | OAuth connections, app credentials, outbound provider messaging, webhooks |
| Billing and credits | billing-svc | credit ledger, Razorpay purchases, reconciliation, renewals |
| Telemetry | telemetry-svc | beacons, timelines, anomaly detection, meeting-sync reconciliation |
| Sticky notes | sticky-svc (CRUD) + sticky-relay (delivery timing, stateless) | sticky pins; the deliberate CRUD/timing split is not merged |
| Document conversion | doc-converter | Office to PDF/JSON via sandboxed LibreOffice headless; no database. "The ONLY place in BlissWork that opens an Office file." LibreOffice is not replaced; the isolation boundary (dedicated minimally-privileged container, no other service's secrets) must be preserved exactly |
| Email delivery | email-worker | invite and relay consumers (two Tokio tasks in one binary) |

No entity's write ownership moves. Each of the 5 services with `org_keys` (auth, integrations, messaging, task, telemetry) keeps its own copy: deliberate duplication, required so crypto-shredding works per service.

### 1.3 What the migration deliberately does not change

Database ownership, FKs, CHECK enums, RLS and triggers (8); `authz:*`/`orgsusp:*` and ws-gateway Redis keys (9); Kafka topics, partitioning and group topology (10); the WebSocket wire contract and backpressure semantics (11); external HTTP/GraphQL/WebSocket contracts consumed by `packages/shared`. No new gateway, mesh, job queue, schema registry or cross-service database access.

---

## 2. Current-state baseline (condensed)

### 2.1 Components

| Component | Language | Type | Port | Own DB |
|---|---|---|---|---|
| auth-svc | Python/FastAPI | HTTP API (108 routes) | 8001 | authdb |
| task-svc | Python/FastAPI | HTTP API (40 routes) | 8002 | taskdb |
| integrations-svc | Python/FastAPI | HTTP API | 8005 | integrationsdb |
| telemetry-svc | Python/FastAPI | HTTP API | 8006 | telemetrydb |
| sticky-svc | Python/FastAPI | HTTP API | 8008 | stickydb |
| billing-svc | Python/FastAPI | HTTP API | 8010 | billingdb |
| doc-converter | Python, plain `http.server` | sandboxed LibreOffice wrapper | 9000 | none |
| email-worker | Python | Kafka-consumer worker, no HTTP API (filesystem heartbeat health) | n/a | emaildb |
| messaging-svc | Go/chi | HTTP API (114 routes incl. `/internal/*`) | 8004 | messagingdb |
| notification-svc | Go/chi | HTTP API (10 routes) | 8003 | notificationdb |
| ws-gateway | Go | WebSocket gateway (+ `delivery-svc`, `outbox-redrive` from the same module) | 8080 client / 8090 internal | none |
| sticky-relay | Go | background worker, HTTP client to sticky-svc | n/a | none |
| region-bridge | Go | Kafka-NATS bridge, **not deployed** | n/a | none |
| graph-gw | Node/TS (`graphql-yoga`) | read-only GraphQL BFF, 2 prod replicas | 8007 | none |
| `services/shared` | Python + Go | duplicated shared library tree | n/a | n/a |

Totals: 325 HTTP routes (201 Python, 124 Go; this supersedes earlier "~330"). `delivery-svc` is not an independent component: it is the same Go module as ws-gateway (`cmd/delivery-svc`), behind the `routed` Compose profile and never deployed. Full per-component disposition and evidence: `service_catalog_and_disposition.csv`.

### 2.2 Databases (AUDIT-VERIFIED Phase 2 s4 and Phase 5 s7)

| Database | Owner | Logical tables | FKs | Triggers | RLS | Migrations dir |
|---|---|---|---|---|---|---|
| authdb | auth-svc | 31 | 1 | 12 (owner invariants, authz bump, audit chain) | YES | `services/auth-svc/migrations/` |
| billingdb | billing-svc | 16 | 2 (NO ACTION) | 0 | **NO (D-01)** | `services/billing-svc/migrations/` |
| emaildb | email-worker | 3 | 0 | 0 | **NO (D-02)** | `services/email-worker/migrations/` |
| integrationsdb | integrations-svc | 11 | 4 (2 CASCADE, 2 SET NULL) | 0 | YES | `services/integrations-svc/migrations/` |
| messagingdb | messaging-svc | 40 (103 with partitions) | 11 (mostly CASCADE; `task_discussions.thread_id` SET NULL) | 2 (outbox wake, call stints) | YES (+ policy on `call_participant_stints`) | `services/messaging-svc/migrations/` |
| notificationdb | notification-svc | 5 | 0 | 0 | **NO (D-02)** | `services/notification-svc/internal/db/migrations/` |
| stickydb | sticky-svc | 4 | 0 | 0 | YES | `services/sticky-svc/migrations/` |
| taskdb | task-svc | 14 | 8 (5 CASCADE, 3 NO ACTION) | 0 | YES | `services/task-svc/migrations/` |
| telemetrydb | telemetry-svc | 18 (50 with partitions, date-range, forward-provisioned) | 0 | 0 | YES | `services/telemetry-svc/migrations/` |

No cross-service database access was found in any phase.

### 2.3 Duplicated cross-cutting packages (BW-05)

| Concept | Python | Go | Parity |
|---|---|---|---|
| Authorization-version cache | `authz_version` | `authzver` | identical key/channel strings (verified) |
| Internal-service auth | `internal_auth` | `internalauth` | not independently verified at design time |
| JWKS/JWT verification | `jwks_auth` | `jwtauth` | concrete divergences found (section 7.1); ws-gateway has its **own** separate verifier |
| Kafka auth | `kafka_security` | `kafkaauth` | not independently verified at design time |

Other `services/shared` members are single-language utilities (`backoff` Go; `client_ip`, `crypto`, `db_pool_metrics`, `kafka_lazy_producer`, `kafka_stuck_metrics`, `logging_setup`, `org_purge_tables`, `outbox_dlq`, `prune_events`, `resilience`, `tracing` Python).

### 2.4 Interpretive caveat (AUDIT-VERIFIED Phase 3 s1)

The compose stack the audits inspected (`task-board-prod`) was a **disposable sandbox replica**, not the system serving the real domains (all containers restarted together about 90 minutes earlier, every core business table empty, Caddy could not complete TLS for the real domains). Every runtime/performance/Kafka-traffic number from Phases 1-3 describes an idle sandbox. No capacity target is derived from it; see the provisional targets in the mixed-fleet document. The one exception is genuine load-test data: `loadtest/pprof_profiles/` (ws-gateway at 0/500/1500/2400 connections) and the dated outbox latency measurement (section 8.6).

### 2.5 Desktop client facts that affect the backend

The Electron app runs **two `ApiClient` instances in two OS processes** (renderer plus `apps/desktop/src/main/ws-process.ts`), bridged by `token-bridge.ts`'s IPC single-flight. The renderer's own `refreshSession()` was never located; this is the leading, unreproduced explanation for the intermittent-401 bug BW2-03/BW3-03 in messaging-svc's auth path (OPEN; RA-06).

---

## 3. Workspace and crate structure

### 3.1 Design (DESIGN-DECISION)

A single Cargo workspace, services as independent binaries, sharing crates with exactly one cross-cutting concern each and **no** god-`common` crate. The design proposed a new top-level `rust/` directory (`rust/apps/<svc>`, `rust/crates/bliss-*`, `xtask/`) so Rust builds never collide with `services/<name>/Dockerfile` contexts during the mixed fleet. Application crates: the 12 service families plus `delivery-svc` and `outbox-redrive`. Proposed shared crates (14 plus 1 test-support):

| Crate | Responsibility (interface sketch) | Consumers |
|---|---|---|
| `bliss-auth` | EdDSA JWT verify against JWKS; single-flighted, cooldown-bounded `kid` cache (`verify_bearer`) | every HTTP/WS service |
| `bliss-authz` | authorization-version Redis guard, read side only (`AuthzGuard::check`, explicit `GuardOptions`); fail-closed | every service |
| `bliss-internal-auth` | `/internal/*` service-to-service auth | services exposing `/internal/*` |
| `bliss-kafka-auth` | Kafka client TLS/SASL config loader | every Kafka client |
| `bliss-db` | `PgPool` plus per-request RLS transaction helper (`with_org_context`); never exposes raw pool connections to handlers | every DB-backed service |
| `bliss-redis` | Redis client wrapper plus named constants for each key/channel family (`AuthzKeys::version(user_id)`) | services touching Redis |
| `bliss-kafka` | producer/consumer wrapper, idempotent-consumer helper matching `consumed_events` | Kafka services |
| `bliss-outbox` | generic transactional-outbox poller plus optional `LISTEN/NOTIFY` fast path | services with an `outbox` table |
| `bliss-crypto` | AES-256-GCM envelope encryption; KEK providers (dev Argon2id, Vault Transit) | the 5 `org_keys` services |
| `bliss-audit` | `write_audit` / `verify_chain`, byte-compatible audit hash | auth-svc only |
| `bliss-contracts` | per-route DTOs, OpenAPI source; pure `serde`, no infra dependency | HTTP services |
| `bliss-error` | one closed error-code enum with HTTP/WS encoding | every service |
| `bliss-observability` | `tracing`/OTel/metrics init, correlation-ID middleware | every service |
| `bliss-config` | typed env-var config loading | every service |
| `bliss-test-support` | fixture builders, cross-language test-vector loaders (JWT fixtures, crypto interop vectors) | every test suite |

Dependency rules: `bliss-error`, `bliss-config`, `bliss-observability` are leaves; `bliss-db`, `bliss-redis`, `bliss-kafka-auth` depend on `bliss-error`; `bliss-kafka` depends on `bliss-db` for idempotent-consumer bookkeeping; `bliss-outbox`, `bliss-crypto`, `bliss-audit` depend on `bliss-db` (and `bliss-kafka` for outbox); `bliss-auth`, `bliss-authz`, `bliss-internal-auth` depend on `bliss-redis` + `bliss-error`, never `bliss-db`; `bliss-contracts` depends only on `serde`. **No cycles, no app-to-app dependency, no service-specific business logic in any shared crate.** `bliss-test-support` is the single place where language-neutral fixture files (extracted from the Python/Go interop tests) are loaded, instead of each language hand-copying hex constants.

### 3.2 Actual layout (checked 2026-12-04 by directory and `Cargo.toml` inspection; not compiled)

The workspace is **`rust-services/`** (not `rust/`): services are directories at the workspace root (`rust-services/<service>/`, each with its own Dockerfile, tests, parity corpus and deploy overlay), shared crates in `rust-services/crates/`, tooling in `rust-services/tools/` (`response-diff`, `golden-capture`, `parity-runner`, `loadgen`, `ws-loadgen`, `ws-load`, `dev/cargo.sh`). Edition 2024; `rust-toolchain.toml` pinned (workspace `rust-version = "1.100"`); `unsafe_code = "forbid"`; `todo`/`unimplemented`/`dbg_macro` denied; `unwrap`/`expect`/`panic` warned. Workspace members cover all of: doc-converter, sticky-relay, sticky-svc, task-svc, integrations-svc, ws-gateway, telemetry-svc, auth-svc, billing-svc, email-worker, notification-svc, messaging-svc.

Crates present: `bliss-auth`, `bliss-authz`, `bliss-config`, `bliss-crypto`, `bliss-db`, `bliss-error`, `bliss-http-metrics`, `bliss-internal-auth`, `bliss-kafka`, `bliss-observability`, `bliss-outbox`, `bliss-outbox-worker`, `bliss-redis`, `bliss-worker-metrics`. Differences from the design: **not present** `bliss-audit`, `bliss-contracts`, `bliss-test-support`, `bliss-kafka-auth` (Kafka security is `bliss-kafka/src/security.rs`), and no shared `bliss-ratelimit` (telemetry-svc has its own `src/ratelimit.rs`); **added** `bliss-http-metrics`, `bliss-worker-metrics`, `bliss-outbox-worker`. The workspace rule "a shared crate exists because a service needs it, with real code and tests; no placeholders" explains the absence of crates with no consumer yet. Evidence level and test counts per crate: MIGRATION_STATUS.

---

## 4. Technology stack decisions

All DESIGN-DECISION, evaluated against workload facts (not popularity). ADR numbers in section 17.

| Concern | Design choice | Alternatives and why not | Actual in `rust-services/` (2026-12-04) |
|---|---|---|---|
| Async runtime (ADR-02) | **Tokio**, multi-thread; track latest stable, pin exact patch | async-std/smol: smaller Kafka/Postgres ecosystems, would need a bridge | Tokio |
| HTTP (ADR-03) | **Axum** (`tower` layers and typed extractors map onto FastAPI dependencies / chi middleware; native WS; `utoipa`/`aide` for OpenAPI) | Actix: actor-model ceremony, separate ecosystem from `tower` | Axum 0.8 in 9 services (auth, integrations, billing, messaging, sticky-svc, notification, telemetry, task, ws-gateway with `ws` feature); doc-converter and sticky-relay use `hyper`/`hyper-util` directly |
| Database (ADR-04) | **SQLx**, one `PgPool` per service, raw SQL via `query!`/`query_as!`. Chosen because `SET LOCAL` as the transaction's literal first statement becomes structurally enforceable | Diesel (sync-first, query-builder-first); SeaORM (abstraction hides the first-statement pattern) | SQLx 0.8 |
| Redis (ADR-05) | **fred** (async, pooling, reconnect, pub/sub, scripting, cluster-ready) | redis-rs + bb8/deadpool: more manual wiring | **`redis` crate 1.8** in `bliss-redis` (divergence from ADR-05) |
| Kafka (ADR-06) | **rust-rdkafka** over `librdkafka` (stronger rebalance/offset-commit; the C-library link is an accepted cost) | `kafka-rust` unmaintained; `rskafka` less mature rebalance handling | `rdkafka` 0.38 in `bliss-kafka` (see 10.7) |
| WebSocket (ADR-07) | Axum native (`tokio-tungstenite`); the risk is invariant porting, not the framework | standalone tungstenite server | Axum `ws` in ws-gateway |
| Serialization | Serde + serde_json; contracts stay JSON; no protobuf/Cap'n Proto (would force the Python/Go mixed fleet to speak it) | binary protocols | serde/serde_json (`preserve_order`, `float_roundtrip` for byte-parity) |
| JWT (ADR-08) | `jsonwebtoken` (or `josekit` if EdDSA maturity requires), implementing the **canonical** contract; hand-rolled thin JWKS cache with single-flight plus cooldown | | `bliss-auth` uses `ring` plus its own verification and JWKS cache (divergence); parity evidence in MIGRATION_STATUS |
| Password/KEK KDF | `argon2` (RustCrypto), pinned `time_cost=3, memory=64MiB, parallelism=4, keyLen=32` | | `argon2` |
| AEAD (ADR-09) | `aes-gcm` (RustCrypto); framing `0x01 \|\| key_version(u16 BE) \|\| nonce(12) \|\| ciphertext \|\| tag`, AAD = org_id | `ring`, hand-rolled | `aes-gcm` |
| Vault Transit | hand-rolled thin HTTP client (~30 lines in Go) with bulkhead pool, explicit timeout, `ErrUnavailable` vs `ErrCrypto` | general Vault SDK | `reqwest`-based; **`DATA_KEK_PROVIDER=kms` is refused at startup in Rust** (only the dev KEK provider is wired; D-03; per OWNER_DECISIONS_REGISTER D-I6) |
| Background jobs | Kafka plus DB outbox, one shared `bliss-outbox`; no new job queue | Celery/Sidekiq-style | `bliss-outbox` + `bliss-outbox-worker` |
| Observability | `tracing` + `tracing-opentelemetry` + `metrics`; correlation via `X-Request-Id` | `log` crate | `bliss-observability` (log-format byte parity; tracing deferred) plus `bliss-http-metrics`, `bliss-worker-metrics` |

Rejected outright: kafka-rust (unmaintained), async-std/smol, Diesel/SeaORM for RLS services, big-bang rewrites, a schema registry, a service mesh. No custom cryptographic primitive is implemented anywhere. Version policy: exact versions pinned per workspace (`[workspace.dependencies]`, committed `Cargo.lock`), bumped deliberately, with `cargo-audit`/`cargo-deny` CI jobs once Rust code exists (existing posture: dependabot and Trivy).

---

## 5. Request flow and service template

Target flow for an already-ported service (unchanged edge):

1. Frontend, then Caddy (WAF), then the owning service.
2. The HTTP layer verifies the JWT via `bliss-auth` (EdDSA/JWKS, canonical contract) and then the authorization-version guard via `bliss-authz` (Redis-backed, fail-closed).
3. For the 6 RLS databases, the DB crate opens a transaction and sets `app.org_id` as its **first statement** before any query (section 8.2).
4. Business logic runs; triggers, RLS and CHECK constraints stay in Postgres; the service does not reimplement them.
5. State changes needing propagation are written to the service's own `outbox` table in the same transaction and published to Kafka by a `bliss-outbox` poller (optionally accelerated by `LISTEN/NOTIFY`, preserving `outbox_wake_after_insert`).
6. Realtime-relevant events reach ws-gateway/delivery-svc over existing Kafka topics and fan out unchanged.

Each Rust service is a thin crate: config from `bliss-config` (same env-var names as its predecessor), errors via `bliss-error`, logs/metrics via `bliss-observability`, an explicit graceful-shutdown sequence (section 14), its own Dockerfile, a parity corpus against the legacy service, and a compose overlay that changes only that service (rollback is the same command without the overlay).

### 5.1 Per-service target notes

| Service | Rust target and key points |
|---|---|
| auth-svc | Modules `identity`, `orgs`, `authz`, `admin`, `billing_handover`. Owns `authdb` as the existing non-superuser role. Writer for `authz:v:*`/`authz:ready`/`orgsusp:*`; `authrl:*`/`captcha:*` ported as-is. Producer for `auth.events`, `routing.events.v1` (reporter's 60 s cadence carries forward BW2-06's single-site-no-consumer behavior). `authz_publish.py` poll loop becomes an outbox-pattern Tokio task. Sole token minter; must keep the authz-version-before-roles read order (7.6). Fail-closed on Redis unavailability and on missing RLS context. Highest OTel priority. Last in sequence; contract tests first. |
| billing-svc | Modules `ledger`, `purchases`, `razorpay`, `reconciliation`, `renewal`. `billingdb` has no RLS (D-01): must not silently add or omit it. No Redis today (BW4-01). Lazy Kafka producer to `billing.events.v1` (connects only when a row exists; port the laziness, it lets billing run in the Kafka-less staging compose). Razorpay webhook HMAC byte-exact; no retries on non-idempotent paths. Harness: `docker-compose.billing-staging.yml`. |
| integrations-svc | Modules `oauth`, `credentials`, `outbound`, `webhooks`. RLS present; `oauth_states` / `integration_connections.oauth_app_credential_id` SET NULL-on-delete preserved exactly. Uses `bliss-crypto`. Audit each third-party OAuth provider individually before porting. |
| sticky-svc | Smallest schema (4 tables, RLS); first real exercise of the RLS transaction pattern. Pairs with sticky-relay (separate binary; preserve the split). |
| task-svc | Modules `tasks`, `projects`, `schedules`, `analytics`. 8 FKs (5 CASCADE, 3 NO ACTION) preserved exactly. Producer+consumer on `task.events.v1`. Standard port. |
| telemetry-svc | Modules `beacons`, `timeline`, `anomaly`, `meeting_sync`. Date-range-partitioned: **reproduce partition-aware querying** (lower risk than consolidating to logical tables with a data move; AUDIT-VERIFIED risk Phase 2 s4d). No outbox table: pure consumer/sink; do not invent a producer role. |
| email-worker | Two Tokio tasks (invite consumer, relay consumer) in one binary. Health today is filesystem heartbeat files; port that, or add HTTP `/healthz` (improvement, not required for parity). `emaildb` has no RLS (D-02). |
| messaging-svc | Internal modules `chat`, `calls`, `mail`, `maps` sharing one `PgPool`; no lift-and-shift of the 114 routes. RLS present. Has its own Go crypto package. `outbox_wake_after_insert` stays in Postgres (optional `LISTEN/NOTIFY` consumer). Four maintenance binaries each as `[[bin]]`. `call_participant_stints_track()` trigger stays in Postgres (Rust need not write stint records on its ~20 write paths). Root-cause BW2-03 before, not during, the port. |
| notification-svc | Smaller mechanical service; `notificationdb` has no RLS (D-02). |
| ws-gateway | Main binary plus `delivery-svc` (routed-mode entrypoint) plus `outbox-redrive`. No persistent storage. Value is in invariants, not routes (section 11); port the 46-file Go test suite (including race tests) alongside the code. |
| sticky-relay | Stateless HTTP client to sticky-svc. Low complexity. |
| doc-converter | Thin HTTP/process wrapper around the same sandboxed LibreOffice invocation. |
| region-bridge | No target until the owner decision. |

---

## 6. Security hard constraints (index)

RLS and triggers stay in Postgres (ADR-11, 8.3); non-superuser, non-table-owner service role, verified per gate (8.2); tenant context as the transaction's first statement, fail-closed (8.2); canonical JWT contract (7.1); authz-version read order (7.6); MFA checks read live from the DB (7.4); audit hash proven independently of the DB trigger (7.7); crypto byte-compatible (7.5); no internal exception text to clients (14); no new identity platform or mesh (7.3, 12); doc-converter sandbox boundary preserved (1.2).

---

## 7. Authentication, authorization and cryptography

Authentication and authorization are deliberately **separate** crates/concerns (`bliss-auth`, `bliss-authz`), per the brief's instruction not to merge them into one generic layer.

### 7.1 Canonical JWT/JWKS contract (DESIGN-DECISION)

The contract a Rust implementation follows; **not** either language's current, slightly divergent behavior. Sources: `docs/audits/phase5/jwt_jwks_parity.csv` and `docs/audits/phase4/security_contract.md`.

| Point | Canonical Rust requirement | Python today | Go today |
|---|---|---|---|
| Algorithm | Ed25519/EdDSA, **explicitly pinned**, never inferred from JWKS key type | `algorithms=["EdDSA"]` | inferred from `kty`/`crv` via `jwx` (weaker) |
| Issuer | required, exact match | same | same |
| Audience | **must be explicitly decided** (intentionally unchecked, or required) | not checked | not checked |
| Clock skew | 30 s | 30 s | 30 s |
| Required claims | `sub`, `exp`, `iat`, `org_id` | `sub`, `exp`, `iat` | `exp` required; `sub` post-parse; `iat` **not required** |
| `exp: 0` | always "already expired" | correct | explicit patch for a `jwx` quirk |
| `roles` | always a JSON array; non-array is a hard parse failure (reject, neither coerce nor drop) | coerces to one-element list | silently drops to `nil` |
| `kid` miss | single-flighted, cooldown-bounded re-fetch (closes BW2-05) | `JwksCache`, 300 s TTL, 10 s kid-miss cooldown | `jwx` `jwk.Cache`, 5 min min-refresh; cooldown unconfirmed |
| Error bodies | fixed closed set of machine-readable `code` strings; never raw exception text | controlled `exc.code` | raw string concatenation inlining `err.Error()` on the authz-reject path (**BW2-04**: a `"`/`\` breaks the JSON) |
| Authz-version check | same Redis-backed guard contract; per-service opt-ins listed explicitly in a `GuardOptions` struct (e.g. Go `AllowAdminsWhenOrgSuspended`, used by notification-svc); confirm Python's equivalent at auth's migration gate (OPEN) | `authz_version.guard_from_env` | `authzver.Guard.Check` |

`exp: 0` is a known footgun for naive Rust JWT crates: verify explicitly during implementation. Audience validation is the one **OWNER-DECISION** (ADR-08): `bliss-auth` cannot ship final verification of that field until decided; every other field is unaffected. Audience decision status: see OWNER_DECISIONS_REGISTER and MIGRATION_STATUS.

### 7.2 Transition and compatibility

A Rust service verifying tokens minted by the still-Python auth-svc must accept every token the canonical contract accepts and nothing less strict than today's behavior for already-issued valid tokens. Tightening (requiring `iat`, rejecting non-array `roles`) is a **tightening of verification, not a breaking change to minting**: auth-svc already mints `iat` and array `roles` (Phase 2 s6), so no currently valid token becomes invalid and the rollout needs no coordinated flag day. A fixed fixture set (valid; expired; `exp:0`; missing `iat`; `roles` as bare string; unknown `kid`; wrong issuer) signed with a throwaway key is run through Python, Go and Rust verifiers asserting identical outcomes; **this must exist before any Rust JWT verifier is written** (status of the Rust-side parity run is in MIGRATION_STATUS; design-time status: proposed, not built).

### 7.3 Service-to-service authentication

Internal identity today is `internal_auth` / `internalauth` (header/token pattern, e.g. `X-Internal-Token`, `WS_GATEWAY_INTERNAL_TOKEN`, `MESSAGING_INTERNAL_TOKEN`; exact scheme not decoded at design time, OPEN). Decision: consolidate into `bliss-internal-auth`; **no new identity platform or mesh** (nothing shows the existing pattern is insufficient for about 7 known relationships). Credential lifecycle/rotation for internal tokens was never documented (OPEN: confirm before the first service exposing `/internal/*` ports). Kafka client authentication follows the same consolidation (`bliss-kafka-auth` in the design; in code it lives in `bliss-kafka/src/security.rs`).

### 7.4 Authorization model

- User identity: established by `bliss-auth`.
- Org membership, roles, permissions: from JWT claims (`org_id`, `roles`) plus the live authorization-version check (`bliss-authz`); never re-derived per service.
- **Ownership**: enforced by database owner-invariant triggers, not `bliss-authz`.
- **Tenant isolation**: enforced by RLS. `bliss-authz` is a request-level guard, not a data-access guard; the two layers are deliberately separate so a bug in one does not disable the other.
- Session revocation: authz-version bump triggers, Redis propagation, 20 s ws-gateway ping-tick backstop.
- MFA-sensitive operations: `user_has_verified_mfa()` is read live from the DB at the moment of an ownership-transfer attempt, never from a token claim (Phase 5 s8); do not add a token-claim shortcut.
- Route-level checks (`OrgAdminDep`-equivalent) stay per-service handler logic, not centralized.

Flow: client bearer JWT, `bliss-auth::verify_bearer()` (EdDSA verify, JWKS cache, canonical checks), `bliss-authz::check()` (Redis `authz:v:<user_id>` vs `claims.av`, fail-closed on Redis error), `bliss-db` org context for RLS databases, handler. A mutation affecting authz-version fires a Postgres trigger bump; auth-svc's outbox-pattern publish loop writes Redis `authz:v:*` with a Lua conditional set; `authz:changed` pub/sub makes ws-gateway force-close affected sockets within one 20 s ping tick (Workflow #3, `docs/audits/phase5/critical_workflows_complete.md`).

### 7.5 Cryptography and key management

Facts (SOURCE-VERIFIED static): AES-256-GCM envelope encryption; per-org DEK wrapped by a pluggable KEK; two KEK providers (`DevKEKProvider`: Argon2id-derived, dev/test only; `KMSKEKProvider`: HashiCorp Vault Transit, production; `aws-kms`/`gcp-kms` fail closed at construction in both languages); crypto-shredding by deleting an org's `org_keys` row. Python and Go match field for field:

| Property | Python (`crypto.py`) / Go (`internal/crypto/crypto.go`) |
|---|---|
| Ciphertext | `0x01 \|\| key_version(u16 BE) \|\| nonce(12) \|\| AES-256-GCM(ct\|\|tag)` |
| AAD | org_id |
| Argon2id dev KEK | `time_cost=3, memory=64MiB, parallelism=4, keyLen=32` |
| Wrapped DEK | `nonce(12) \|\| AES-256-GCM(dek)`, AAD=org_id |
| Prod KEK | Vault Transit, self-describing `vault:vN:...` passthrough |
| DEK rotation | lazy; old ciphertext keeps decrypting via embedded `key_version` |
| Crypto-shredding | deleting `org_keys` row makes data unreadable; Go fails closed with "no DEK for org... crypto-shredded?" |
| First-DEK / rotation concurrency | `pg_advisory_xact_lock(hashtextextended("org_dek_rotate:"+orgID, 0))` in Go (verified); Python-side lock key not re-confirmed (OPEN, low priority) |

Interop vectors (identical in both test files; non-production test material): fixed AES key `0x00..0x1f`, nonce `0x00..0x0b`, ciphertext blob (`key_version=7`, org A, plaintext `"blisswork-interop-fixture"`), Argon2id KEK digest for a fixed passphrase/salt, wrapped-DEK bytes. Each suite decrypts the blob, re-encrypts to the identical blob, rejects a tampered blob and wrong org_id (AAD), round-trips `key_version` 0 and 65535, derives the same KEK and unwraps the wrapped DEK. Already resolved asymmetry: Python `Cryptor.encrypt()` now enforces `0 <= version <= 0xFFFF` before packing (same as Go).

Rust compatibility contract (`bliss-crypto`): reproduce the framing byte for byte via `aes-gcm`; AAD = org_id; Argon2id with the pinned parameters verified against the shared `KEK_HEX` vector; Vault Transit client with synchronous-by-design calls, small bounded pool (bulkhead: an unbounded pool against a slow KMS turns a slow Vault into a total outage), `ErrUnavailable`-vs-`ErrCrypto` for retry-ability (port the Go `unavailableError`/`vaultStatusUnavailable` design, the most mature classification); DEK cache with hit/miss counters and lookup-duration histogram; a third (Rust) interop file asserting the identical `BLOB_HEX` / `KEK_HEX` / `WRAPPED_DEK_HEX`. Password hashing (Argon2, distinct from the KEK KDF) is Python-only today (auth-svc is the sole credential minter): the Rust auth-svc uses `argon2` with equivalent parameters; not a cross-language question.

Open: **D-03** (which KEK backend production uses; requires reading production config, deliberately not done; design supports both providers; deployment config only); executing the existing Python and Go interop suites (a toolchain gap, RA-03); Rust-side status in MIGRATION_STATUS (`bliss-crypto` parity validated against the real deployed Python `Cryptor`; KMS provider refused at startup in Rust, see section 4).

### 7.6 Authorization-version read-order contract (security-critical)

A Rust token-minting implementation (auth-svc only) must (1) read `authz_version`, (2) read the roles/permissions to embed, (3) mint with those values, in that order. The migration comment's reason: "a change that commits in between then yields a token with the old version and the new roles (rejected as stale, harmless); the reverse order could yield old roles under a new version, which would pass the check." Reversing it reintroduces a privilege-escalation-adjacent race. The test must be a concurrency-ordering test that forces a role change to commit between the two reads and asserts the token is rejected as stale (acceptance criterion 2 in the mixed-fleet document), not a code-review check.

### 7.7 Audit integrity

Must be preserved exactly: SHA-256; canonical serialization with ASCII Unit Separator `\x1f` joins; `entry_hash = SHA256(prev_hash || canonical(org, actor, action, target, meta, at, seq))` (`seq` included, so rows cannot be renumbered); `prev_hash` equals the previous row's `entry_hash` per org, or 32 zero bytes for the first; gapless per-org `seq` from 1; 32-byte digests; per-org advisory lock `pg_advisory_xact_lock(hashtext('audit:' || org_id))` taken by both the trigger and the application's `write_audit` (same key); append-only (`audit_log`, `org_owner_assignments` reject UPDATE/DELETE, sole exception: `audit_log` rows of an org whose `deleted_at` is set, the purge path); verification recomputes each `entry_hash` and walks the chain.

| Mechanism | Postgres (unchanged) | Rust (`bliss-audit`) |
|---|---|---|
| Sequence contiguity, linkage shape, digest length | `audit_log_chain_guard` (BEFORE INSERT) validates every writer unconditionally | nothing; inherited |
| Append-only | `audit_log_append_only` | nothing |
| **Hash computation** | **not enforced** (trigger validates shape, does not recompute) | **required**: reproduce `_audit_entry_hash` field order and `\x1f` join with `sha2` |
| Verification (recompute-and-compare, presumably behind `GET /audit/verify`, handler never opened to depth, OPEN) | not in DB | **required**: reproduce identical logic |

Consequence: a hash bug could produce a chain that **passes** the DB check yet is cryptographically meaningless, so Rust hashing must be proven independently of the trigger. Acceptance: write one Rust row immediately after the last Python row and run the existing verification over the combined chain. **D-04:** `audit_append()` is designed to become `SECURITY DEFINER` (owner the app cannot become) once `scripts/provision-audit-roles.sql` runs (revert script exists); whether it has been run anywhere is unconfirmed (the live check was denied in Phase 5). The target assumes the provisioned posture; Rust calls `audit_append()` identically either way; the status must be confirmed (read-only `\dp audit_log`) before auth-svc's gate closes.

---

## 8. Database architecture and conventions

### 8.1 Hard constraint

**Preserve database-per-service ownership exactly.** No database is merged, no service gains cross-database access, no schema is consolidated to simplify Rust. No Rust service may be given a connection string or role for a database it does not own. A service needing another's data either keeps its own Kafka-consumed projection (each `org_keys` service keeps an independent copy: crypto-shredding needs independently deletable DEKs) or calls the owner's internal HTTP API.

### 8.2 RLS and tenant isolation (most security-critical design item)

Existing mechanism (AUDIT-VERIFIED, canonical copy `task-svc/migrations/009_org_isolation.sql`): a per-database `apply_org_isolation(target_table, org_column)` function does `ENABLE` and `FORCE ROW LEVEL SECURITY` (FORCE required because the service role owns its tables) and a policy `org_column = current_setting('app.org_id', true)::uuid OR current_setting('app.bypass_rls', true) = 'on'` with the same `WITH CHECK`. **Fails closed**: unset `app.org_id` yields zero rows ("a forgotten `SET LOCAL app.org_id` becomes a visible bug, not a silent leak"). `app.bypass_rls` is only for trigger-raised system-internal writers for their own statement (e.g. `call_participant_stints_track()`), never ordinary request code. Present in authdb, integrationsdb, messagingdb, stickydb, taskdb, telemetrydb; absent in billingdb, notificationdb, emaildb.

Mandatory Rust design requirements:

| Requirement | Design |
|---|---|
| Every tenant-scoped request establishes org context | `bliss-db::with_org_context(pool, org_id, f)` is the **only** sanctioned path; no raw-pool escape hatch for application code |
| Right transaction, first statement | context applied as literally the first statement on the `Transaction` the closure uses |
| Transaction-scoped equivalent of `SET LOCAL` | transaction-local setting; Postgres resets it at COMMIT/ROLLBACK |
| No leakage between pooled connections | connection returns to the pool only after COMMIT/ROLLBACK; a bypassed helper yields zero rows, not another tenant's |
| Fail-closed on missing context | inherited from the policy; cannot fail open short of connecting as the table owner |
| Controlled bypass | **design: `bliss-db` exposes no bypass helper**; legitimate bypass is Postgres-side inside triggers |
| Never superuser/table-owner for requests | hard requirement; a deployment-config property verified in each migration gate |
| Background jobs set tenant context | outbox pollers and scheduled tasks touching RLS tables call the helper per org; cross-org maintenance jobs iterate per org or run explicitly authorized system-internal |
| Retries restore context | each retry is a new call (new transaction) that re-issues the setting |
| Cancellation/rollback leaves no state | `Transaction::drop` issues implicit ROLLBACK; a cancelled task cannot leave `app.org_id` on a pooled connection |

Injection note: Postgres does not allow bind parameters in `SET`. The design therefore required validating `org_id` as a well-formed UUID before building `format!("SET LOCAL app.org_id = '{org_id}'")` (what the Python/Go services do was not verified, OPEN).

**Implementation differences (checked in code, not compiled):** `rust-services/crates/bliss-db/src/tx.rs` exposes a scoped `Tx` (not a function named `with_org_context`) whose constructor applies the scope as the first statement via `SELECT set_config('app.org_id', $1, true)` with a **bound parameter** (also `app.user_id` when a caller is given), which sidesteps the string-interpolation concern. It **does** expose a system scope: `Scope::System` sets `app.bypass_rls = 'on'`, gated behind the Cargo feature `system-scope` and a `SystemPurpose` type; all nine database-backed services enable that feature (billing documents use for webhook, reconciliation, renewal scan). This diverges from the design statement "no bypass helper exposed to application code" and is an open review point for each service's migration gate (item 4), not a settled decision. Evidence level for `bliss-db`: MIGRATION_STATUS (integration-tested against real Postgres with the production RLS policy; fail-closed, no pool leakage).

**Databases without RLS (billingdb, notificationdb, emaildb): explicit options, not a silent gap**

| Option | Description | When |
|---|---|---|
| A | Preserve application-level filtering: explicit `WHERE org_id = $1` on every query, reviewed for completeness at the gate, no DB backstop | owner confirms intentional and review finds no gap |
| B | Introduce approved RLS (`apply_org_isolation()`). Old Python/Go code never sets `app.org_id` and would see zero rows under `FORCE ROW LEVEL SECURITY`, so RLS enablement and the Rust cutover of that service are **one coordinated change**, never run independently against the live legacy version | owner decides to close the gap |
| C | Accept the risk with an explicit dated sign-off recorded in the service's gate artifact | only with explicit owner sign-off; never a silent default |

The choice (D-01/D-02, section 19) must be made once, explicitly, before that service's Rust cutover. Pre-existing confirmed negative: no `CREATE TRIGGER` in billing/notification/email migrations: there is nothing partial to preserve, the decision is binary.

### 8.3 Trigger and function preservation

**Standing rule: keep every trigger and RLS policy in Postgres.** A Rust service inherits them by connecting to the same database. Guarantees are only lost if (a) a Rust service connects as superuser/table owner (voiding the owner-invariants migration's caveat) or (b) a schema "cleanup" removes one: both avoided by policy and gate review, not Rust code.

| Mechanism | DB | Postgres keeps enforcing | Rust code needed |
|---|---|---|---|
| `orgs_owner_guard`, `orgs_owner_insert_guard`, `orgs_deleted_guard`, `user_roles_owner_guard`, `users_owner_guard`, `users_owner_mfa_guard` | authdb | yes | no (verify role is non-superuser/non-owner) |
| `audit_log_append_only`, `org_owner_assignments_append_only` | authdb | yes | no |
| `authz_bump_user_roles`, `authz_bump_users`, `authz_bump_owner` | authdb | yes (the bump) | **yes**: mint read-order (7.6) |
| `audit_log_chain_guard` | authdb | yes | **yes**: hash and verify byte-exact (7.7) |
| `audit_append()` as `SECURITY DEFINER` after provisioning | authdb | if provisioned | no (D-04) |
| `apply_org_isolation()` / RLS policies | auth, integrations, messaging, sticky, task, telemetry | yes | operational: set context per request |
| `outbox_wake_after_insert` (`pg_notify` latency hint) | messagingdb | yes if kept | optional `LISTEN outbox_wake`; polling-only is correct but slower (8.6) |
| `call_participant_stints_track()` | messagingdb | yes | no |
| CHECK-constraint enums (`calls_kind_check`, `attachments_size_bytes_check` ...) | messagingdb sampled | yes | Rust `enum`s derived **from** the constraints |
| none exist | billing, notification, email | n/a | D-01/D-02 |

CHECK constraints: only messagingdb was sampled (15 of 932 raw rows; a 100 MB attachment ceiling, about 12 enum-style `= ANY(ARRAY[...])` checks). For every service, sample its constraints with `pg_get_constraintdef` and derive Rust enums from them before porting (gate item 3 in the mixed-fleet document).

### 8.4 Transactions and pools

One `PgPool` per service, one role per database, no pgbouncer today (Phase 2 s4b). Observed 44 of `max_connections=200` (22%), in a near-zero-load sandbox: a provisional starting point only. Each request-scoped unit of work runs in a single transaction (8.2).

### 8.5 Schema evolution policy (DESIGN-DECISION)

- Keep each service's `migrations/` directory of hand-written numbered SQL files and its existing runner; **no Rust-specific migration DSL**; `sqlx migrate` is available but not the house convention (avoids two formats per service during the mixed-fleet window). Keep `scripts/check-migrations.mjs` and `scripts/check-migrations-policy.mjs` (the `migration-backcompat` CI gate; both exist). A Rust port inherits the service's migration history unchanged.
- **Expand and contract** for any schema change touching a service mid-migration: (1) expand: additive nullable columns/tables, never rename/drop what the old implementation reads; (2) both implementations must read and write the expanded schema (verified at the gate); (3) contract (drop/rename) only after full cutover and removal of the old deploy, in a later migration. This is also what keeps rollback open.
- Migrations and deploys stay decoupled; no migration may require old and new implementations to deploy atomically.
- Each migration has a tested rollback path (per the existing `migration-backcompat` convention). A Rust service's first migration, if any, must be forward/backward compatible with the legacy version still running during canary.
- New indexes: `CREATE INDEX CONCURRENTLY` (required going forward; whether existing files follow it was never checked, OPEN). New CHECK/FK constraints: add `NOT VALID`, then `VALIDATE CONSTRAINT`.
- Backfills: none expected (the port targets the existing schema). The only possible one is RLS enablement under D-01/D-02 option B (additive, but sequenced with the Rust cutover; see 8.2).
- Ownership: one `migrations/` directory per service and its codeowners; no cross-service migration dependency.

### 8.6 Outbox pattern and background jobs

Existing (AUDIT-VERIFIED, BW-04): nearly every service pairs an `outbox` table (written in the same transaction as the business change) with `consumed_events`/`idempotency_keys` on the consume side, implemented independently per service per language. telemetry-svc is the exception (no outbox; INFERRED pure consumer/sink). Target: one `bliss-outbox` crate (`OutboxPoller::run(pool, kafka_producer, table_name)`) reused everywhere, closing the BW-04 risk of reintroducing duplicate-delivery bugs.

Poller behavior preserved exactly: (1) poll `published_at IS NULL` rows on an interval; (2) publish each to its topic; (3) set `published_at` on confirmed delivery; (4) per-row exponential backoff via `next_attempt_at` (1 s doubling to about 4 minutes, per messagingdb `0042_outbox_wakeup_and_backoff.sql`) for rows Kafka rejects for a reason about the row, so a few permanently unpublishable rows cannot starve the queue (retried forever, never dropped, never blocking healthy rows).

Latency: where `outbox_wake_after_insert` exists (messagingdb only), a Rust poller may `LISTEN outbox_wake` and poll on notification. Dated measurement (migration comment, 2026-10-23, pre-trigger poll-only): p50 159 ms, p95 425 ms, max 482 ms. Acceptance requires only p95 not regressing past that baseline.

Consume side: each service's idempotency table is preserved per service via `bliss-kafka`'s consumer wrapper: check-and-insert in the same transaction as the business effect, or where the existing design uses a separate dedup table read before the transaction, preserve that exact ordering (confirm per service at the gate).

| Current worker | Service | Rust target |
|---|---|---|
| 2 Kafka consumers (invite, relay) | email-worker | 2 Tokio tasks in one binary |
| `outbox_poller.py` | billing-svc | `bliss-outbox` inside billing-svc |
| `refresh_worker.py`, `outbox_drain.py` | integrations-svc | Tokio background tasks |
| `schedule_worker.py` | task-svc | Tokio background task |
| `sweeper.py`, `reconcile.py` | telemetry-svc | Tokio background tasks |
| sweep/redrive split | sticky-svc, sticky-relay | stay two separate services |
| `cmd/outbox-redrive` | ws-gateway | separate binary `outbox-redrive` |
| `cmd/backfill-threads`, `prune-event-tables`, `gc-attachments`, `redrive-dead-letters` | messaging-svc | separate `[[bin]]` targets in the crate |
| org-deletion purge family (`org_purge_tables`/`org_purge.py`) | auth, task, telemetry, notification | each service's own Rust purge job, coordinated via events; no central orchestrator |

No new job queue or scheduler. Every background job touching an RLS table sets tenant context per org (8.2); `gc-attachments`-style cross-org jobs iterate per org rather than running under a bypass role.

---

## 9. Redis contracts and design

### 9.1 Must stay byte-for-byte identical

| Key / channel | Owner | Why |
|---|---|---|
| `authz:v:<user_id>` | auth-svc writes; every service reads | live Python/Go cross-language contract (direct side-by-side read, Phase 4 s7) |
| `authz:ready` | auth-svc writes; every service reads | fail-closed sentinel |
| `authz:changed` (pub/sub) | auth-svc publishes; ws-gateway subscribes | mid-session revocation |
| `orgsusp:<org_id>` | auth-svc writes; services + ws-gateway read | org-suspension flag |
| `orgsusp:changed` (pub/sub) | auth-svc publishes; ws-gateway subscribes | suspension announcement |
| `presence:u:<user_id>`, `presence:o:<org_id>` (ZSETs) | ws-gateway only | a rolling old+new ws-gateway deploy must agree |
| `outbox:user:<user_id>` (ZSET replay outbox) | ws-gateway only | same |
| `node:<node_id>` | ws-gateway only | cross-node push routing (existence verified; structure INFERRED) |

Use the identical literal strings, not "reasonable-looking" variants (not `authz_version:` for `authz:v:`): during any mixed-fleet window a Rust auth-svc and a Go messaging-svc share one Redis.

### 9.2 May be redesigned

The Lua "set only if newer" script in `authz_publish.py` (preserve the observable behavior: an out-of-order write never clobbers a newer `authz:v:*`); the `captcha:<id>` Lua body (never extracted, OPEN; confirm no other service reads the key); `authrl:<method>:<path>:<ip>` (auth-svc's hand-rolled limiter); `slowapi`/`limits` key formats (a library internal, not a contract; a Rust limiter must pick and document its own consistent format; one shared `bliss-ratelimit` pattern is the design, not per-service ad hoc). ws-gateway's `s.tag(id)` wrapper (body never read, plausibly a Cluster hash-tag convention, OPEN: read before porting). `org_admins:{org_id}` (notification-svc) and `donation_order:{id}` (billing-svc) were named by grep only (OPEN).

### 9.3 Unknowns and design

Live Redis `INFO`/keyspace stats were never obtained (password deliberately not retrieved without authorization): affects capacity planning, not correctness. TTLs for `authrl:*` and `captcha:*` not extracted (OPEN). `bliss-redis`: one pool per service; named-constant key builders for every 9.1 row (the main guard against an accidental rename); a dedicated subscriber connection for pub/sub; Lua `EVAL` for conditional set; native `MULTI`/pipeline for ws-gateway ZSET operations. Rate limiting: today 5 of 6 Python services use `slowapi`; billing-svc has none (BW4-01). A shared limiter would be available to billing, but **applying it to billing is gated on D-01**, not a default. Status: bliss-redis uses the `redis` crate (section 4); "rediss:// vs a real TLS Redis: not run" per MIGRATION_STATUS.

---

## 10. Kafka and event architecture

### 10.1 Topic contracts (AUDIT-VERIFIED, `docs/audits/phase5/kafka_contracts_complete.csv`)

| Topic | Producer | Known consumer groups | Notes |
|---|---|---|---|
| `auth.events` | auth-svc | `ws-gateway-prod` (broadcast) | |
| `task.events.v1` | task-svc | `ws-gateway-prod`, `task-svc` | |
| `messaging.events.v1` | messaging-svc | `ws-gateway-prod`, `messaging-svc`, `messaging-svc-inbox-tasks` | |
| `notification.events.v1` (+ `.dlq`) | notification-svc | `notification-svc` | |
| `integration.events.v1` | integrations-svc | `integrations-svc` | |
| `routing.events.v1` | auth-svc (`reporter.py`, 60 s) | `auth-routing-site-a` (zero active members: consumer deliberately not started, no `site_endpoint_map` in this single-site deployment) | 12 partitions, 1 active (fixed `site_id` key); the only topic with sustained traffic in the sandbox; root-caused as an intentional harmless single-site no-op (Phase 3 s7) |
| `ws.fanout.parked.v1` | ws-gateway (`durable/park.go`) | not confirmed | DLQ-adjacent parking |
| `email-worker-dlq` | email-worker | email-worker/relay consumer | |
| `region-bridge-dlq` | region-bridge (not deployed) | none | pre-provisioned |
| `billing.events.v1` | billing-svc (lazy: connects on first outbox row) | none observed | topic did not exist in the sandbox |

Kafka-related config seen: `TOPIC_PARTITIONS=12`, `NOTIFICATION_PARTITIONS=200` (with headroom). Eleven topics exist; ten had never carried a message in the sandbox, a property of the sandbox, not evidence the topics are unused in reality.

### 10.2 Event compatibility

A Rust producer must stay consumable by still-running Python/Go consumers, and vice versa, for that topic's migration window. Payload schemas were never exhaustively documented (OPEN). Before any Rust producer/consumer for a topic ships: (1) read every existing producer's and consumer's payload code; (2) document the schema (JSON Schema or a Rust/Python/Go struct triplet; `bliss-contracts` in the design); (3) build the bidirectional mixed-fleet test: a Rust consumer joining the same group as an existing consumer handles an existing-producer message without error, and vice versa. This is a per-topic, per-service gate item, not solved once.

### 10.3 Outbox

Kept exactly (section 8.6). **A database commit is never treated as proof of Kafka delivery**; the outbox table stays authoritative (`outbox_wake_after_insert`'s own comment: "never the record").

### 10.4 Versioning

New event shapes use an explicit `v1`/`v2` topic suffix (already the convention on `task.events.v1`, `messaging.events.v1`); formalized as the house convention. A Rust consumer for an existing topic must **tolerate unknown fields** (no `#[serde(deny_unknown_fields)]` on Kafka payload types). Deprecation follows expand-and-contract: add the new version alongside, remove the old only after every consumer group migrated. **No schema registry** (ADR-13): eleven topics have operated without one, and it would be new infrastructure every remaining Python/Go service must adopt during the mixed fleet.

### 10.5 Consumer-group topology

ws-gateway's Kafka client must run as either `ws-gateway-<nodeId>` (one group per pod, **broadcast**, currently deployed) or the single stable group `delivery-svc` (**routed**, built, never deployed): differing only in `group.id`. Routed mode: see section 11.3.

### 10.6 Partitioner contract (found in code; not in the original design text)

The key-to-partition mapping is part of the per-key ordering contract during a mixed rollout or rollback, so a Rust producer must match the service it replaces. `rust-services/crates/bliss-kafka/src/partitioner.rs` implements `Partitioner::KafkaGoHash` (default; segmentio/kafka-go v0.4.48 `Hash` with FNV-1a 32-bit, `int32(hash) % n`, negative values negated; used by Go services) and `Partitioner::Murmur2` (aiokafka `DefaultPartitioner`; Python services). MIGRATION_STATUS records the kafka-go Hash agreement over 33,852 placements; that evidence predates the rdkafka switch and must be re-run.

### 10.7 ADR-06 (rust-rdkafka) and the D-10 deviation

ADR-06 chose `rust-rdkafka`. Earlier implementation work used pure-Rust `rskafka`, which deviated from the ADR and was recorded as **D-10**, blocking the consumers. Current state (OWNER_DECISIONS_REGISTER D-10 and MIGRATION_STATUS): **resolved** by implementing `bliss-kafka` on `rdkafka` 0.38 as the unified producer/consumer client; `rust-services/crates/bliss-kafka` (consumer, producer, partitioner, retry, security, stuck-metrics, topics) exists and `Cargo.toml` depends on `rdkafka`. Still required: re-run the sticky-relay real-broker parity evidence, and prove consumer rebalance, manual commit and real-TLS integration; D-08 (chrono advisory) should be re-checked with `cargo deny` once rskafka is out of the graph. Reasons for rdkafka: stronger rebalance/offset-commit correctness, directly relevant to the untested routed-mode rebalance; accepted cost: depends on the `librdkafka` C library (vendored/linked via `cmake-build`).

---

## 11. WebSocket and realtime architecture

One of the two highest-risk workstreams (the other is crypto verification). ws-gateway's Go implementation contains incident-informed concurrency invariants a naive Rust rewrite will not reproduce automatically. **Every row below is ported as an explicit, tested invariant, not re-derived from idiomatic async Rust.**

### 11.1 Non-negotiable invariants (AUDIT-VERIFIED Phase 1 s7, full source read)

| Invariant | Go mechanism | Rust translation |
|---|---|---|
| Bounded per-connection send buffer, non-blocking fan-out | `make(chan []byte, 64)`: deliberately not 512, because `n x 24` bytes/connection OOM'd a pod near 13k sockets at 512 in production | `tokio::sync::mpsc::channel(64)`; the exact 64 and its incident rationale ported as a documented constant; any change is a capacity decision needing load-test evidence (RA-05, ADR-14) |
| Shed-and-replay on full buffer | full buffer closes the connection (shed); every event is durably written to the per-user Redis replay outbox **before** fan-out; client recovers on reconnect via dedup-by-`eventId` | `try_send`; on `TrySendError::Full` close the connection. The replay-outbox write must complete (or be guaranteed) before fan-out: this ordering, not the buffer size, is the correctness-critical part (at-least-once delivered, exactly-once observed) |
| Race-guarded teardown | `writerStopWait`/`workerStopWait` (5 s bounds) drain the heartbeat goroutine and the connect-time presence-registration goroutine **before** presence is withdrawn, preventing a heartbeat after cleanup's `ZREM` re-adding a ghost online entry (documented prior incident) | `CancellationToken`/`Notify`-gated two-phase drain: await both tasks (5 s timeout) before the presence-withdrawal `ZREM`; explicit join/await, not "spawn and hope" |
| Mid-connection authorization re-check | 20 s ping tick re-checks token expiry **and** `CheckAuthz`; fail-closed on Redis error; `CloseSession`/`CloseUserBelow`/`CloseOrg` give immediate targeted disconnect with the tick as backstop | `tokio::time::interval(20 s)` per connection (or a shared interval scanning all) calling `bliss-authz`; any Redis error closes the connection |
| WebRTC signaling bypass | `rtc.offer`/`rtc.answer`/`rtc.ice`/`rtc.cancel` are **not** persisted to the replay outbox or Kafka; direct local fan-out or cross-node push; 200 frames/s/connection with non-fatal `rtc.rate_limited`; `fromUserId` server-stamped from verified claims; cross-org signaling rejected | same bypass; these 4 frames never touch outbox/Kafka; token-bucket limiter (`governor` or equivalent) at 200/s; `fromUserId` read only from verified `Claims` |
| Durable delivery / DLQ classification | `PartialError` identifies which bulk-outbox recipients failed; Redis errors classified "rejected" (park, won't succeed) vs "transient" (always retry, never park) | `enum RedisFailureClass { Rejected, Transient }` ported 1:1 from `durable/park.go`/`retrier.go`; read and copy the list, do not re-derive |
| Presence across **every** org the user belongs to | fixes a prior multi-org offline bug; async and bounded because it costs 3 Redis calls per org | spawned Tokio task with bounded timeout, off the accept path |

### 11.2 Connection lifecycle

Establishment, authentication (`bliss-auth`), registration (presence across every org, async), subscription, message delivery (bounded channel, shed-and-replay), heartbeat (ping tick), authorization re-check (same tick), disconnect, teardown (race-guarded), recovery (replay-outbox reconnect). Invariant: no cleanup step (presence withdrawal) may run concurrently with a heartbeat or registration task that could still write presence data.

### 11.3 Broadcast vs routed mode

| Dimension | Broadcast (deployed) | Routed (`delivery-svc`, built, **never deployed**) |
|---|---|---|
| Behavior | each pod runs its own group (`ws-gateway-<nodeId>`); full stream to every pod, each discards what is not for its local users | one stable group `delivery-svc` partitions the stream once; looks up the target's node via the node registry and pushes via `/internal/push` |
| Failure | pod death loses only that pod's connections; **adding pods adds socket capacity but not consumption-cost reduction** | replica death triggers ordinary rebalance; **untested**: whether in-flight parked/retried deliveries (the `durable` package's state) resume correctly on the inheriting replica |
| Migration | no change; today's default | **never treat a Rust port as validated by source inspection.** `loadtest/` has real broadcast profiles at 0/500/1500/2400 connections and zero evidence of routed mode, node failure or rebalance (Phase 3 s9) |

Routed mode is not enabled or redesigned incidentally; it is preserved as configuration. **Validation plan before any production activation (RA-02; not executed):** (1) isolated compose stack (never the production host) with the Rust `delivery-svc`; (2) re-run `loadtest/k6/websockets.js` plus `ws-step.sh` unmodified at the 500/1500/2400 tiers; (3) add the missing scenario: kill a `delivery-svc` replica mid-test, confirm orphaned partitions rebalance within an expected window and no client-visible loss (checked via replay outbox/dedup); (4) only then consider production; that decision is out of design scope.

### 11.4 Backpressure policy

Full buffer: shed (close), never silently drop or queue unboundedly. Slow clients: shed and rely on replay recovery. "Dropped" means shed from the live channel but already durable in the replay outbox; true loss is a regression. The 64-slot bound is the only queue. Per-connection memory: Rust `mpsc` per-slot cost differs from Go's (Go's `n x 24` bytes); measure, do not assume. Global memory limits: no explicit mechanism found (OPEN; confirm whether a connection-count cap exists before assuming none is needed). Shutdown: the `hub.CloseAll()` equivalent closes every live connection cleanly so clients reconnect elsewhere.

### 11.5 Required realtime tests

Concurrent connect/disconnect under load; mid-connection revocation; buffer saturation (reproduce the 512-to-64 conditions at small scale); slow clients; replay after shed; duplicate rejection; ordering; multi-device delivery; **Kafka rebalance under routed mode**; reconnection storms. Equivalence is proven by running the ported Go suite's 46 files of scenarios (incl. `presence_heartbeat_race_test.go`, `authz_e2e_test.go`, `hijack_timeout_test.go`, `shutdown_test.go`) against Rust, translated alongside the code. Measured status of the Rust ws-gateway: MIGRATION_STATUS.

---

## 12. Internal service communication

Known relationships (all at COMPONENT-ONLY contract depth; none opened to request/response/retry depth):

| Caller | Receiver | Protocol / auth | Note |
|---|---|---|---|
| sticky-relay | sticky-svc | HTTP, `STICKY_INTERNAL_BASE`, internal token | |
| `delivery-svc` (routed only) | ws-gateway `/internal/push` | HTTP, `WS_GATEWAY_INTERNAL_TOKEN` | same Rust workspace; DTO via contracts crate |
| ws-gateway delivery-ack dispatcher | messaging-svc `/internal/messages/delivered` | HTTP batched, `MESSAGING_INTERNAL_TOKEN` | batch size/interval never recorded: read from source (OPEN) |
| auth-svc | doc-converter | HTTP (`doc_converter_client.py`) | idempotent by construction; lowest-risk relationship |
| task-svc | messaging-svc (`task_discussions` bridging) | **protocol unconfirmed (HTTP or Kafka)** | RA-13; confirm before either service ports |
| various | auth-svc `/internal/*`, `/internal/v1/admin/*` | HTTP, distinct internal-auth dependency (INFERRED from prefix) | |
| various | messaging-svc `internal_*.go` | HTTP, `X-Internal-Token` (header pattern confirmed by grep) | |
| graph-gw | auth-svc `GET /auth/users`; messaging-svc `GET /api/v1/inbox/peers` | HTTP, forwarded bearer | see the graph-gw note in the mixed-fleet document |

Decision: keep every relationship as direct HTTP authenticated by `bliss-internal-auth`; no internal gateway or mesh. Pre-migration closure is per service: a service may not port until its own inbound/outbound internal APIs are opened to request/response-shape depth (e.g. sticky-relay needs only its call into sticky-svc).

---

## 13. Observability

Instrumentation conventions only; deploying the observability stack is out of scope here.

**Current state (AUDIT-VERIFIED, BW-06, BW2-02).** Services are instrumented in code (`shared/tracing`, `shared/logging_setup`; ws-gateway alone has a 932-line `metrics.go`), but the stack (`otel-collector`, `prometheus`, `pushgateway`, `postgres-exporter`, `redis-exporter`, `kafka-exporter`, `cadvisor`, `alertmanager`, `tempo`, `loki`, `grafana`) defined in `docker-compose.prod.yml` was **not running** on the inspected host because `Makefile` `DEPLOY_CORE_SERVICES` deliberately excludes those 11 containers from `make prod-deploy` (design, not failure). `pg_stat_statements` was not installed (RA-09). A Rust rewrite does not fix this; performance targets cannot be validated without it. Current deploy state of observability: see OBSERVABILITY-ALERTS and the operations documents, not asserted here.

| Concern | Convention (via `bliss-observability`) |
|---|---|
| Logging | `tracing` + JSON subscriber; every line has `service`, `request_id`, `org_id` where applicable, `trace_id`/`span_id` |
| Tracing | `tracing-opentelemetry`, OTLP to the existing `otel-collector`; no new endpoint |
| Metrics | `metrics` + Prometheus exporter, existing `pushgateway`/`prometheus` scrape convention |
| Correlation | `X-Request-Id` accepted and propagated end to end (generate only if absent), matching the `authDiag` convention used to debug BW2-03 |
| Error classification | every `AppError` variant tagged with category and retryable for metrics |
| Audit events | `write_audit` calls get a span so slow/failing audit writes are visible |

Minimum per-service metrics: request latency p50/p95/p99 by route; DB query latency by operation (answers the `pg_stat_statements` gap at the application layer); Kafka consumer lag by topic/partition/group (the `routing.events.v1` anomaly was only found by manual inspection); Redis latency and pool saturation; ws-gateway live connection counts per pod; backpressure/shed counter (so the 512-to-64 incident class is visible immediately); outbox backlog (unpublished rows) per service; worker failures and retries per job; authentication failures by reason (expired, bad signature, unknown kid, missing claim) and authorization failures (stale authz-version, insufficient role), counted separately so a kid-miss flood is distinguishable. Actual crates: `bliss-observability` (log parity; tracing deferred), `bliss-http-metrics`, `bliss-worker-metrics`.

---

## 14. Error handling and reliability

One closed `AppError` enum (`bliss-error`), each variant a fixed machine-readable `code` and status; never raw internal text to a client (closes BW2-04).

| Category | Example | Status | Retryable |
|---|---|---|---|
| Domain | owner transfer already in progress | 409/422 per route (preserved) | no |
| Validation | malformed body | 400 | no |
| Authentication | missing/invalid/expired JWT | 401 | no |
| Authorization | insufficient role / stale authz-version | 403 | no |
| Database | constraint violation / connection failure | 500 (constraint may map to 409/422 per route) | connection: yes with backoff; constraint: no |
| External provider | Razorpay/OAuth timeout or rejection | 502/504 | timeouts yes, bounded; rejections no |
| Timeout | budget exceeded | 504 | depends on idempotency |
| Retryable | transient Redis/Kafka unavailability | 503 | yes |
| Non-retryable | malformed ciphertext, crypto-shredded key | 500, fails closed, never partial data | no |
| Rate limit | over limit | 429 | yes after `Retry-After` |
| Internal | unclassified | 500, full detail logged server side only | no |

For every route at contract depth the Rust error body must match the existing shape exactly, or the difference is deliberate and recorded in that route's gate record (the one dimension where the target is deliberately better than either language).

- **Timeouts and retries:** every outbound call carries an explicit timeout (house default from the Go crypto client's 5 s Vault timeout; otherwise an explicit per-call decision, not one global value). **No retries on non-idempotent financial or database operations** (billing purchase/webhook/reconciliation: "a subtle Rust-port bug causes financial harm, not a crash"). Retries only for operations proven idempotent (idempotency key, `consumed_events` check, or naturally idempotent like doc-converter conversion).
- **Circuit breaking:** no new system-wide mechanism; the existing bulkhead pattern (small bounded pools against slow dependencies such as Vault) suffices unless a specific failure mode is found.
- **Graceful shutdown:** stop accepting, drain in-flight work to a bounded timeout, exit; ws-gateway closes every live WebSocket cleanly.
- **Background jobs:** pollers and consumer tasks respond to the shared shutdown signal and finish the current message/batch first (no half-written outbox row); recovery resumes from the `consumed_events`/idempotency state as today; every consumer handler is safe to re-run (at-least-once), enforced by the idempotency check in the same transaction as the effect.
- Deliberately no added retries, breakers or resilience layers on paths that do not need them today.

---

## 15. Build, toolchain and CI

- All cargo commands run in the pinned toolchain image via `rust-services/tools/dev/cargo.sh` (image built from `rust-services/docker/toolchain.Dockerfile`, tag `bliss-rust-toolchain:1.100.0`; resource-capped so it cannot starve co-located services). **Do not build on the production host**: a parallel Rust build load powered that VM off before; one agent/build at a time (see rust-services/README.md).
- Gates the workspace follows: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo deny check`, `cargo audit` (`tools/dev/audit.sh`), `cargo test --workspace --locked`; `unsafe` forbidden workspace-wide. CI workflow: `.github/workflows/rust-services.yml` (modified in the working tree; GitHub runs had not been executed at the time of the MIGRATION_STATUS snapshot).
- Behavioral equivalence is **proven, not assumed**: each service ships a parity corpus run against the legacy and Rust services through `golden-capture` / `response-diff` / `parity-runner`; every relaxation of "byte-identical" is a named rule with a mandatory written reason. Parity runs only against isolated stacks, never a production URL with a mutating scenario.
- Release profile: thin LTO, `codegen-units = 4`, stripped symbols. Argon2/blake2 are optimized even in dev/test profiles so interop vectors run in milliseconds.

---

## 16. Design readiness verdict (2026-11-26)

**ARCHITECTURE CONDITIONALLY READY.** Design: READY. Rust workspace implementation: CONDITIONALLY READY (validate the RLS pattern and crypto interop vectors before `bliss-db`/`bliss-crypto` implementation; bounded, cheap). First service: READY for doc-converter and sticky-relay; not ready for billing/notification/email (D-01/D-02) or auth-svc (contract tests first). Full backend migration: NOT READY, by design (risk-ordered 13-service sequence). No owner decision was resolved by the design.

---

## 17. Architecture decision records

Status vocabulary: **Accepted** (decided and not dependent on an owner decision), **Proposed**, **Deferred** (awaiting an owner decision), **Rejected**. The design document marked every ADR PROPOSED (a PROPOSED status did not authorize writing the Rust code); the "Implementation" column records what exists in code at 2026-12-04, which does not change an ADR's status by itself.

| ADR | Decision | Status | Implementation (2026-12-04) | Key rationale and consequences |
|---|---|---|---|---|
| ADR-01 | Independent Rust services per existing boundary, shared library crates | Proposed | Followed: separate binaries/Dockerfiles in `rust-services/` | matches verified topology; more deployables than a monolith, which is today's operating model; reversal cost low |
| ADR-02 | Tokio | Proposed | Followed | ecosystem breadth; reversal cost high once services exist |
| ADR-03 | Axum | Proposed | Followed in 9 services; hyper in 2 | `tower` fit, native WS, avoids a second framework; reversal medium (per service) |
| ADR-04 | SQLx; `SET LOCAL`-first transaction pattern | Proposed | SQLx 0.8; `bliss-db` `Tx` with `set_config(..., true)` as first statement | **security impact HIGH**; Diesel/SeaORM rejected; review by whoever owns DB-access security before the first RLS service ports |
| ADR-05 | fred as Redis client | Proposed | **Diverged:** `redis` crate 1.8 | key/channel string compatibility is a contract independent of client library |
| ADR-06 | rust-rdkafka | Proposed in design; **Implemented** in `bliss-kafka` (D-10 resolved) | `rdkafka` 0.38 | C-library dependency accepted for rebalance correctness; sticky-relay real-broker parity must be re-run; reversal medium |
| ADR-07 | Axum-native WebSocket for ws-gateway | Proposed | Axum `ws` feature | the risk is invariant porting, tracked separately |
| ADR-08 | Canonical authentication architecture (close divergences, replicate neither) | Proposed; **audience sub-decision Deferred (owner)** | `bliss-auth` (ring-based) | closes BW2-04, BW2-05, `iat`/`roles` divergences; compatibility: tightening applies going forward only |
| ADR-09 | Reproduce the confirmed-compatible envelope format with `aes-gcm` + `argon2` | Proposed | `bliss-crypto`; KMS provider refused at startup | third-language interop test against the same vectors |
| ADR-10 | Shared workspace, one crate per cross-cutting concern | Proposed | `rust-services/crates/` (14 crates; see 3.2) | closes BW-05; god-crate risk mitigated by the no-cycles rule |
| ADR-11 | Triggers and RLS stay in Postgres, unconditionally | Proposed (the brief's own non-negotiable instruction) | followed | highest-security-impact ADR; reversal cost very high |
| ADR-12 | API compatibility-first, verified against `packages/shared` | Proposed | per-service parity corpora | no frontend rewrite; contract closure is a per-route gate item |
| ADR-13 | Bidirectional mixed-fleet event compatibility per topic; no schema registry | Proposed | bliss-kafka partitioner/consumer parity (10.6) | registry rejected as unjustified infrastructure for 11 topics |
| ADR-14 | Realtime backpressure: port the 64-slot shed-and-replay design exactly | Proposed | ws-gateway in progress (MIGRATION_STATUS) | the ADR most likely to be silently violated by "improving" the buffer; review checkpoint for RA-05 |
| ADR-15 | Strangler, service-by-service, mixed fleet, no big-bang; shadow comparison only for auth-svc and billing-svc | Proposed | see mixed-fleet document | shadow roughly doubles infrastructure cost, so not the default |
| ADR-16 | graph-gw retained as Node/TS in this wave | Proposed; retained by current owner posture (no separately signed owner record exists in the repository) | no Rust graph-gw | stateless read-composition BFF gains nothing measurable from Rust; not permanent |
| ADR-17 | region-bridge: migrate or retire | **Deferred** (owner) | none | zero production risk either way |
| ADR-18 | billing-svc tenant isolation: D-01 is a precondition, not silently ported either direction | **Deferred** (owner, D-01) | none | accepting it would mean choosing A/B/C on the owner's behalf |

Not marked Accepted anywhere: ADR-08's audience sub-decision, ADR-17, ADR-18. Rejected design alternatives (no ADR number): modular monolith, Actix, Diesel/SeaORM, async-std/smol, kafka-rust, rskafka as the final client, a schema registry, a service mesh/internal gateway, a new job-queue system, protobuf/binary protocols, a Rust-specific migration tool as house convention, Rust replacement of LibreOffice, big-bang cutover.

---

## 18. Implemented versus still only a design (2026-12-04)

Checked cheaply (directory listing, `Cargo.toml` files, selected source reads; **nothing compiled or run**). Evidence levels, test counts and parity results are in MIGRATION_STATUS and are not restated.

| Design element | State |
|---|---|
| Cargo workspace, edition 2024, pinned toolchain, lint policy, `deny.toml`, `rust-toolchain.toml` | Implemented (as `rust-services/`, not `rust/`) |
| 12 service crates (doc-converter, sticky-relay, sticky-svc, task-svc, integrations-svc, ws-gateway, telemetry-svc, auth-svc, billing-svc, email-worker, notification-svc, messaging-svc) | Present as workspace members; per-service completeness and cutover status: MIGRATION_STATUS (deployment is not claimed here) |
| `bliss-auth`, `bliss-authz`, `bliss-internal-auth`, `bliss-db`, `bliss-redis`, `bliss-kafka`, `bliss-outbox`, `bliss-crypto`, `bliss-error`, `bliss-config`, `bliss-observability` | Implemented (11 of the design's 15) |
| `bliss-kafka-auth` | Folded into `bliss-kafka/src/security.rs` |
| `bliss-audit`, `bliss-contracts`, `bliss-test-support`, shared `bliss-ratelimit` | **Not implemented** (design only; telemetry-svc has a local limiter) |
| Unplanned additions | `bliss-http-metrics`, `bliss-worker-metrics`, `bliss-outbox-worker` |
| RLS first-statement transaction pattern | Implemented in `bliss-db` `Tx` (bound `set_config`); **bypass scope exists behind `system-scope`** (diverges from design) |
| rust-rdkafka client | Implemented (D-10 resolved); real-broker rerun, rebalance, TLS still to prove |
| Kafka partitioner parity (kafka-go Hash, Murmur2) | Implemented in `bliss-kafka` (not in original design text) |
| Redis: `fred` | **Not used**; `redis` crate used instead |
| JWT: `jsonwebtoken`/`josekit` | **Not used**; `ring`-based verification in `bliss-auth` |
| KMS (Vault Transit) KEK provider in Rust services | Refused at startup (dev KEK only); D-03 |
| Cross-language JWT fixture suite | Design: proposed, not built; Rust-side parity evidence per MIGRATION_STATUS |
| Crypto interop (Python/Go/Rust dynamic execution) | Rust vs deployed Python: see MIGRATION_STATUS; the Python-and-Go suites' own execution (RA-03) not confirmed by these sources |
| Audit chain (`bliss-audit`) | Not implemented as a crate; auth-svc audit write/verify status not verified here |
| Routed-mode validation (11.3) | Not executed |
| Observability stack in production | Not asserted (design: not running by deploy design) |
| ws-gateway invariants | In progress; see `ws-gateway-migration.md` content merged into SERVICE_MIGRATIONS |
| Owner decisions D-01..D-04, region-bridge, `aud` | See section 19 and OWNER_DECISIONS_REGISTER |

---

## 19. Open decisions and blockers

Architecture design proceeded on every item; none blocked it. Items block implementation per service as stated.

| ID | Question | Status | Blocks |
|---|---|---|---|
| D-01 | billing-svc has neither rate limiting nor DB-enforced tenant isolation (VERIFIED absence; two independent greps zero matches, Phase 4 BW4-01, Phase 5 s7b; intent unknown). Choose option A, B or C (8.2) | Open (owner: whoever owns billing security/compliance). First step is a direct conversation, "confirm this is intentional", not more code reading | billing-svc Rust port and gate closure (RA-01). Do not silently port or silently fix |
| D-02 | notification-svc and email-worker have no DB-enforced tenant isolation (lower urgency, no payment data). OWNER_DECISIONS_REGISTER splits it into D-02a (email tables global vs tenant-scoped) and D-02b (notification cross-org visibility / `device_tokens` reassignment) | Open | notification-svc and email-worker cutovers need an answer or explicit sign-off |
| D-03 | Which KEK backend production uses (`DATA_KEK_PROVIDER`, `VAULT_ADDR`): unknown by design (needs production config) | Open (a config question, not code) | nothing in design; Rust must build and test the Vault client either way; only an environment's deployment needs the answer. Rust currently refuses KMS at startup |
| D-04 | Has `scripts/provision-audit-roles.sql` been run (needs a read-only `\dp audit_log`)? | Open | nothing; `bliss-audit` calls `audit_append()` identically either way; confirm before auth-svc's gate closes |
| D-05 to D-09 | authz fail-fast window default; `av` integral float; rate-limit bucket compatibility with slowapi (D-06: effective limit doubles during a mixed rollout); chrono advisory; BSL-1.0 licence | per OWNER_DECISIONS_REGISTER | see that register |
| D-10 | Kafka client ADR deviation | **Resolved** (rdkafka; section 10.7) | rebalance/real-broker/TLS proof remains |
| region-bridge | migrate or retire | Open (ADR-17 Deferred); `service_migration_sequence.csv` row 14 cannot be completed; MIGRATION_STATUS lists it NOT_STARTED / owner decision | its own row only |
| JWT `aud` | explicitly decide: unchecked or required | Open (owner: JWT/session security model) | `bliss-auth` final verification of that one field |

Carried-forward verification items:

| Item | Impact |
|---|---|
| Go/Python crypto byte compatibility, executed | Static proof only; cheap to close (`pytest services/shared/crypto/tests/test_crypto_interop_vectors.py`, `go test ./services/messaging-svc/internal/crypto/...` where both toolchains exist) |
| Electron cross-process token-refresh race (BW2-03/BW3-03) | Blocks messaging-svc's gate closure, not its code-writing; backend change deferred until root-caused |
| Go JWKS unknown-`kid` behavior (BW2-05) | Not blocking: Rust ports Python's confirmed-stronger design |
| GraphQL operations never enumerated | Bounded single file-pair effort (`schema.ts`/`resolvers.ts`); do it at the first gate depending on graph-gw |
| WebSocket frame types not exhaustively enumerated | Blocks ws-gateway gate item 1 at full depth |
| About 315 of 325 routes lack full contract depth; frontend call-site mapping incomplete; internal API contracts at COMPONENT-ONLY | Per-service gate items |
| Constraint-level detail for 8 of 9 databases not sampled | Per-service gate item 3 |

---

## 20. Risk register summary

The full register is `rust_architecture_risk_register.csv` (15 entries; its `owning_document` column cites the pre-consolidation file names, whose content now lives in this README and in the mixed-fleet document).

| ID | Risk | Severity | Confidence |
|---|---|---|---|
| RA-01 | billing-svc has neither RLS nor rate limiting (D-01); compounded financial-correctness and tenant-isolation risk | High | VERIFIED |
| RA-02 | WebSocket routed mode has zero test coverage in any language; must not activate before the 11.3 plan | High | VERIFIED (absence by grep) |
| RA-03 | Crypto cross-language byte compatibility proven statically, never executed (no toolchain at design time) | Medium | SOURCE-VERIFIED static / not executed |
| RA-04 | auth-svc blast radius; sequenced last, contract tests first | High | VERIFIED |
| RA-05 | ws-gateway 64-slot buffer and shed-and-replay are incident-derived and easy to retune away | High | VERIFIED |
| RA-06 | Electron refresh race unreproduced; leading hypothesis implicates messaging-svc auth path | Medium-high | INFERRED |
| RA-07 | About 315 routes lack contract depth; GraphQL ops and WS frames not fully enumerated | Medium, bounded | VERIFIED gap size |
| RA-08 | Duplicated Python/Go security packages, parity unverified for 3 of 4 pairs | Medium | VERIFIED / UNKNOWN |
| RA-09 | Production observability stack not running; `pg_stat_statements` not installed (operational, not Rust-specific) | High | VERIFIED |
| RA-10 | All Phase 1-3 runtime numbers describe a near-zero-traffic sandbox; no production capacity target derived | High (interpretive) | VERIFIED |
| RA-11 | RLS per-request context depends entirely on `bliss-db`; one bug could disable isolation for 6 of 9 databases; the most heavily reviewed and tested crate; RLS integration tests are non-negotiable at every affected gate | High | DESIGN-DECISION |
| RA-12 | Application-level tenant scoping in billing/notification/email never verified by reading every query path (mandatory if D-01/D-02 resolve to option A) | Medium | VERIFIED (absence of verification) |
| RA-13 | task-svc to messaging-svc `task_discussions` bridging protocol (HTTP vs Kafka) never confirmed | Low-medium | OPEN |
| RA-14 | messaging-svc's internal Go crypto package was missed by 5 phases; similar hidden implementations may exist | Low (process) | SOURCE-VERIFIED |
| RA-15 | No Rust or Go toolchain in the analysis environment; blocks dynamic verification there | Low | VERIFIED |

The two highest-severity, highest-confidence entries are RA-01 and RA-02/RA-05. Note on the CSV: its `owning_document`, `service_migration_sequence.csv` prerequisite cells and `service_catalog_and_disposition.csv` rationale cells carry anchors such as `README.md#merged-record-...` and `kafka_event_architecture.md#...`; those anchors referred to the pre-consolidation layout and no longer resolve (the CSVs were intentionally left untouched).

---

## Known limitations of this document

- It is a design record written before the implementation; section 18 and the "actual" columns record divergences observed in the code on 2026-12-04, but the audit-derived facts (route counts, table counts, topic traffic, decisions about the sandbox) were not re-checked and some have been superseded by later work tracked elsewhere.
- Evidence levels for implemented components, deployment state and per-service completeness live in MIGRATION_STATUS; they may be newer than this file.
- The Rust code was not compiled or run in producing this consolidation.

## Related documentation

- [mixed_fleet_and_rollback_strategy.md](mixed_fleet_and_rollback_strategy.md): mixed-fleet rules, rollback, gates, acceptance criteria, API/frontend compatibility, test layers, performance targets.
- [MIGRATION_STATUS.md](../../migration/rust/MIGRATION_STATUS.md), [SERVICE_MIGRATIONS.md](../../migration/rust/SERVICE_MIGRATIONS.md), [OWNER_DECISIONS_REGISTER.md](../../migration/rust/OWNER_DECISIONS_REGISTER.md).
- [rust-services/README.md](../../../rust-services/README.md): workspace layout, build rules, per-service commands.
- [SERVICE_ARCHITECTURE.md](../SERVICE_ARCHITECTURE.md), [AUTHENTICATION_AND_SESSION_MANAGEMENT.md](../AUTHENTICATION_AND_SESSION_MANAGEMENT.md), [WEBSOCKET_ARCHITECTURE.md](../WEBSOCKET_ARCHITECTURE.md), [REDIS_AND_SCALABILITY.md](../REDIS_AND_SCALABILITY.md), [OUTBOX_AND_EVENT_PUBLISHING.md](../OUTBOX_AND_EVENT_PUBLISHING.md): current (legacy) architecture.
- CSV/diagram artifacts in this directory: `service_catalog_and_disposition.csv`, `service_dependency_matrix.csv`, `service_migration_sequence.csv`, `rust_architecture_risk_register.csv`, `target_system_architecture.mmd`.
- Merged into this document from: the original README and its merged "Final Architecture Readiness Report" and "Open Decisions and Blockers"; `target_architecture` (with Current-State Architecture, Architecture Decision Records, Rust Service Architecture, Service Boundary Design, Cargo Workspace Design, Rust Technology Stack); `authentication_and_authorization_architecture` (with Cryptography and Key Management, Audit Integrity); `database_architecture` (with Database Migration Strategy, PostgreSQL Trigger Preservation, RLS and Tenant Isolation, Outbox and Background Jobs); `kafka_event_architecture` (with Redis Architecture, WebSocket and Realtime, Internal Service Communication). Dropped as noise: per-file SHA tables, consolidation banners, the readiness report's repeated executive summary, consistency checklist and read-only compliance checklist, and duplicated cross-references.

## Last verified

2026-12-04: consolidated from 6 source documents (plus the unmodified CSV/diagram artifacts, read for consistency); the design content was **not** re-verified against a live system. Cheaply re-checked in the tree (directory listings and file reads only, nothing built or run): `rust-services/Cargo.toml` and crate list, `bliss-kafka` and `bliss-db` sources and `Cargo.toml` dependency lists (rdkafka, `redis`, `ring`, axum usage), `Scope::System` / `system-scope` feature use, existence of `scripts/check-migrations*.mjs` and `scripts/provision-audit-roles*.sql`, and the D-10 entry in OWNER_DECISIONS_REGISTER and MIGRATION_STATUS.
