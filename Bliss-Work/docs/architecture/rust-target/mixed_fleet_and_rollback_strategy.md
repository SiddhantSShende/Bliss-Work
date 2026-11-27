# Mixed-Fleet Operation and Rollback Strategy

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/architecture/rust-target/testing_and_acceptance_architecture.md` | [Testing and Acceptance Architecture](#merged-record-testing-and-acceptance-architecture) | `7b64d2fbfd4834fe` |


> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/architecture/rust-target/api_compatibility_architecture.md` | [API and Frontend Compatibility Architecture](#merged-record-api-and-frontend-compatibility-architecture) | `f917323c802a3753` |
> | `docs/architecture/rust-target/frontend_compatibility_strategy.md` | [Frontend Compatibility Strategy](#merged-record-frontend-compatibility-strategy) | `4ee49b0858a9091f` |
> | `docs/architecture/rust-target/graphql_gateway_disposition.md` | [GraphQL Gateway Disposition](#merged-record-graphql-gateway-disposition) | `2262de2be73f08f4` |
> | `docs/migration/rust/graph-gw-retained-disposition.md` | [graph-gw: retained Node/TypeScript (inventory entry 5)](#merged-record-graph-gw-retained-nodetypescript-inventory-entry-5) | `fab5d2874f468286` |
> | `docs/architecture/rust-target/service_migration_blueprints.md` | [Service Migration Blueprints](#merged-record-service-migration-blueprints) | `e72cae5f91aa1e27` |
> | `docs/architecture/rust-target/service_migration_gate_template.md` | [Service Migration Gate Template](#merged-record-service-migration-gate-template) | `82f65c712a5de5a6` |


Section 15.1 (migration strategy evaluation) and 12.4 (mixed-fleet compatibility) of the design brief.

## 1. Mixed-fleet is the default state, not an exception

For the entire duration of this migration (expected to span the full sequence in `service_migration_sequence.csv`), the production fleet contains a mix of: existing Python services, existing Go services, newly-ported Rust services, and the retained Node/TS `graph-gw`. **No step in this migration assumes a homogeneous fleet at any point before the last service cuts over.** This follows directly from the strangler-pattern/service-by-service decision in `mixed_fleet_and_rollback_strategy.md` (section below).

## 2. How the same frontend talks to a mixed fleet

At the application-contract level (production infrastructure routing is explicitly out of scope per brief §3.4):
- `packages/shared`'s `ApiClient`/`WsClient`/GraphQL client already configure **per-service base URLs** (AUDIT-VERIFIED, `ApiConfig`'s existing per-platform optional-base-URL design, Phase 1 §11). A service's Rust cutover changes only what process answers requests at its existing base URL — the frontend requires no code change, because it was never aware of which language served a given base URL to begin with.
- Each service's Rust binary replaces its predecessor's container at the same `DEPLOY_CORE_SERVICES` entry (AUDIT-VERIFIED existing allowlist model, Phase 2 §13) — the edge (Caddy) routes to the same service name; only what's behind that name changes.
- No new routing layer or gateway is introduced to manage this — it is a property of the existing per-service, per-base-URL design, not something this migration needs to build.

## 3. Database compatibility during the mixed-fleet window

Because no service's database is shared with another service (AUDIT-VERIFIED, `database_architecture.md` §3), a service's own Rust cutover is a **self-contained** database-compatibility question: does the Rust implementation read/write its own database identically to its predecessor? It is never a question of "does the Rust auth-svc's database schema need to match the Python auth-svc's **and** some other service's expectations" — no other service ever touches auth-svc's database directly.

## 4. Event compatibility during the mixed-fleet window

Per `kafka_event_architecture.md` §2: for any topic where producer and consumer are on different cutover schedules (e.g. messaging-svc produces to `messaging.events.v1` and cuts over at sequence position 9, while ws-gateway consumes from it and cuts over at position 11), there is a window where a Python/Go producer's messages must be consumed correctly by the still-Go ws-gateway, and later a window where a Rust messaging-svc's messages must be consumed correctly by the still-Go ws-gateway, and finally a window where both are Rust. **Each of these three combinations must be tested**, not just the final all-Rust state — this is the specific content of the "bidirectional mixed-fleet compatibility test" required per topic before that topic's producer or consumer side ports (`mixed_fleet_and_rollback_strategy.md` (section below)).

## 5. Rollback strategy (brief §15.3 item 12, detailed here)

For every service in `service_migration_sequence.csv`:
1. **Before cutover**: the old (Python/Go) implementation's container image and deploy configuration remain available and un-deleted — `DEPLOY_CORE_SERVICES`/`DEPLOY_CORE_HEALTH_SERVICES` entries are updated to point at the new Rust image, but the old image is retained in the registry.
2. **Rollback trigger**: a failed health check, an elevated error rate, or a manually-observed regression during the shadow/canary period (for auth-svc/billing-svc specifically — `mixed_fleet_and_rollback_strategy.md` (section below)).
3. **Rollback action**: re-point the deploy config back to the old image and redeploy — exactly the existing deploy pipeline's own redeploy mechanism, not a new rollback tool. Because the database schema change policy (`database_architecture.md` (section "Merged record: Database Migration Strategy (Schema Evolution Policy)") §1-2) is expand-and-contract, the old implementation can resume reading/writing the same schema without a destructive schema rollback, as long as no "contract" migration (column drop/rename) has been run yet — which `database_architecture.md` (section "Merged record: Database Migration Strategy (Schema Evolution Policy)") §2 explicitly defers until after full cutover specifically to keep this rollback path open.
4. **Kafka consumer-group rollback**: if the Rust implementation introduced a new consumer-group name (it should not, by default — reuse the existing group name so a rollback resumes from the same committed offsets), confirm the old implementation's consumer group was not deleted during the Rust implementation's run; if it was, the rollback must re-create it and accept either a replay-from-earliest or a documented acceptable-loss window, decided per-topic at implementation time.
5. **Redis state rollback**: no rollback action needed for the key/channel-compatible contracts in `kafka_event_architecture.md` (section "Merged record: Redis Architecture (Target)") §1 — both implementations read/write the identical keys, so a rollback is transparent to Redis state.

## 6. Shadow comparison, in detail (used for auth-svc and billing-svc specifically)

Run the Rust implementation as a non-serving shadow: receive the same requests (via traffic mirroring at the edge, an infrastructure detail out of this phase's scope to specify further) or the same database change-stream, compute its own response/effect, and compare against the real (serving) implementation's actual response/effect without ever returning the shadow's response to the client or committing the shadow's writes. This is the recommended extra step for auth-svc (blast radius) and billing-svc (financial correctness) before either goes fully live, per `mixed_fleet_and_rollback_strategy.md` (section below).

## 7. What this document does not specify

Production traffic-splitting percentages, specific edge/Caddy configuration, or exact canary-duration numbers — these are implementation-phase and production-infrastructure decisions explicitly out of this architecture-design phase's scope (brief §3.4).


---

## Merged record: API and Frontend Compatibility Architecture

> **Former file:** `docs/architecture/rust-target/api_compatibility_architecture.md` (last modified 2026-11-13, SHA-256 `f917323c802a3753…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Section 12.1 of the design brief. See `frontend_compatibility_strategy.md` for §12.2 and `graphql_gateway_disposition.md` for §12.3.

### 1. Compatibility-first mandate

**No existing frontend requires a rewrite as a consequence of this migration.** Every Rust service must preserve, for every route it replaces: HTTP methods, paths, headers, request/response body shapes, status codes, error formats, authentication/authorization behavior, pagination/filtering/sorting conventions, file upload/download behavior, idempotency behavior, and rate-limit semantics (where present). This is the brief's own explicit instruction, and it is achievable because of one structural fact: **all three frontends share exactly one API/WebSocket/GraphQL client implementation** (`packages/shared`, AUDIT-VERIFIED Phase 1 §11) — compatibility only has to be verified against this one client's expectations, not three independently-written ones.

### 2. Current contract-documentation depth (AUDIT-VERIFIED, `docs/audits/phase5/api_inventory_reconciled.csv`)

- 325 total HTTP routes (201 Python, confirmed exact; 124 Go) — this exact figure supersedes every prior phase's "~330" estimate.
- ~10 of 325 have full contract-depth documentation (request/response schema, auth dependency verified by reading the handler).
- GraphQL operations: never enumerated by name (0 of however many exist) — see `graphql_gateway_disposition.md`.
- WebSocket message types: partially named (signaling + presence/hello/renew frames), not an exhaustively closed list — see `websocket_realtime_architecture.md`.
- Internal service APIs: 7 relationships named, 0 at full contract depth — see `internal_service_communication.md`.

### 3. Contract-closure requirement (DESIGN-DECISION, directly answering brief §12.1's "where the existing contract is not fully documented")

**No route may be ported to Rust until it is individually brought to full contract depth first.** This is not a system-wide blocker requiring all 325 routes closed before any migration starts — it is a **per-route, per-service** requirement enforced by `service_migration_gate_template.md`'s gate item 1. The recommended closure order (AUDIT-VERIFIED proposal, Phase 5 `api_contract_gaps.md`, adopted unchanged):
1. Enumerate `graph-gw`'s GraphQL schema (single bounded file-pair effort) — closes that gap entirely regardless of migration sequencing.
2. Enumerate ws-gateway's complete WebSocket frame-type list from `internal/contract` (likely one small Go file).
3. Pick the highest-risk ~20-30 of the remaining ~315 under-documented routes (payment, auth, org-lifecycle first, matching `service_migration_sequence.csv`'s own risk ranking) and bring each to full contract depth as part of its owning service's migration gate — not as a separate, standalone documentation sprint.

### 4. Preserving each contract dimension

| Dimension | Preservation approach |
|---|---|
| HTTP methods/paths | `bliss-contracts` DTOs are defined **from** the existing route's observed behavior (read the current handler, write the Rust DTO to match — never the reverse) |
| Request/response bodies | Serde-derived structs matching the existing JSON shape field-for-field, including field presence/absence semantics (optional vs. nullable vs. omitted) |
| Status codes | Preserved per-route; `bliss-error`'s `IntoResponse` implementation maps each `AppError` variant to the same status code the existing handler returns today |
| Error formats | Converges toward the canonical closed error-code contract in `error_handling_and_reliability.md` — this is the one dimension where the target is deliberately **better** than either existing language's current behavior (closing BW2-04's raw-text leak), not merely replicated; any resulting response-body shape change is documented per-route as an intentional, reviewed difference, never silent |
| Authentication/authorization | Per `authentication_and_authorization_architecture.md`'s canonical contract |
| Pagination/filtering/sorting | Preserved per-route exactly as observed; no new pagination convention introduced system-wide without a specific per-route justification |
| File upload/download | messagingdb's 100MB attachment-size CHECK constraint (AUDIT-VERIFIED, Phase 4 §10) is the authoritative ceiling — the Rust port must enforce the identical limit at the application layer too, not rely on the database constraint alone to reject an oversized upload late |
| Idempotency | Preserved per-route; `consumed_events`/idempotency-key tables stay exactly as designed (`outbox_and_background_jobs.md`) |
| Rate-limit semantics | Preserved per-route; billing-svc's absence of rate limiting is explicitly NOT silently fixed or silently carried forward — gated on D-01 |

### 5. Shared frontend client as the compatibility boundary

`packages/shared` is not modified by this architecture or by any individual service's migration — it is the **test oracle**. A Rust-ported service's contract compliance is proven by running the existing frontend's test suite (where one exists, e.g. `WsClient.replay.test.ts`) and the existing E2E CI job (`ci.yml`'s `e2e` job, AUDIT-VERIFIED Phase 1 §1) against the Rust implementation, unmodified, before considering that service's port complete.

### 6. Mixed-fleet compatibility — see `mixed_fleet_and_rollback_strategy.md`

A single frontend build must be able to talk to a backend fleet where some services are Rust and others are still Python/Go, simultaneously, for the duration of each service's own migration window — this is the routing/ownership-at-the-contract-level requirement from brief §12.4, addressed fully in that document rather than here (to avoid duplicating the strangler-pattern decision).


---

## Merged record: Frontend Compatibility Strategy

> **Former file:** `docs/architecture/rust-target/frontend_compatibility_strategy.md` (last modified 2026-11-13, SHA-256 `4ee49b0858a9091f…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Section 12.2 of the design brief. No frontend source is modified by this architecture or by this phase.

### 1. The shared client as the single compatibility surface (AUDIT-VERIFIED)

`packages/shared/src` is used by all three platforms:
- `ApiClient`/`CoreTransport` — REST, with a path-traversal guard (`assertSafeRequestPath`) and a bounded-JSON-response reader (`readBoundedJson`), both read in full by Phase 4.
- `ws-client/WsClient.ts` — WebSocket, with its own replay test mirroring ws-gateway's server-side replay design (client and server are symmetric by design, not accidentally compatible).
- `graphql/operations.ts` — talks to graph-gw.
- `activity/` — telemetry beacon wire format, matching telemetry-svc's `/beacon` ingest.
- `policy/` — client-side validation mirrors of server validation (e.g. `stickyPin.ts`, `mailAddress.ts`).

**What is never opened in any audit phase, and remains OPEN**: the full exported public API surface of `packages/shared` as a closed list; `packages/app` and `packages/ui`; mobile-specific networking (background execution, push registration, deep links).

### 2. API client compatibility

A Rust service's contract compliance is verified against `packages/shared`'s actual call shape, not an assumed one — before any route is ported, read the corresponding `ApiClient`/`WsClient`/GraphQL-operation call site in `packages/shared` to confirm the exact request shape expected, in addition to reading the current backend handler (`api_compatibility_architecture.md` §3's recommended closure order). This closes the gap every prior audit phase flagged as the single largest unclosed item: "the most leverage-efficient way to close this gap is not three independent per-app investigations — it is one investigation of `packages/shared/src`'s full call surface... cross-referenced against `endpoint_contracts.csv`" (AUDIT-VERIFIED recommendation, Phase 4 `frontend_backend_dependency_map.md`). **This architecture adopts that recommendation as the required method**, not as a nice-to-have: every service's migration gate (`service_migration_gate_template.md`) requires its `packages/shared` call sites identified before that service's Rust port is considered ready, even though the full call-surface enumeration itself remains an OPEN, not-yet-executed task.

### 3. WebSocket client compatibility

`WsClient.ts`'s reconnect-and-replay logic must continue to work unmodified against a Rust ws-gateway — same message envelope, same frame types, same dedup-by-`eventId` semantics (`websocket_realtime_architecture.md`). Concrete acceptance test: run `WsClient.replay.test.ts` (and any other existing frontend WS test) against a Rust ws-gateway instance before considering that port complete (`rust_acceptance_criteria.csv` row 11 extended to the client side).

### 4. Optional backend bases per platform (AUDIT-VERIFIED, Phase 1 §11, Phase 4 §6)

`ApiConfig` documents `stickyBase`, `integrationsBase`, `graphBase`, `billingBase` as explicitly **optional per platform** — each platform treats an absent base as "feature unavailable," not an error (e.g. `stickyBase` is desktop-only; mobile has no Settings surface for `integrationsBase` yet). **No frontend change is required by this migration for this mechanism** — a Rust service simply serves at the same base URL its predecessor did; the optionality logic lives entirely client-side and is untouched.

### 5. Electron dual-process architecture — existing behavior unclear pending BW2-03 resolution

The desktop app's two `ApiClient` instances (renderer + utility process, `apps/desktop/src/main/ws-process.ts`), bridged by `token-bridge.ts`'s IPC single-flight mechanism, are AUDIT-VERIFIED (Phase 3 §3, Phase 4 §9e) as correctly single-flighting same-process callers, but have no confirmed visibility into a concurrently-triggered refresh from the other process — the leading (unreproduced) explanation for BW2-03/BW3-03's intermittent-401 bug. **Classification (per brief §12.2's required categories): "existing behavior unclear"** — this architecture does not propose a backend-side change to the token/refresh contract until BW2-03 is root-caused (`open_decisions_and_blockers.md`), since changing the backend's token-refresh semantics without first confirming whether the bug is backend- or frontend-process-race-caused risks fixing the wrong layer. If reproduction confirms a frontend-only race, no backend change is needed at all; if it implicates a backend timing assumption (e.g. refresh-token one-time-rotation timing), that finding feeds directly into `authentication_and_authorization_architecture.md`'s canonical contract as a new, specific requirement.

### 6. `apps/web`, `apps/mobile`, `packages/app`, `packages/ui` — existing behavior unclear, never opened

Per brief §12.2: "cannot classify what is not yet known" is stated honestly rather than guessed at. No call-site trace exists for any of these in any of 5 audit phases. This is not treated as a migration blocker for every service (most routes these apps call are already covered by the shared-client-library argument in §1-2), but it **is** a per-service migration-gate item where a service's routes are disproportionately mobile- or web-specific (none currently identified as such — OPEN, confirm per service).

### 7. GraphQL — see `graphql_gateway_disposition.md`

No GraphQL operation has been traced to its REST-backing call through graph-gw's resolvers in any phase. This affects frontend compatibility risk assessment for any service whose data graph-gw composes over — flagged, not resolved, here.


---

## Merged record: GraphQL Gateway Disposition

> **Former file:** `docs/architecture/rust-target/graphql_gateway_disposition.md` (last modified 2026-11-13, SHA-256 `2262de2be73f08f4…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Section 12.3 of the design brief, and ADR-16's subject in `architecture_decision_records.md`.

### 1. Evaluation (not "remain Node/TS" by default assumption — evaluated against actual requirements)

| Factor | Finding | Source |
|---|---|---|
| Persistent state | None — `graph-gw` owns no database; it is a read-only composition layer | AUDIT-VERIFIED, Phase 1 §4 |
| Write path | Absent — described as read-composition; no mutation-shaped resolvers found in a quick scan (not exhaustively confirmed against `schema.ts`) | AUDIT-VERIFIED (qualified), Phase 1 §10 |
| Replica count | 2 in production (OBSERVED) | AUDIT-VERIFIED, Phase 1 §4 |
| DoS/abuse guards already present | `depthLimit.ts` (query-depth guard) and `persisted.ts` (persisted-query support, closing off arbitrary-query abuse) — both good practice, both VERIFIED present in source | AUDIT-VERIFIED, Phase 1 §4 |
| Ecosystem maturity (Rust vs. Node for this specific role) | `async-graphql` exists for Rust, but per the original audit's own assessment, "the ecosystem is less mature than `graphql-yoga`'s" for this specific read-composition/BFF role | AUDIT-VERIFIED, Phase 1 §17 |
| Test coverage | ~4 Vitest files (`loaders.test.ts`, `resolvers.test.ts`, `metrics.test.ts`, `upstream.resourceLimits.test.ts`) | AUDIT-VERIFIED, Phase 1 §15 |
| Operation enumeration | **Never done in any of 5 phases** — `schema.ts`/`resolvers.ts` never opened for a query/mutation/subscription-by-name count | OPEN, `docs/audits/phase5/graphql_contracts.csv` |

### 2. Decision: retain as Node/TS by default, not migrate in this wave

A GraphQL BFF with no persistent state and no write path gains little from Rust specifically — the brief's own instruction is explicit that the default assumption must not be "every backend-adjacent component must be rewritten in Rust," and this component is the clearest case in the whole catalog where that default would be wrong. The actual, measurable benefits Rust provides elsewhere in this migration (RLS/transaction-scoping fidelity, WebSocket concurrency invariant porting, cryptographic byte-compatibility, financial-correctness in billing-svc) have **no analog** for a stateless, read-only composition layer whose current implementation already has DoS guards, test coverage, and 2-replica production deployment working correctly.

This is **not** a permanent exclusion — if a future, specific requirement emerges (e.g. graph-gw needs to compose over a Rust service's internal gRPC surface in a way `graphql-yoga` handles poorly, or the team standardizes on one language for operational reasons), a Rust port remains available as `async-graphql` matures. The decision here is "not justified now," not "never."

### 3. What should happen regardless of the language decision

The GraphQL operation-enumeration gap (brief's recommended closure item #1, `api_compatibility_architecture.md` §3) is independent of this disposition decision and should happen regardless — opening `schema.ts`/`resolvers.ts` closes `graphql_contracts.csv` entirely and is a bounded, single-file-pair effort (AUDIT-VERIFIED recommendation, Phase 5). This architecture recommends it be done as part of whichever Rust service's migration gate first depends on graph-gw composing over it (most likely auth-svc or task-svc, given their route counts), rather than deferred indefinitely because graph-gw itself isn't migrating.

### 4. Compatibility requirement if graph-gw stays Node/TS while its upstream services migrate to Rust

graph-gw's resolvers call upstream REST services by HTTP — identical to how `apps/web`/`apps/desktop`/`apps/mobile` call them directly. As each upstream service ports to Rust, graph-gw requires **zero code change** as long as that service's HTTP contract is preserved exactly (`api_compatibility_architecture.md`). This is already covered by the compatibility-first mandate elsewhere in this directory; no additional graph-gw-specific contract work is needed beyond that.


---

## Merged record: graph-gw: retained Node/TypeScript (inventory entry 5)

> **Former file:** `docs/migration/rust/graph-gw-retained-disposition.md` (last modified 2026-11-25, SHA-256 `fab5d2874f468286…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

**Disposition: RETAINED_NON_RUST_APPROVED**, with the approval evidence stated honestly: the retention is recorded as the
programme's owner posture in `BLISSWORK_RUST_MIGRATION_MASTER_TRACKER.md` ("retained by current owner posture unless a later decision
changes it") and evaluated in `docs/architecture/rust-target/graphql_gateway_disposition.md` (ADR-16: retain by default, not migrated in
this wave). **No separately signed owner record exists in the repository**; if one is required, the owner should countersign this file.
Nothing in this phase changed `services/graph-gw`.

### Why retained (from the evaluation, not an assumption)
No persistent state, no write path found, a read-composition layer over REST, two production replicas, query-depth and persisted-query guards already
present, and a less mature Rust GraphQL ecosystem for this role. A Rust port remains available if a specific requirement appears.

### Interfaces and dependencies that must stay accounted for
graph-gw calls the upstream REST services over HTTP exactly as the web/desktop/mobile apps do, so each upstream that moves to Rust must keep its
HTTP contract byte-compatible:

| Upstream | Route(s) graph-gw calls (from `src/loaders.ts`, `src/resolvers.ts`) | Config | Rust owner entry |
|---|---|---|---|
| auth-svc | `GET /auth/users` (batched user lookup; forwarded bearer token) | `AUTH_BASE` (required in production, dev default `http://localhost:8001`) | 1 auth-svc |
| messaging-svc | `GET /api/v1/inbox/peers?...` | `MESSAGING_BASE` | 7 messaging-svc |

Also relied on: forwarded `Authorization` bearer semantics (the upstream does the authentication), `X-Request-Id`/`traceparent` propagation
(OpenTelemetry SDK in `src/tracing.ts`), per-upstream resource limits (`upstream.ts`, `upstream.resourceLimits.test.ts`), and Prometheus metrics in
`src/metrics.ts`. Open item independent of the language decision: the GraphQL operations were never enumerated by name
(`docs/audits/phase5/graphql_contracts.csv`); doing so is a bounded read of `schema.ts`/`resolvers.ts`.

### Consequence for the Rust services
auth-svc's `GET /auth/users` and messaging-svc's `GET /api/v1/inbox/peers` response shapes, status codes and error bodies are part of graph-gw's
contract. They are listed in `CROSS_SERVICE_CONTRACT_AUDIT.md` and must be covered by the differential tests of those two services.


---

## Merged record: Service Migration Blueprints

> **Former file:** `docs/architecture/rust-target/service_migration_blueprints.md` (last modified 2026-11-13, SHA-256 `e72cae5f91aa1e27…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Narrative companion to `service_migration_sequence.csv`. Each blueprint answers "how, specifically, does this service's migration proceed" beyond the CSV's structured fields.

### Migration strategy selection (brief §15.1)

| Approach | Evaluation | Used for |
|---|---|---|
| **Strangler pattern (PRIMARY strategy)** | Route-by-route or service-by-service replacement behind an unchanged edge, with the old implementation remaining available until the new one is proven | Every service in the sequence |
| Service-by-service replacement | A specific instance of the strangler pattern at the service granularity, chosen over route-by-route for most services because each service's database connection (not individual routes) is the natural cutover boundary — a service either connects to Postgres as the old role via the old language, or as the new Rust binary; splitting this mid-service would mean two processes sharing one database connection pool's worth of RLS-session-variable discipline simultaneously, which is more complex than cutting over the whole service at once | All services except possibly auth-svc (see below) |
| Shadow comparison | Run the Rust implementation alongside the existing one, comparing outputs without serving traffic from the new one yet | **Recommended specifically for auth-svc and billing-svc** — their blast radius (auth-svc) and financial sensitivity (billing-svc) justify the extra operational cost of a shadow period before any real cutover; not recommended as the default for every service, since it roughly doubles infrastructure cost during migration for comparatively lower-risk services like sticky-svc |
| Traffic splitting at the application-routing boundary | Using the existing Caddy edge's routing capability to send a percentage of traffic to the Rust implementation | Usable where the edge already supports it (not investigated in this phase — production infrastructure is out of scope per brief §3.4); not a new routing layer introduced for this purpose |
| Mixed-fleet operation | Rust and Python/Go services coexist, calling each other over the same Kafka/HTTP/Redis contracts | The default state for the entire migration's duration — see `mixed_fleet_and_rollback_strategy.md` |
| Big-bang cutover | Rejected outright, per the brief's explicit instruction | Not used anywhere |

### Per-service blueprint notes (beyond the CSV)

#### doc-converter, sticky-relay, email-worker (early wave)
These three share a pattern: small surface, low blast radius, and (for email-worker) a bounded owner decision (D-02) that does not block the port itself — only whether the port preserves or closes the existing tenant-isolation gap. **Blueprint**: build the shared platform crates (`bliss-kafka`, `bliss-outbox`, `bliss-config`, `bliss-observability`) against these three services first, since their simplicity makes them the cheapest place to find crate-design mistakes before a more complex service depends on the same crates.

#### sticky-svc, notification-svc, telemetry-svc (early-medium wave)
**Blueprint**: sticky-svc is the first service where `bliss-db`'s RLS-transaction pattern is exercised for real — deliberately chosen as the lowest-stakes RLS-protected service (smallest schema, lowest blast radius) specifically to validate the pattern before task-svc/integrations-svc/messaging-svc depend on it. Do not skip this validation step by porting a higher-stakes RLS service first "because it's next in some other ordering."

#### integrations-svc, task-svc (medium wave)
**Blueprint**: integrations-svc's per-provider audit (§ "credential handling" in `service_boundary_design.md`) should happen provider-by-provider, with each provider's OAuth flow ported and verified independently rather than the whole service cut over at once internally — even though the service as a whole still cuts over as one deployable unit per the strangler-at-service-granularity decision above. task-svc's dependency on messaging-svc for `task_discussions` means the protocol-confirmation prerequisite (`internal_service_communication.md` §2) should be resolved before task-svc's port starts, even though messaging-svc itself ports later — this is a documentation/confirmation prerequisite, not a sequencing dependency requiring messaging-svc's Rust port to exist first.

#### messaging-svc (high-cost wave)
**Blueprint**: decompose internally by module (chat/calls/mail/maps) during the port, each brought to contract depth and ported independently within the same crate, then integrated. This means messaging-svc's "one cutover" is actually a staged internal rollout — the crate exists and is deployable earlier than all four modules are complete, with the old Go service still serving the not-yet-ported modules' routes behind the same edge (requiring the edge or the crate itself to route by path prefix to whichever implementation currently owns a given module — a routing detail to resolve during implementation, not this architecture phase). The already-proven crypto interop (`cryptography_and_key_management.md`) significantly de-risks this service's encrypted-column handling specifically, even though the rest of its 40-table schema remains the largest unported surface in the system.

#### billing-svc (high-risk, financial wave)
**Blueprint**: use `docker-compose.billing-staging.yml` exactly as it already exists — it is explicitly documented in its own header comment as an isolated Razorpay test-mode stack with its own Postgres, no Kafka, no shared network (AUDIT-VERIFIED, Phase 1 §1). Run the Rust implementation against this harness with real Razorpay test-mode credentials before any shadow-comparison period against production traffic. D-01 must be resolved (or explicitly signed off as accepted risk) before this service's migration gate can close — see `open_decisions_and_blockers.md`.

#### ws-gateway (highest invariant-porting risk)
**Blueprint**: this is the one service where "port the code" and "prove the invariants" are explicitly treated as two separate, sequential milestones within the same migration-sequence slot — translate the 46-file Go test suite *alongside* the Rust code (not after), and do not consider the port complete until the full invariant checklist in `websocket_realtime_architecture.md` §1 has been individually verified, not merely "the code compiles and a manual smoke test connects."

#### auth-svc (last, by design)
**Blueprint**: write the contract tests first — capture current JWKS/authz-version/session-revocation behavior as an executable test suite **before** the first Rust line for this service is written, exactly as the audits themselves recommend (AUDIT-VERIFIED, Phase 1 §17/§20 step 9). Use the shadow-comparison approach for at least the token-minting and audit-write paths specifically, given their blast radius and the security-critical read-order contract (`audit_integrity_architecture.md` §4) that a race-condition bug in this specific path could reintroduce invisibly under normal testing.

#### region-bridge
**Blueprint**: no blueprint can be written until the owner decision (migrate-or-retire) resolves. If "migrate": treat as a low-risk early-wave service given its small surface and zero current production role. If "retire": remove from the service catalog entirely, with no Rust equivalent built.


---

## Merged record: Service Migration Gate Template

> **Former file:** `docs/architecture/rust-target/service_migration_gate_template.md` (last modified 2026-11-13, SHA-256 `82f65c712a5de5a6…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Section 15.3 of the design brief: no service may be replaced until every item below is satisfied. This is a reusable checklist — each service's actual migration produces its own filled-in instance of this template (not created by this architecture-design phase, since filling it in for a specific service is implementation-adjacent discovery work, but the template itself and the general evidentiary bar for each item is defined here).

### Gate checklist

| # | Item | Evidentiary bar | Where the general requirement is specified |
|---|---|---|---|
| 1 | API contracts documented | Every route this service owns is at full contract depth (request/response schema, auth dependency verified by reading the handler, middleware chain, DB/Redis/Kafka operations) — not merely location-level (`method + path + file:line`) | `api_compatibility_architecture.md` §3 |
| 2 | Frontend consumers identified | Every `packages/shared` call site hitting this service's routes is identified, even if the full `packages/shared` surface enumeration (a separate, larger task) isn't complete | `frontend_compatibility_strategy.md` §2 |
| 3 | Database behavior documented | Table ownership, FK/cascade rules, CHECK-constraint enum definitions, partitioning strategy (if any) are all confirmed via `pg_get_constraintdef`/`information_schema`, not assumed from migration-file reading alone | `database_architecture.md` §2, §7 |
| 4 | RLS and trigger behavior preserved | For RLS-protected services: a test proving fail-closed behavior (no `org_id` context → zero rows) and a test proving cross-org isolation (org A's context cannot read org B's rows) both pass against the Rust implementation. For trigger-protected tables: each invariant is individually exercised and confirmed still enforced (attempt to violate it in a non-production test database; confirm rejection regardless of which language issued the SQL) | `rls_and_tenant_isolation_design.md`, `postgres_trigger_preservation.md` |
| 5 | Redis contracts known | Every key/channel family this service reads or writes is identified with its exact string, data type, and TTL — cross-referenced against `redis_architecture.md` §1's must-stay-identical list if applicable | `redis_architecture.md` |
| 6 | Kafka contracts known | Every topic this service produces/consumes is identified, and (if any event schema for that topic is not yet documented) that documentation is completed as part of this gate, not deferred past it | `kafka_event_architecture.md` §2 |
| 7 | Authentication and authorization verified | This service's JWT verification matches the canonical contract (`authentication_and_authorization_architecture.md`); any per-service authorization opt-in (e.g. Go's `AllowAdminsWhenOrgSuspended`) is explicitly documented, not silently dropped or silently added | `authentication_and_authorization_architecture.md` §1, §4 |
| 8 | Encryption requirements verified, if applicable | For the 5 services with `org_keys`: `bliss-crypto` usage proven against the shared interop-vector fixtures (executed, not merely read) for this specific service's data | `cryptography_and_key_management.md` |
| 9 | Business workflows traced sufficiently | Every workflow this service is the primary owner of (per `docs/audits/phase5/business_workflow_traceability.csv`) is traced at least to PARTIAL status if it was COMPONENT-ONLY before this service's migration began — a Rust port must not ship with *less* workflow understanding than the audits already achieved | `docs/audits/phase5/business_workflow_traceability.csv` |
| 10 | Existing tests and regression criteria identified | This service's existing test files (Python/Go) are translated to exercise the same scenarios against the Rust implementation — not rewritten from scratch with different coverage, and not skipped because "the framework changed" | `testing_and_acceptance_architecture.md` |
| 11 | Mixed-fleet compatibility demonstrated | The Rust implementation is proven to interoperate with every still-Python/Go service it depends on or is depended on by, for the duration this service will run in a mixed fleet | `mixed_fleet_and_rollback_strategy.md` |
| 12 | Rollback strategy documented | A specific, named rollback path exists (revert to the old deploy, re-point the edge, restore the old consumer group) and has been exercised at least once in a non-production environment | `mixed_fleet_and_rollback_strategy.md` §4 |

### Service-specific additions (where `service_migration_sequence.csv` names one)

A service's gate instance may add items beyond the 12 above where its own CSV row's "prerequisites" column names something specific (e.g. billing-svc's D-01 resolution, auth-svc's pre-written contract-test suite, ws-gateway's full invariant checklist walkthrough). These additions are not optional extras — they are this template's general items 1-12 made concrete for that service's specific risk profile, per `service_migration_blueprints.md`.

### What "gate passed" means

A service's gate is considered passed only when all 12 items (plus any service-specific additions) have a recorded, evidenced answer — not when the Rust code compiles, not when a manual smoke test succeeds, and not on a deadline. This is the operational enforcement mechanism behind `architecture_decision_records.md` ADR-11/ADR-14's non-negotiable invariant-preservation decisions: an implementation team cannot silently skip RLS verification or WebSocket backpressure invariant testing and still claim the service is "migrated."


---

## Merged record: Testing and Acceptance Architecture

> **Former file:** `docs/architecture/rust-target/testing_and_acceptance_architecture.md` (last modified 2026-11-26, SHA-256 `7b64d2fbfd4834fe…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/architecture/rust-target/performance_and_capacity_requirements.md` | [Performance and Capacity Requirements](#merged-record-performance-and-capacity-requirements) | `af3ca29621ec6af8` |
> | `docs/architecture/rust-target/observability_architecture.md` | [Observability and Operability Architecture](#merged-record-observability-and-operability-architecture) | `4be7627bc6a4e3e9` |
> | `docs/architecture/rust-target/error_handling_and_reliability.md` | [Error Handling and Service Reliability](#merged-record-error-handling-and-service-reliability) | `e3bd4f669b3f99f7` |


Section 17 of the design brief.

### 1. Test layers

| Layer | Purpose | Tooling |
|---|---|---|
| Unit tests | Pure business logic, no I/O | Rust's built-in `#[test]`, per crate |
| Domain tests | Business-rule correctness within one service | `#[tokio::test]` against an in-memory or test-database fixture |
| API contract tests | Request/response shape matches the documented contract (`mixed_fleet_and_rollback_strategy.md` (section "Merged record: API and Frontend Compatibility Architecture")) | `bliss-contracts` DTOs + snapshot-style assertion against recorded existing-implementation responses |
| Database integration tests | Query correctness against a real Postgres instance | `sqlx::test` macro (spins up a transaction per test, auto-rolled-back) against a disposable test database — never the shared/sandbox/production instance |
| RLS isolation tests | Fail-closed + cross-org-isolation behavior (`database_architecture.md` (section "Merged record: Row-Level Security and Tenant Isolation Design") §2) | Dedicated integration tests per RLS-protected service, part of that service's migration gate item 4 |
| Trigger invariant tests | Each owner-guard/authz-bump/audit-chain trigger still rejects what it should | Dedicated integration tests attempting each documented violation (clear an owner, remove the current owner's admin role, disable the current owner's MFA) and asserting rejection |
| Redis compatibility tests | A Python/Go-written key is correctly read by Rust, and vice versa | Disposable test Redis instance, never the shared production keyspace (`cross_language_test_requirements.md`'s proposal, adopted here) |
| Kafka compatibility tests | Bidirectional mixed-fleet compatibility per topic (`mixed_fleet_and_rollback_strategy.md` §4) | A Rust consumer joining the same group as an existing consumer handles an existing-producer message without error, and vice versa |
| WebSocket concurrency tests | The full invariant checklist in `kafka_event_architecture.md` (section "Merged record: WebSocket and Realtime Architecture") §1 | The existing 46-file Go test suite's scenarios, translated to Rust |
| Cryptographic interoperability tests | Byte-for-byte parity across Python/Go/Rust | The existing `crypto_interop_vectors_test.go`/`test_crypto_interop_vectors.py` pair, extended with a third Rust file against the identical hex constants (`authentication_and_authorization_architecture.md` (section "Merged record: Cryptography and Key Management") §4) |
| JWT/JWKS parity tests | Identical accept/reject outcomes across all three languages for a fixed fixture set | The fixture set proposed in `cross_language_test_requirements.md` (valid; expired; `exp:0`; missing `iat`; non-array `roles`; unknown `kid`; wrong issuer) |
| End-to-end business workflow tests | A full workflow (e.g. session refresh and revocation, Workflow #3) behaves identically end-to-end | Existing `e2e` CI job (AUDIT-VERIFIED, `ci.yml`), extended to run against a Rust-containing mixed fleet |
| Performance tests | Capacity targets are met — see `testing_and_acceptance_architecture.md` (section below) | `loadtest/` harness, reused and extended (not replaced) |
| Fault-injection tests | Node failure, Kafka rebalance, Redis unavailability all fail closed/recover correctly | New tests, specifically required for ws-gateway's routed mode (`kafka_event_architecture.md` (section "Merged record: WebSocket and Realtime Architecture") §6) and for `bliss-crypto`'s `ErrUnavailable` classification |
| Frontend compatibility tests | `packages/shared`'s existing test suite (e.g. `WsClient.replay.test.ts`) passes unmodified against the Rust implementation | Existing frontend test tooling, run against the Rust service instead of its predecessor |

### 2. Cross-language parity fixtures (brief §17.2)

| Parity pair | Fixture status | Action required |
|---|---|---|
| Python ↔ Rust JWT | Proposed, not built (`cross_language_test_requirements.md`) | Build before any Rust JWT verifier is written |
| Go ↔ Rust JWT | Same fixture set as above, run against all three | Same |
| Python ↔ Rust encryption | **Fixtures already exist** (`crypto_interop_vectors_test.go`/`test_crypto_interop_vectors.py`) — this phase's new finding | Add a third Rust file against the identical constants; execute all three (none has been executed yet — no toolchain in this environment) |
| Go ↔ Rust encryption | Same fixtures as above | Same |
| Existing ↔ Rust API contracts | Per-route, built as each route reaches contract depth (`mixed_fleet_and_rollback_strategy.md` (section "Merged record: API and Frontend Compatibility Architecture") §3) | Ongoing, per migration gate |
| Existing ↔ Rust Kafka events | Per-topic, built as each topic's schema is documented (`kafka_event_architecture.md` §2) | Ongoing, per migration gate |
| Existing ↔ Rust WebSocket clients | `packages/shared`'s existing `WsClient.replay.test.ts` and any other existing frontend WS test | Run against the Rust ws-gateway before considering that port complete |
| Existing ↔ Rust Redis contracts | Disposable-instance key/value read/write test for every must-stay-identical key family in `kafka_event_architecture.md` (section "Merged record: Redis Architecture (Target)") §1 | Build as part of each affected service's migration gate |

### 3. Regression acceptance — starting point is `rust_acceptance_criteria.csv`, not a vague "all tests pass"

`docs/audits/phase5/rust_acceptance_criteria.csv` (AUDIT-VERIFIED, Phase 5's own deliverable) is the starting point, reproduced and extended here rather than replaced:

| # | Criterion | Verification method | Status |
|---|---|---|---|
| 1 | auth-svc: JWT issued by Rust verifies identically under existing Python/Go verifiers | Fixture-based cross-verification test | PROPOSED |
| 2 | auth-svc: authz_version read strictly before roles at mint time | Concurrency-ordering test forcing a role change mid-mint | PROPOSED |
| 3 | auth-svc: new audit_log rows chain-verify against existing history | Write one Rust row after the last Python row; run existing verification logic | PROPOSED |
| 4 | auth-svc: owner-invariant triggers remain enforced under a non-superuser Rust role | Attempt each invariant violation in a non-production DB; confirm rejection | PROPOSED |
| 5 | 6 RLS-protected services: RLS continues to apply | Fail-closed + cross-org-isolation integration tests | PROPOSED |
| 6 | messaging-svc: call_participant_stints ledger populates correctly for every Rust write path | Integration test exercising join/rejoin/leave/host-end-for-all | PROPOSED |
| 7 | messaging-svc: outbox-to-Kafka latency does not regress past the pre-trigger p95 baseline (425ms) | Load test measuring p50/p95/max | PROPOSED |
| 8 | billing-svc: D-01 explicitly resolved before port | Owner sign-off document exists | PROPOSED (blocked on OWNER-DECISION) |
| 9 | All services: endpoint contract parity for every route at full depth | Side-by-side request/response comparison | PROPOSED, ongoing |
| 10 | ws-gateway: broadcast-mode scaling matches or exceeds existing pprof-profiled baselines (0/500/1500/2400 connections) | Re-run `loadtest/k6/websockets.js` unmodified | PROPOSED |
| 11 | ws-gateway routed mode: no criterion exists yet | Must design routed-mode tests before they can be an acceptance bar | NOT APPLICABLE YET |
| 12 (new, this phase) | Cryptographic byte-compatibility (Python/Go/Rust) is proven dynamically, not just statically | Execute all three languages' interop-vector test files in an environment with the required toolchains | PROPOSED — bounded, cheap, not yet done anywhere |

Every criterion must be measurable — "all tests pass" is explicitly rejected as a criterion in its own right, consistent with the brief's instruction.

### 4. Architecture quality gates

| Gate | Definition of done |
|---|---|
| Security | Every item in `authentication_and_authorization_architecture.md`/`authentication_and_authorization_architecture.md` (section "Merged record: Cryptography and Key Management")/`authentication_and_authorization_architecture.md` (section "Merged record: Audit Integrity Architecture") verified per that service's migration gate |
| Correctness | Business-rule and domain tests pass; no known-regression carried forward silently |
| Compatibility | `mixed_fleet_and_rollback_strategy.md` (section "Merged record: API and Frontend Compatibility Architecture")/`mixed_fleet_and_rollback_strategy.md` (section "Merged record: Frontend Compatibility Strategy")'s per-route/per-client verification complete for that service |
| Performance | `testing_and_acceptance_architecture.md` (section below)'s provisional targets met, or explicitly re-baselined with real data and re-measured |
| Reliability | `testing_and_acceptance_architecture.md` (section below)'s graceful-shutdown/retry/idempotency requirements verified |
| Maintainability | Code review confirms no circular crate dependencies (`target_architecture.md` (section "Merged record: Cargo Workspace Design") §4), no service-specific logic leaked into a shared crate |
| Observability | `testing_and_acceptance_architecture.md` (section below)'s instrumentation conventions present and exporting to the (now-restored, see that document) observability stack |
| Data integrity | `database_architecture.md`/`database_architecture.md` (section "Merged record: PostgreSQL Trigger and Function Preservation")'s fidelity requirements verified |

**A service is not migration-ready simply because it compiles** — per the brief's explicit instruction, restated here as the organizing principle of this entire document.


---

### Merged record: Performance and Capacity Requirements

> **Former file:** `docs/architecture/rust-target/performance_and_capacity_requirements.md` (last modified 2026-11-13, SHA-256 `af3ca29621ec6af8…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Section 14 of the design brief. **The single most important caveat in this document, stated once and applying to every number below**: every runtime/performance observation across Phases 1-3 describes a disposable sandbox environment proven to carry near-zero real traffic (AUDIT-VERIFIED, Phase 3 §1 — simultaneous container restart, zero business-table rows, Caddy unable to complete TLS for the real domains while the real domains were independently confirmed live elsewhere). **No capacity target in this document is derived from real production load, because no phase of this audit had access to real production load.** Every target below is explicitly labeled PROVISIONAL and requires benchmark validation against real traffic (or a deliberately realistic load test) before being trusted for a production capacity decision.

#### 1. What real, usable baseline data does exist

| Source | What it measured | Usability |
|---|---|---|
| `loadtest/pprof_profiles/` | ws-gateway connection scaling at 0/500/1500/2400 simulated connections — real Go heap/goroutine/allocs profiles, real `docker stats` captures (AUDIT-VERIFIED, Phase 3 §9, confirmed these are pre-existing repo files, not fabricated) | **Usable as a genuine baseline** for ws-gateway's broadcast-mode connection-scaling target — this is the one piece of load-test evidence in the whole system that is not sandbox-idle-state data, since it was generated by deliberately driving load against the service, not by observing whatever traffic happened to exist |
| `0042_outbox_wakeup_and_backoff.sql`'s own migration comment | A dated, real measurement: pre-trigger outbox-to-Kafka poll-only latency, p50 159ms / p95 425ms / max 482ms, measured 2026-10-23 (AUDIT-VERIFIED, Phase 5 §11) | Usable as the regression baseline for `outbox_and_background_jobs.md`'s latency criterion |
| Everything else (Postgres cache-hit ratios, connection counts, Kafka topic traffic, container resource snapshots) | Single-point-in-time sandbox observations at near-zero load | **Not usable for capacity planning** — useful only as evidence that the inspected instance was idle, which is itself the finding, not a performance number to target |

#### 2. Per-service provisional targets

| Service | Target dimension | Provisional target | Basis | Validation required |
|---|---|---|---|---|
| ws-gateway | Concurrent WebSocket connections per pod | Match or exceed the existing broadcast-mode pprof baseline at 2400 connections without the 512-buffer-size OOM behavior the 64-slot buffer was specifically sized to avoid | `loadtest/pprof_profiles/` | Re-run `loadtest/k6/websockets.js` against the Rust implementation, same tiers |
| ws-gateway | Per-connection memory | Must not regress past whatever the Go implementation's 64-slot-buffer-at-2400-connections profile shows | Same | Direct profile comparison (Rust's `tokio::sync::mpsc` per-slot cost differs from Go's channel internals — must be measured, not assumed identical, per `websocket_realtime_architecture.md` §4) |
| messaging-svc (outbox) | Outbox-to-Kafka latency | p95 ≤ 425ms (the documented pre-trigger baseline) even without a `LISTEN/NOTIFY` consumer; near-zero if one is implemented | Migration comment's dated measurement | Load test measuring p50/p95/max under realistic outbox-insert volume |
| All RLS-protected services | Per-request `SET LOCAL` overhead | Not yet measured anywhere — PROVISIONAL assumption: negligible (one extra statement per transaction), to be confirmed | None — ASSUMPTION | Microbenchmark during `bliss-db`'s implementation, before the first RLS-protected service's Rust port ships |
| Postgres connection pools | Pool size per service | Provisional starting point: mirror current per-service connection counts (observed 44 total across all 9 databases at 22% of `max_connections=200` in the sandbox) — **explicitly not a load-tested ceiling** | Phase 2 §4b (sandbox observation) | Must be re-derived from real traffic once available, not carried forward as a final number |
| Kafka consumer concurrency | Per-pod consumer parallelism | Match existing per-pod/per-group configuration (`TOPIC_PARTITIONS=12`, `NOTIFICATION_PARTITIONS=200`, provisioned with headroom per the existing comment) | AUDIT-VERIFIED, Phase 1 §7 | No change needed unless routed mode activates, at which point `delivery-svc`'s replica count becomes the relevant parallelism knob |
| Redis connection pools | Per-service pool size | Provisional: mirror current per-service client configuration (not individually extracted in any phase — OPEN) | ASSUMPTION | Confirm actual current pool sizes during each service's migration gate before setting a Rust-side default |

#### 3. What this document explicitly refuses to do

It does not invent a benchmark result for anything not listed in §1 as real data. It does not optimize for theoretical Rust performance (e.g. claiming "Rust will be N% faster than Python/Go" for any service) — no such comparison is possible without real before/after measurement, and none is asserted here. Every "provisional" tag above is a flag for a specific validation step, not a confidence rating to be read as "probably fine."

#### 4. Recommended immediate action, independent of language

Restoring the observability stack (currently defined in `docker-compose.prod.yml` but excluded from the deploy allowlist by design — AUDIT-VERIFIED, Phase 2 §9 BW2-02) and enabling `pg_stat_statements` (confirmed not installed, AUDIT-VERIFIED Phase 2 §4b) are **prerequisites for ever having real performance data to validate any target in this document against** — see `observability_architecture.md`. This is not a Rust-migration task, but this migration cannot be validated against real capacity targets until it is done.


---

### Merged record: Observability and Operability Architecture

> **Former file:** `docs/architecture/rust-target/observability_architecture.md` (last modified 2026-11-13, SHA-256 `4be7627bc6a4e3e9…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Section 18 of the design brief. Instrumentation conventions only — production infrastructure/deployment of the observability stack itself is out of scope per brief §3.4 (this document specifies application-level requirements; it does not investigate or design production monitoring deployment).

#### 1. Current state — not assumed fully operational (AUDIT-VERIFIED, must be stated plainly)

The current system is instrumented in code (every service imports a `metrics`/`tracing`-equivalent module; `shared/tracing`, `shared/logging_setup` exist; ws-gateway alone has a 932-line `metrics.go`) but **the observability stack itself (`otel-collector`, `prometheus`, `pushgateway`, `postgres-exporter`, `redis-exporter`, `kafka-exporter`, `cadvisor`, `alertmanager`, `tempo`, `loki`, `grafana`) is defined in `docker-compose.prod.yml` with no Compose `profiles:` gate but was confirmed NOT running on the inspected host** (Phase 1 BW-06). Root cause (AUDIT-VERIFIED, Phase 2 §9 BW2-02): `Makefile:358-365`'s `DEPLOY_CORE_SERVICES` allowlist deliberately excludes these 11 containers from the automated `make prod-deploy` target; standing them up requires a separate, manual step that has never been run (or was run once and torn down) on the inspected host. Additionally, `pg_stat_statements` is not installed on the inspected Postgres instance (Phase 2 §4b) — per-query latency data is unavailable even read-only, independent of whether Prometheus/Grafana are ever turned back on.

**This is not a Rust-migration-caused gap and this migration does not fix it by itself** — a Rust rewrite does not plug in an unplugged Prometheus (AUDIT-VERIFIED conclusion, Phase 1 §20/§Final assessment). It is listed here because `performance_and_capacity_requirements.md`'s provisional targets cannot be validated without it, and because this migration's own Rust services should emit telemetry in a form this stack (once restored) can actually consume.

#### 2. Target instrumentation conventions (DESIGN-DECISION, implemented via `bliss-observability`)

| Concern | Convention |
|---|---|
| Structured logging | `tracing` + `tracing-subscriber` JSON formatter; every log line includes `service`, `request_id`, `org_id` (where applicable), `trace_id`/`span_id` |
| Distributed tracing | `tracing-opentelemetry`, exporting OTLP to the same `otel-collector` target the existing compose file already defines — no new collector endpoint introduced |
| Metrics | `metrics` crate + Prometheus exporter, targeting the existing `pushgateway`/`prometheus` scrape convention |
| Correlation IDs | `X-Request-Id` propagated end-to-end, matching the existing cross-stack `authDiag`/`X-Request-Id` correlation convention already used to debug BW2-03 (AUDIT-VERIFIED, Phase 2 §6/§7) — a Rust service must accept and propagate an inbound `X-Request-Id`, generating one only if absent, exactly as the current convention implies |
| Error classification | Every `AppError` variant (`error_handling_and_reliability.md`) is tagged for metrics purposes (error category, retryable y/n) so dashboards can distinguish client errors from genuine incidents |
| Audit events | `bliss-audit`'s `write_audit` calls are themselves traced (span per audit write) so a slow or failing audit write is independently visible, not hidden inside whatever request triggered it |

#### 3. Required per-service metrics (minimum set, DESIGN-DECISION)

- Request latency (p50/p95/p99), by route.
- Database query latency, by query/operation name (directly answers the `pg_stat_statements`-shaped gap at the application layer, independent of whether that extension is ever enabled).
- Kafka consumer lag, by topic/partition, per consumer group — directly relevant given the one real anomaly any phase found (`routing.events.v1`'s self-consumption lag, fully root-caused as a correctly-logged non-issue, Phase 3 §7) was only visible because someone looked at consumer-group state manually; this should be a first-class metric, not something found by manual inspection.
- Redis latency and connection-pool saturation.
- WebSocket connection counts, live per-pod (ws-gateway) — directly needed to validate `performance_and_capacity_requirements.md`'s connection-scaling targets.
- Backpressure/shed events — a counter for every time ws-gateway's 64-slot buffer sheds a connection, so the 512→64 incident class is visible in metrics the moment it starts recurring, not discovered again by a production OOM.
- Queue depth — outbox table backlog (`bliss-outbox`'s own unpublished-row count), per service.
- Worker failures and retry counts — per background job (§`outbox_and_background_jobs.md`).
- Authentication failures (by reason: expired, bad signature, unknown kid, missing claim) and authorization failures (stale authz-version, insufficient role) — separately counted, since conflating them would hide exactly the kind of JWKS-fetch-flood/kid-miss-flood scenario `authentication_and_authorization_architecture.md` §1 is designed to defend against.

#### 4. What this document does not do

It does not investigate production infrastructure, DNS, TLS, or deployment topology (explicitly out of scope, brief §3.4). It does not design a new production monitoring deployment — the existing `docker-compose.prod.yml` definitions for the observability stack are assumed adequate once actually deployed; this document specifies what Rust services must emit into that stack, not how the stack itself gets turned on (that is the deploy-tooling fix named in Phase 2 §9, independent of this migration).


---

### Merged record: Error Handling and Service Reliability

> **Former file:** `docs/architecture/rust-target/error_handling_and_reliability.md` (last modified 2026-11-13, SHA-256 `e3bd4f669b3f99f7…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Section 13 of the design brief.

#### 1. Unified error model (`bliss-error` crate)

One closed `enum AppError` per the categories below, each mapping to a fixed, machine-readable `code` string and HTTP status — never raw internal exception/library text in a client-visible response (this directly closes BW2-04, AUDIT-VERIFIED: Go's existing `jwtauth.go` builds error JSON by raw string concatenation and inlines `err.Error()` on the authz-reject path, a real, standalone bug where a `"` or `\` in the error text produces invalid JSON).

| Category | Example | HTTP status | Retryable? |
|---|---|---|---|
| Domain error | "org already has an active owner transfer in progress" | 409/422 (per-route, preserved from existing behavior) | No |
| Validation error | Malformed request body | 400 | No |
| Authentication error | Missing/invalid/expired JWT | 401 | No (client must re-authenticate) |
| Authorization error | Valid JWT, insufficient role/stale authz-version | 403 | No |
| Database error | Constraint violation, connection failure | 500 (constraint violations may map to 409/422 per-route) | Connection failures: yes, with backoff; constraint violations: no |
| External provider error | Razorpay/OAuth provider timeout or rejection | 502/504 | Timeouts: yes, bounded; rejections: no |
| Timeout error | Request exceeded its budget | 504 | Depends on idempotency of the underlying operation |
| Retryable error | Transient Redis/Kafka unavailability | 503 | Yes |
| Non-retryable error | Malformed ciphertext, crypto-shredded key | 500 (fails closed, never returns partial data) | No |
| Rate-limit error | Over the configured limit | 429 | Yes, after `Retry-After` |
| Internal error | Unclassified | 500 | No — logged with full internal detail server-side, never exposed to the client |

**Preserve existing public API error responses**: for every route brought to contract depth, the Rust port's error response body must match the existing shape exactly (or the difference is deliberate and documented in that route's migration-gate record) — this is `api_compatibility_architecture.md` §4's error-format row, restated here as the implementation-level contract `bliss-error` exists to enforce uniformly.

#### 2. Request cancellation, timeout budgets, retry policy

- Every outbound call (database, Redis, Kafka, internal HTTP, external provider) carries an explicit timeout, matching the existing deliberate-bulkhead pattern already found in the Go crypto client (`KMSKEKProvider`'s 5-second HTTP client timeout, AUDIT-VERIFIED) — ported as the house default for `bliss-crypto`'s Vault client, and as an explicit, per-call-site decision elsewhere (not a single global timeout that fails to account for different operations' different legitimate durations).
- Retry policy: **no retries on non-idempotent financial or database operations** (explicit brief instruction, directly relevant to billing-svc's purchase/webhook/reconciliation paths — AUDIT-VERIFIED, Phase 1 §17 flags this exact risk: "a subtle Rust-port bug causes financial harm, not a crash"). Retries are permitted only for operations proven idempotent (by an idempotency key, a `consumed_events` check, or a naturally-idempotent operation like doc-converter's file conversion).
- Circuit breaking: not introduced as a new system-wide mechanism — the existing bulkhead pattern (small bounded connection pools against slow/unreliable external dependencies, e.g. Vault Transit) already achieves the practical goal (an unreliable dependency cannot cascade into a full outage) without the added complexity of a general circuit-breaker library. Justified only per-dependency if a specific failure mode is found during implementation that the bulkhead pattern alone doesn't address.

#### 3. Graceful shutdown and connection draining

Every Rust service implements an explicit shutdown sequence: stop accepting new connections/requests, drain in-flight work up to a bounded timeout, then exit. For ws-gateway specifically, this means `hub.CloseAll()`'s equivalent — close every live WebSocket connection cleanly so clients reconnect elsewhere rather than being dropped abruptly (AUDIT-VERIFIED existing behavior, Phase 1 §14) — ported exactly, not redesigned.

#### 4. Background-job cancellation, worker recovery, idempotent processing

- Every `bliss-outbox` poller and Kafka consumer task responds to the shared shutdown signal, finishing its current message/batch before exiting rather than being killed mid-write (preventing a half-written outbox row or a partially-processed Kafka message).
- Worker recovery: a crashed/restarted worker resumes from the `consumed_events`/idempotency-key table state exactly as today — no new recovery mechanism is introduced; the existing one is ported.
- Idempotent processing: every Kafka consumer's handler must be safe to re-run for the same message (covering at-least-once delivery, which Kafka itself provides) — enforced by the `consumed_events` check inside the same transaction as the business effect, per `outbox_and_background_jobs.md` §3.

#### 5. What this document deliberately does not do

It does not add retries, circuit breakers, or new resilience mechanisms to paths that don't need them today — matching the brief's explicit caution against indiscriminate resilience engineering. Every mechanism above either ports an existing, working pattern or is justified by a specific, named risk (billing-svc's financial-correctness sensitivity; the Vault Transit bulkhead's already-proven rationale).
