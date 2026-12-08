# Mixed-Fleet Operation and Rollback Strategy

## Purpose

Operational rules for running BlissWork's backend as a **mixed fleet** (Python, Go, newly ported Rust, and the retained Node/TS graph-gw) while services are replaced one at a time: migration strategy, cutover order and per-service blueprints, the 12-item migration gate, rollback and shadow comparison, API/frontend/event/database compatibility rules, test layers and acceptance criteria, and provisional performance targets. The design rationale (principles, crates, auth, database, Kafka, ADRs, open decisions) is in [README.md](README.md); this file does not repeat it. Per-service progress is in [MIGRATION_STATUS.md](../../migration/rust/MIGRATION_STATUS.md) and is not duplicated here.

## Scope

Application-contract level only. Production traffic-splitting percentages, Caddy/edge configuration and canary durations were explicitly out of the design phase's scope (production infrastructure) and are **not specified** here. Nothing in this document says any service is deployed. Evidence tags (AUDIT-VERIFIED, SOURCE-VERIFIED, DESIGN-DECISION, OWNER-DECISION, ASSUMPTION, OPEN) are defined in README.md. Operational status of items below marked "PROPOSED" is design-time status; whether Rust-side tests now exist is in MIGRATION_STATUS.

Related CSVs in this directory (unchanged): `service_migration_sequence.csv` (order, risk, dependencies, prerequisites, exit criteria per service), `service_catalog_and_disposition.csv`, `service_dependency_matrix.csv`, `rust_architecture_risk_register.csv`.

---

## 1. Mixed-fleet rules

**Mixed fleet is the default state, not an exception.** For the whole migration the production fleet contains existing Python services, existing Go services, newly ported Rust services and the retained Node/TS graph-gw. **No step assumes a homogeneous fleet before the last service cuts over.** No big-bang cutover anywhere (rejected outright).

| Rule | Detail |
|---|---|
| Same frontend, same base URLs | `packages/shared`'s `ApiClient`/`WsClient`/GraphQL client already configure **per-service base URLs** (`ApiConfig`'s per-platform optional-base design, Phase 1 s11). A Rust cutover changes only which process answers at the existing base URL; the frontend was never aware of the serving language, so no frontend change is needed. |
| Same deploy entry | The Rust binary replaces its predecessor's container at the same `DEPLOY_CORE_SERVICES` / `DEPLOY_CORE_HEALTH_SERVICES` entry (existing allowlist model, Phase 2 s13). The edge (Caddy) routes to the same service name; only what is behind it changes. |
| No new routing layer | No gateway or router is introduced to manage the mix; it is a property of the existing per-service, per-base-URL design. |
| Database: self-contained question | No service's database is shared with another (AUDIT-VERIFIED). A cutover is only: does the Rust implementation read/write **its own** database identically to its predecessor? Never "does it match some other service's expectations". |
| Schema changes: expand and contract | During the window, only additive (expand) changes; no rename/drop of anything the old implementation reads. Contract migrations (drop/rename) wait until full cutover and removal of the old deploy, which also keeps rollback open. RLS enablement for billing/notification/email (D-01/D-02 option B) must be sequenced with the Rust cutover of that service, never run alone against the live legacy version (it would see zero rows under `FORCE ROW LEVEL SECURITY`). |
| Events: three windows per topic | For a topic whose producer and consumer cut over at different times (e.g. messaging-svc produces `messaging.events.v1` at sequence position 9, ws-gateway consumes at position 11), test **all three** combinations: (1) legacy producer to still-Go consumer, (2) Rust producer to still-Go consumer, (3) both Rust. The bidirectional mixed-fleet test is a per-topic gate item before that topic's producer or consumer side ports. |
| Events: group and partitioning | Reuse the existing consumer-group name so a rollback resumes from the same committed offsets. A Rust producer must reproduce the key-to-partition mapping of the service it replaces (kafka-go `Hash`/FNV-1a for Go services; aiokafka Murmur2 for Python services; implemented in `bliss-kafka`, see README 10.6) because per-key ordering is part of the contract during a mixed rollout or rollback. Consumers must tolerate unknown fields. |
| Redis: identical keys | `authz:v:*`, `authz:ready`, `authz:changed`, `orgsusp:*`, `orgsusp:changed`, `presence:u:*`, `presence:o:*`, `outbox:user:*`, `node:*` keep identical literal strings (README 9.1): a Rust auth-svc and a Go messaging-svc share one Redis. Rollback is therefore transparent to Redis state. |
| JWT: tightening only | Rust verifiers apply the canonical contract (README 7.1). It only tightens verification of tokens already minted in the right shape, so no currently valid token becomes invalid and no coordinated flag day is needed. |
| Rate limits during the mix | slowapi's buckets are a library internal; a Rust limiter does not share buckets with still-running Python replicas, so the effective limit **doubles during a mixed rollout** (owner decision D-06 in OWNER_DECISIONS_REGISTER). |
| One service at a time per database connection | Cutover granularity is the service, not the route (the database connection and its RLS-session discipline are the natural boundary); splitting a service mid-way would put two processes in one RLS-session-variable regime. Exception: messaging-svc's staged internal rollout (section 3.2). |

### 1.1 Implemented switch mechanism (from `rust-services/README.md`)

Each Rust service carries a compose overlay (for example `rust-services/doc-converter/deploy/docker-compose.rust.yml`) that changes only that service and its healthcheck; **rollback is the same command without the overlay**. Whether a per-service Rust/legacy fallback is wired into `make prod-deploy`, and what is deployed, is tracked in MIGRATION_STATUS and the deploy documentation, not here. The source documents describe no separate feature-flag system for the cutover; the switch is the deploy configuration plus the retained legacy image.

---

## 2. Migration strategy selection (ADR-15)

| Approach | Evaluation | Used for |
|---|---|---|
| **Strangler pattern (primary)** | Service-by-service replacement behind an unchanged edge; the old implementation remains available until the new one is proven | every service |
| Service-by-service replacement | strangler at service granularity (see rule above) | all services (auth-svc may add shadow comparison) |
| Shadow comparison | Rust runs alongside the existing implementation, comparing outputs without serving; roughly doubles infrastructure cost during migration | **auth-svc and billing-svc only** (blast radius; financial sensitivity); not the default |
| Traffic splitting at the routing boundary | via the existing Caddy edge where it already supports it (not investigated; out of scope); not a new routing layer | where the edge allows |
| Mixed-fleet operation | Rust and Python/Go coexist over the same Kafka/HTTP/Redis contracts | the default state throughout |
| Big-bang cutover | rejected outright | nowhere |

---

## 3. Cutover order and per-service blueprints

### 3.1 Sequence (`service_migration_sequence.csv` holds prerequisites and exit criteria per row)

| # | Service | Risk | Key prerequisite |
|---|---|---|---|
| 1 | doc-converter | Low | confirm sandbox isolation (no other service's secrets reachable) |
| 2 | sticky-relay | Low | internal API contract to sticky-svc opened to request/response depth |
| 3 | email-worker | Low | D-02 resolved or explicit sign-off preserving the absence of tenant isolation |
| 4 | sticky-svc | Low | `bliss-db`'s org-context pattern validated end to end here first |
| 5 | notification-svc | Low-medium | D-02 resolved or sign-off |
| 6 | telemetry-svc | Low-medium | partition-aware query strategy decided (reproduce partitioning) |
| 7 | integrations-svc | Medium-high | each OAuth provider audited individually; SET NULL-on-delete FK behavior preserved |
| 8 | task-svc | Medium | `task_discussions` protocol with messaging-svc confirmed (RA-13) |
| 9 | messaging-svc | High (cost: 36-40 tables, 114 routes, LiveKit) | BW2-03 root-caused or explicitly deprioritized |
| 10 | billing-svc | High (financial + D-01) | D-01 resolved (option A/B/C) with recorded sign-off |
| 11 | ws-gateway (+ delivery-svc broadcast mode only) | High (invariants) | 46-file Go test suite translated alongside the code |
| 12 | ws-gateway routed mode (delivery-svc activation) | not rated (no existing coverage) | broadcast-mode Rust port (#11) complete first; validation plan (README 11.3) |
| 13 | auth-svc | High (blast radius) | contract tests capturing JWKS/authz-version/session-revocation behavior written first |
| 14 (parallel) | region-bridge | Zero (not deployed) | owner decision (migrate or retire) |
| not in wave | graph-gw | Low | retained Node/TS (section 6.3) |

auth-svc is last because of **blast radius** (every other service trusts its JWKS/authz-version signal), not technical difficulty. Per-service completion state: MIGRATION_STATUS.

### 3.2 Blueprints (beyond the CSV)

| Wave | Blueprint |
|---|---|
| doc-converter, sticky-relay, email-worker (early) | Small surface, low blast radius. Build the shared platform crates (`bliss-kafka`, `bliss-outbox`, `bliss-config`, `bliss-observability`) against these first: cheapest place to find crate-design mistakes before a complex service depends on them. email-worker's D-02 does not block the port, only whether the port preserves or closes the isolation gap. |
| sticky-svc, notification-svc, telemetry-svc (early-medium) | sticky-svc is the first service to exercise `bliss-db`'s RLS-transaction pattern for real, deliberately chosen as the lowest-stakes RLS service. **Do not skip this validation by porting a higher-stakes RLS service first.** |
| integrations-svc, task-svc (medium) | integrations-svc: port and verify each provider's OAuth flow independently (still one deployable cutover). task-svc: resolve the `task_discussions` protocol confirmation (HTTP vs Kafka) before it starts, even though messaging-svc ports later; this is a confirmation prerequisite, not a sequencing dependency. |
| messaging-svc (high cost) | Decompose by module (chat/calls/mail/maps) within one crate, each module brought to contract depth and ported independently, then integrated. The "one cutover" is a staged internal rollout: the crate is deployable before all four modules are complete, with the old Go service still serving not-yet-ported modules' routes behind the same edge (routing by path prefix is a routing detail to resolve at implementation time). Crypto interop is already proven statically, which de-risks encrypted columns. |
| billing-svc (financial) | Use the `billing-staging` profile of `docker-compose.yml` (formerly `docker-compose.billing-staging.yml`) as-is (isolated Razorpay test-mode stack with its own Postgres, no Kafka, no shared network; AUDIT-VERIFIED Phase 1 s1) with real Razorpay **test-mode** credentials before any shadow comparison against production traffic. D-01 must be resolved or explicitly signed off before the gate closes. |
| ws-gateway (highest invariant risk) | "Port the code" and "prove the invariants" are two sequential milestones in the same slot: translate the 46-file Go suite alongside the code and do not call the port complete until the invariant checklist (README 11.1) is individually verified, not "it compiles and a manual smoke test connects". |
| auth-svc (last) | Contract tests first (executable capture of current JWKS/authz-version/session-revocation behavior before the first Rust line; Phase 1 s17/s20 step 9). Shadow comparison for at least token minting and audit write, where a race in the read-order contract (README 7.6) could hide under normal testing. |
| region-bridge | No blueprint until the owner decides. If migrate: low-risk early-wave. If retire: remove from the catalog, no Rust equivalent. |

---

## 4. Service migration gate (12 items; no service may be replaced until all are satisfied)

Reusable checklist; each service's migration produces its own filled-in instance. "Gate passed" means all 12 items plus service-specific additions have a recorded, **evidenced** answer: not when the Rust code compiles, not when a manual smoke test succeeds, not on a deadline. It is the enforcement mechanism behind ADR-11 and ADR-14.

| # | Item | Evidentiary bar | Specified in |
|---|---|---|---|
| 1 | API contracts documented | every route at full contract depth (request/response schema, auth dependency verified by reading the handler, middleware chain, DB/Redis/Kafka operations), not location-level | section 6.1 |
| 2 | Frontend consumers identified | every `packages/shared` call site hitting this service's routes identified | section 6.2 |
| 3 | Database behavior documented | table ownership, FK/cascade, CHECK-constraint enums, partitioning confirmed via `pg_get_constraintdef`/`information_schema`, not migration-file reading alone | README 2.2, 8.3 |
| 4 | RLS and trigger behavior preserved | RLS services: a fail-closed test (no `org_id` context gives zero rows) **and** a cross-org isolation test (org A cannot read org B's rows) pass against the Rust implementation. Trigger-protected tables: each invariant individually violated in a non-production DB and confirmed rejected regardless of which language issued the SQL. Also verify the service's DB role is non-superuser/non-owner, and review any use of the system (bypass) scope. | README 8.2, 8.3 |
| 5 | Redis contracts known | every key/channel read or written identified with exact string, type and TTL, cross-checked against the must-stay-identical list | README 9 |
| 6 | Kafka contracts known | every topic produced/consumed identified; undocumented event schemas documented **as part of this gate**, not deferred | README 10.2 |
| 7 | Authentication and authorization verified | JWT verification matches the canonical contract; per-service opt-ins (e.g. `AllowAdminsWhenOrgSuspended`) explicitly documented, not silently dropped or added | README 7.1, 7.4 |
| 8 | Encryption verified (if applicable) | for the 5 `org_keys` services: `bliss-crypto` proven against the shared interop-vector fixtures (**executed**, not merely read) for this service's data | README 7.5 |
| 9 | Business workflows traced | every workflow the service primarily owns (per `docs/audits/phase5/business_workflow_traceability.csv`) traced at least to PARTIAL if it was COMPONENT-ONLY: a port must not ship with less workflow understanding than the audits achieved | audit CSV |
| 10 | Existing tests and regression criteria identified | the service's existing Python/Go tests translated to exercise the same scenarios against Rust; not rewritten with different coverage, not skipped because the framework changed | section 7 |
| 11 | Mixed-fleet compatibility demonstrated | proven to interoperate with every still-Python/Go service it depends on or is depended on by, for as long as it runs in a mixed fleet | section 1 |
| 12 | Rollback strategy documented | a specific, named rollback path (revert deploy, re-point edge, restore old consumer group) **exercised at least once in a non-production environment** | section 5 |

Service-specific additions are the general items made concrete, not optional extras (billing: D-01 resolution; auth-svc: pre-written contract-test suite; ws-gateway: full invariant walkthrough). Where a service's routes are disproportionately mobile- or web-specific (none identified, OPEN), the unmapped `apps/web`/`apps/mobile`/`packages/app`/`packages/ui` call sites become a gate item for that service.

---

## 5. Rollback and shadow comparison

### 5.1 Rollback procedure (every service in the sequence)

1. **Before cutover:** the old (Python/Go) image and deploy configuration remain available and undeleted. `DEPLOY_CORE_SERVICES`/`DEPLOY_CORE_HEALTH_SERVICES` are updated to the Rust image but the old image stays in the registry.
2. **Trigger:** a failed health check, an elevated error rate, or a manually observed regression during the shadow/canary period (auth-svc and billing-svc specifically).
3. **Action:** re-point the deploy config to the old image and redeploy with the existing deploy pipeline's own mechanism (no new rollback tool). Because schema changes are expand-and-contract, the old implementation can resume on the same schema without a destructive rollback, **as long as no "contract" migration has run**; that is deferred until after full cutover precisely to keep this path open.
4. **Kafka consumer groups:** the Rust implementation should not introduce a new group name (reuse the existing one so a rollback resumes from the same committed offsets). Confirm the old group was not deleted during the Rust run; if it was, the rollback must re-create it and accept either replay-from-earliest or a documented acceptable-loss window, decided per topic at implementation time.
5. **Redis:** no action needed for the identical key/channel contracts.

Specific named rollback path, exercised once in non-production, is gate item 12.

### 5.2 Shadow comparison (auth-svc and billing-svc)

Run the Rust implementation as a **non-serving** shadow: it receives the same requests (traffic mirroring at the edge, an infrastructure detail left unspecified) or the same database change stream, computes its own response/effect, and compares against the real serving implementation without ever returning the shadow's response to a client or committing the shadow's writes. Recommended extra step before either service goes fully live. For billing, verify against the isolated staging harness before any production-traffic shadow (section 3.2).

---

## 6. API, frontend and GraphQL compatibility

### 6.1 API compatibility (ADR-12)

**No existing frontend requires a rewrite.** Every Rust service preserves, per replaced route: methods, paths, headers, request/response shapes, status codes, error formats, authn/authz behavior, pagination/filtering/sorting conventions, file upload/download behavior, idempotency, and rate-limit semantics where present. This is tractable because all three frontends share one client implementation (`packages/shared`), so compatibility is verified against one client's expectations.

Documentation depth at design time (AUDIT-VERIFIED, `docs/audits/phase5/api_inventory_reconciled.csv`): 325 routes (201 Python, 124 Go); about 10 at full contract depth; GraphQL operations never enumerated; WebSocket message types partially named; 7 internal relationships named, 0 at full depth.

**Contract-closure requirement (DESIGN-DECISION):** no route is ported until it is individually brought to full contract depth. This is per route, per service (gate item 1), not a system-wide blocker. Recommended closure order (Phase 5 `api_contract_gaps.md`): (1) enumerate graph-gw's GraphQL schema (one bounded file-pair effort); (2) enumerate ws-gateway's complete WebSocket frame list from `internal/contract`; (3) take the highest-risk 20-30 of the remaining routes (payment, auth, org lifecycle first) to full depth as part of their service's gate, not as a standalone documentation sprint.

| Dimension | Preservation approach |
|---|---|
| Methods/paths | DTOs defined **from** the existing handler's observed behavior (read the handler, write the DTO; never the reverse) |
| Bodies | serde structs matching existing JSON field for field, including optional vs nullable vs omitted |
| Status codes | per route; `bliss-error` maps each `AppError` to the status the existing handler returns |
| Error formats | converge on the canonical closed error-code contract (the one deliberate improvement; closes BW2-04); any body-shape change is documented per route as an intentional reviewed difference, never silent |
| Authn/authz | canonical contract (README 7) |
| Pagination/filter/sort | per route exactly as observed; no new system-wide convention |
| File upload/download | messagingdb's 100 MB attachment CHECK is the authoritative ceiling; Rust enforces the identical limit at the application layer too, not only via a late DB rejection |
| Idempotency | per route; `consumed_events`/idempotency-key tables unchanged |
| Rate-limit semantics | per route; billing's absence of rate limiting is neither silently fixed nor silently carried forward (gated on D-01) |

**`packages/shared` is the test oracle** and is not modified by any service migration: contract compliance is proven by running the existing frontend tests (e.g. `WsClient.replay.test.ts`) and the existing E2E CI job (`ci.yml` `e2e`) against the Rust implementation, unmodified, before the port is complete.

### 6.2 Frontend compatibility

`packages/shared/src` is used by all three platforms: `ApiClient`/`CoreTransport` (REST, with `assertSafeRequestPath` path-traversal guard and `readBoundedJson` bounded reader), `ws-client/WsClient.ts` (reconnect-and-replay mirroring ws-gateway's server-side replay), `graphql/operations.ts` (talks to graph-gw), `activity/` (telemetry beacon wire format matching telemetry-svc `/beacon`), `policy/` (client-side validation mirrors, e.g. `stickyPin.ts`, `mailAddress.ts`). Never opened in any audit phase (OPEN): the full exported surface of `packages/shared`, `packages/app`, `packages/ui`, mobile networking (background execution, push registration, deep links).

- **API client:** before porting any route, read the corresponding `ApiClient`/`WsClient`/GraphQL call site in `packages/shared` in addition to the backend handler. Adopted as the required method (Phase 4 `frontend_backend_dependency_map.md`): one investigation of `packages/shared/src`'s call surface cross-referenced against `endpoint_contracts.csv`, rather than three per-app investigations. Every gate requires its call sites identified, though the full enumeration remains an open task.
- **WebSocket client:** `WsClient.ts` reconnect-and-replay must work **unmodified** against a Rust ws-gateway: same envelope, frame types and dedup-by-`eventId` semantics. Acceptance: run `WsClient.replay.test.ts` and any other existing frontend WS test against a Rust ws-gateway before the port is complete.
- **Optional bases per platform:** `ApiConfig` documents `stickyBase`, `integrationsBase`, `graphBase`, `billingBase` as optional per platform (absent means "feature unavailable", not error; e.g. `stickyBase` is desktop-only). No frontend change is required; a Rust service serves at its predecessor's base URL.
- **Electron dual-process architecture: "existing behavior unclear"** pending BW2-03. The two `ApiClient`s (renderer plus `ws-process.ts`, bridged by `token-bridge.ts`) single-flight same-process callers but have no confirmed visibility into a refresh triggered in the other process (leading, unreproduced explanation for BW2-03/BW3-03). No backend token/refresh contract change until root-caused: if a frontend-only race, no backend change; if it implicates a backend timing assumption (e.g. refresh-token one-time-rotation), that becomes a new specific requirement of the canonical auth contract.
- **`apps/web`, `apps/mobile`, `packages/app`, `packages/ui`:** never opened; "cannot classify what is not yet known" is stated rather than guessed. Not a blocker for every service, but a gate item where a service's routes are disproportionately mobile/web-specific.

### 6.3 GraphQL gateway disposition (ADR-16) and graph-gw

Evaluated, not assumed:

| Factor | Finding |
|---|---|
| Persistent state | none (read-only composition layer) |
| Write path | absent in a quick scan (not exhaustively confirmed against `schema.ts`) |
| Replicas | 2 in production (OBSERVED) |
| Abuse guards | `depthLimit.ts` query-depth guard and `persisted.ts` persisted-query support, both present |
| Rust ecosystem fit | `async-graphql` exists but is less mature than `graphql-yoga` for this BFF role (Phase 1 s17) |
| Tests | about 4 Vitest files (`loaders.test.ts`, `resolvers.test.ts`, `metrics.test.ts`, `upstream.resourceLimits.test.ts`) |
| Operation enumeration | never done in any of 5 phases |

**Decision: retain as Node/TS, not migrated in this wave.** A stateless read-only BFF gains none of the measurable Rust benefits that justify the rest of the migration (RLS fidelity, WebSocket invariants, crypto compatibility, financial correctness). Not permanent: revisit if a specific requirement appears (e.g. composing over a Rust service's internal gRPC surface, or standardizing on one language). The retention is the programme owner's posture ("retained by current owner posture unless a later decision changes it", per the migration master tracker); **no separately signed owner record exists in the repository**. Disposition label: RETAINED_NON_RUST_APPROVED with that honest evidence statement; nothing in the migration phase changed `services/graph-gw`.

Enumerating GraphQL operations is independent of the language decision and should happen at the first Rust service gate that depends on graph-gw composing over it (likely auth-svc or task-svc).

graph-gw calls upstream REST services by HTTP exactly as the frontends do, so each upstream moving to Rust must keep its HTTP contract byte-compatible:

| Upstream | Route graph-gw calls (`src/loaders.ts`, `src/resolvers.ts`) | Config | Rust owner entry |
|---|---|---|---|
| auth-svc | `GET /auth/users` (batched user lookup; forwarded bearer token) | `AUTH_BASE` (required in production; dev default `http://localhost:8001`) | 1 auth-svc |
| messaging-svc | `GET /api/v1/inbox/peers?...` | `MESSAGING_BASE` | 7 messaging-svc |

Also relied on: forwarded `Authorization` bearer semantics (the upstream authenticates), `X-Request-Id`/`traceparent` propagation (OpenTelemetry SDK in `src/tracing.ts`), per-upstream resource limits (`upstream.ts`, `upstream.resourceLimits.test.ts`), Prometheus metrics (`src/metrics.ts`). Response shapes, status codes and error bodies of those two endpoints are part of graph-gw's contract and must be covered by the differential tests of auth-svc and messaging-svc (listed in the cross-service contract audit).

---

## 7. Testing and acceptance

A service is **not migration-ready simply because it compiles**; this is the organizing principle.

### 7.1 Test layers

| Layer | Purpose | Tooling |
|---|---|---|
| Unit | pure logic, no I/O | `#[test]` per crate |
| Domain | business rules within one service | `#[tokio::test]` with in-memory or test-database fixtures |
| API contract | request/response shape matches the documented contract | DTOs plus snapshot-style assertion against recorded existing-implementation responses |
| Database integration | query correctness on real Postgres | `sqlx::test` (a rolled-back transaction per test) on a disposable test database, **never** the shared/sandbox/production instance |
| RLS isolation | fail-closed and cross-org isolation per RLS service | dedicated integration tests; gate item 4 |
| Trigger invariants | each owner-guard/authz-bump/audit-chain trigger still rejects what it should | tests attempting each violation (clear an owner, remove the current owner's admin role, disable the current owner's MFA) and asserting rejection |
| Redis compatibility | a Python/Go-written key is read correctly by Rust and vice versa | disposable Redis, never the production keyspace |
| Kafka compatibility | bidirectional mixed-fleet per topic | a Rust consumer joining the same group as an existing consumer handles an existing-producer message, and vice versa |
| WebSocket concurrency | the invariant checklist (README 11.1) | the 46-file Go suite's scenarios translated to Rust |
| Cryptographic interop | byte parity Python/Go/Rust | the existing `crypto_interop_vectors_test.go` / `test_crypto_interop_vectors.py` pair plus a third Rust file against identical hex constants |
| JWT/JWKS parity | identical accept/reject across all three languages | fixture set: valid; expired; `exp:0`; missing `iat`; non-array `roles`; unknown `kid`; wrong issuer |
| End-to-end workflow | e.g. session refresh and revocation (Workflow #3) identical end to end | existing `e2e` CI job extended to a Rust-containing mixed fleet |
| Performance | capacity targets (section 8) | `loadtest/` harness, reused and extended |
| Fault injection | node failure, Kafka rebalance, Redis unavailability fail closed/recover | new tests, required for ws-gateway routed mode and `bliss-crypto`'s `ErrUnavailable` classification |
| Frontend compatibility | `packages/shared`'s existing tests pass unmodified against Rust | existing frontend tooling pointed at the Rust service |

### 7.2 Cross-language parity fixtures

| Parity pair | Status at design time | Action |
|---|---|---|
| Python/Go <-> Rust JWT | proposed, not built | build before any Rust JWT verifier is written |
| Python/Go <-> Rust encryption | fixtures already exist (the interop pair); none executed at design time (no toolchain) | add a third Rust file against identical constants; execute all three |
| Existing <-> Rust API contracts | per route as each reaches contract depth | ongoing, per gate |
| Existing <-> Rust Kafka events | per topic as schemas are documented | ongoing, per gate |
| Existing <-> Rust WebSocket clients | `WsClient.replay.test.ts` and other frontend WS tests | run against the Rust ws-gateway before the port is complete |
| Existing <-> Rust Redis contracts | disposable-instance read/write test for every must-stay-identical key family | per affected service gate |

Rust-side parity evidence actually collected is in MIGRATION_STATUS.

### 7.3 Acceptance criteria (extends `docs/audits/phase5/rust_acceptance_criteria.csv`; each must be measurable, "all tests pass" is rejected)

| # | Criterion | Verification | Status (design time) |
|---|---|---|---|
| 1 | auth-svc: a JWT issued by Rust verifies identically under the existing Python/Go verifiers | fixture cross-verification | PROPOSED |
| 2 | auth-svc: `authz_version` read strictly before roles at mint time | concurrency-ordering test forcing a role change mid-mint | PROPOSED |
| 3 | auth-svc: new `audit_log` rows chain-verify against existing history | write one Rust row after the last Python row; run existing verification | PROPOSED |
| 4 | auth-svc: owner-invariant triggers enforced under a non-superuser Rust role | attempt each violation in a non-production DB | PROPOSED |
| 5 | the 6 RLS services: RLS continues to apply | fail-closed plus cross-org integration tests | PROPOSED |
| 6 | messaging-svc: `call_participant_stints` ledger populates for every Rust write path | join/rejoin/leave/host-end-for-all integration test | PROPOSED |
| 7 | messaging-svc: outbox-to-Kafka latency does not regress past pre-trigger p95 (425 ms) | load test p50/p95/max | PROPOSED |
| 8 | billing-svc: D-01 explicitly resolved before the port | owner sign-off document exists | PROPOSED, blocked on OWNER-DECISION |
| 9 | all services: endpoint contract parity at full depth | side-by-side request/response comparison | PROPOSED, ongoing |
| 10 | ws-gateway: broadcast-mode scaling matches or exceeds the pprof baselines (0/500/1500/2400 connections) | re-run `loadtest/k6/websockets.js` unmodified | PROPOSED |
| 11 | ws-gateway routed mode: **no criterion exists yet** | routed-mode tests must be designed first | NOT APPLICABLE YET |
| 12 (new) | crypto byte compatibility proven dynamically (Python/Go/Rust) | execute all three languages' interop test files with required toolchains | PROPOSED; bounded, cheap |

**Unresolved numbering inconsistency:** the design's per-service text cites rows of this list inconsistently with the list itself (it cites "row 8" for the outbox latency criterion, "row 9" for billing's D-01 sign-off, "rows 11-12" for ws-gateway, "rows 1-6" for auth-svc), whereas the list above numbers outbox latency 7, billing 8, ws-gateway 10-11. Refer to criteria by their text, not their number.

### 7.4 Architecture quality gates (definition of done)

| Gate | Done when |
|---|---|
| Security | auth/crypto/audit requirements (README 7) verified per that service's gate |
| Correctness | business-rule and domain tests pass; no known regression carried forward silently |
| Compatibility | per-route and per-client verification (section 6) complete |
| Performance | provisional targets (section 8) met, or explicitly re-baselined with real data and re-measured |
| Reliability | graceful-shutdown/retry/idempotency requirements (README 14) verified |
| Maintainability | no circular crate dependencies, no service-specific logic in a shared crate |
| Observability | instrumentation conventions (README 13) present and exporting to a running stack |
| Data integrity | database/trigger fidelity requirements (README 8) verified |

---

## 8. Performance and capacity (all targets PROVISIONAL)

**Caveat applying to every number:** all runtime observations from Phases 1-3 describe a disposable sandbox with near-zero real traffic (README 2.4); no target here derives from real production load, because no phase had access to it. Each needs validation against real traffic or a deliberately realistic load test.

Real, usable baselines: (1) `loadtest/pprof_profiles/`: ws-gateway at 0/500/1500/2400 simulated connections (real Go heap/goroutine/allocs profiles and `docker stats` captures; the only load-driven evidence in the system); (2) `0042_outbox_wakeup_and_backoff.sql`'s dated measurement (2026-10-23): pre-trigger poll-only outbox-to-Kafka p50 159 ms / p95 425 ms / max 482 ms. Everything else (Postgres cache-hit ratios, connection counts, Kafka topic traffic, container snapshots) is single-point sandbox data, useful only as evidence that the instance was idle.

| Service | Dimension | Provisional target | Basis | Validation |
|---|---|---|---|---|
| ws-gateway | connections per pod | match or exceed the broadcast-mode pprof baseline at 2400 connections without the 512-buffer OOM behavior | `loadtest/pprof_profiles/` | re-run `loadtest/k6/websockets.js`, same tiers |
| ws-gateway | per-connection memory | no regression past the Go 64-slot profile at 2400 | same | direct profile comparison (Rust `mpsc` per-slot cost differs; measure, do not assume) |
| messaging-svc (outbox) | outbox-to-Kafka latency | p95 <= 425 ms even without `LISTEN/NOTIFY`; near-zero with it | migration comment | load test p50/p95/max under realistic insert volume |
| RLS services | per-request org-context overhead | assumed negligible (one extra statement per transaction): ASSUMPTION, never measured | none | microbenchmark during `bliss-db` implementation, before the first RLS service ships |
| Postgres pools | pool size per service | mirror current per-service counts (observed 44 total across 9 databases, 22% of `max_connections=200`): **not a load-tested ceiling** | Phase 2 s4b sandbox | re-derive from real traffic |
| Kafka consumers | per-pod parallelism | match existing configuration (`TOPIC_PARTITIONS=12`, `NOTIFICATION_PARTITIONS=200`) | Phase 1 s7 | no change unless routed mode activates, then `delivery-svc` replica count is the knob |
| Redis pools | per-service pool size | mirror current client configuration (not extracted, OPEN) | ASSUMPTION | confirm per service at its gate |

The design asserts **no** "Rust will be N% faster" claim for any service; none is possible without before/after measurement. **Prerequisite independent of language:** restore the observability stack (defined in `docker-compose.prod.yml` but excluded from the deploy allowlist by design, BW2-02) and enable `pg_stat_statements` (confirmed not installed, Phase 2 s4b), otherwise no target here can be validated against real data. Current production state of these is not asserted by the sources.

---

## 9. Cross-check of operational constraints (from related work, not re-verified)

- Build and test Rust only on a non-production host; a parallel Rust build load has powered the production VM off before (see `rust-services/README.md`).
- Parity and load tools (`golden-capture`, `parity-runner`, `loadgen`, `ws-loadgen`) run only against isolated stacks, never a production URL with a mutating scenario.

---

## Known limitations

- Design-phase document: statuses marked PROPOSED reflect 2026-11-26; Rust-side parity evidence, per-service completion and any cutover state are only in MIGRATION_STATUS.
- Not specified by any source: production traffic-split percentages, exact Caddy/edge configuration, canary durations, a feature-flag system, traffic mirroring implementation.
- The Go/Python crypto interop suites and the Rust JWT fixture suite had not been executed in the design environment (no toolchains).
- Frontend call-site mapping, the GraphQL operation list, full WebSocket frame list, about 315 of 325 route contracts and internal API contracts remained at partial depth.
- The task-svc / messaging-svc `task_discussions` protocol (HTTP vs Kafka) was unconfirmed.
- Per-service rollback exercise in a non-production environment (gate item 12) is a requirement, not a recorded result.

## Related documentation

- [README.md](README.md): target architecture, ADRs (ADR-11, ADR-14, ADR-15, ADR-16 referenced here), open decisions D-01 to D-10, risk register summary.
- [MIGRATION_STATUS.md](../../migration/rust/MIGRATION_STATUS.md), [SERVICE_MIGRATIONS.md](../../migration/rust/SERVICE_MIGRATIONS.md), [OWNER_DECISIONS_REGISTER.md](../../migration/rust/OWNER_DECISIONS_REGISTER.md).
- [DEPLOY.md](../../DEPLOY.md) for the deploy pipeline and `DEPLOY_CORE_SERVICES`; [rust-services/README.md](../../../rust-services/README.md) for the workspace and compose overlays.
- Merged into this document from: the original mixed-fleet strategy; Testing and Acceptance Architecture; API and Frontend Compatibility Architecture; Frontend Compatibility Strategy; GraphQL Gateway Disposition (plus the graph-gw retained-disposition record from `docs/migration/rust/`); Service Migration Blueprints; Service Migration Gate Template; Performance and Capacity Requirements. Observability and Error Handling and Service Reliability moved to README sections 13 and 14. Dropped as noise: per-file SHA tables and consolidation banners, repeated cross-references, and the "what this document does not do" boilerplate beyond the limitations above.

## Last verified

2026-12-04: consolidated from 6 source documents (this directory's README, target architecture, authentication, database and Kafka documents were read for consistency; this file's content derives mainly from the mixed-fleet source and its merged records); not re-verified against a live system. Cheap tree checks: `rust-services/README.md` read for the overlay/rollback mechanism and workspace rules; `bliss-kafka` partitioner source read for the partitioning rule.
