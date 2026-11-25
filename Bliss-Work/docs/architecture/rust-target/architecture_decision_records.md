# Architecture Decision Records

All ADRs below are **PROPOSED** unless marked otherwise — none is marked ACCEPTED where it depends on an owner decision not yet made. Evidence references point to the supporting document rather than repeating its content.

---

## ADR-01: Overall service architecture — independent Rust services per existing boundary

- **Status**: PROPOSED
- **Context**: 13 backend services, 9 physically separate databases, strict no-cross-service-DB-access pattern (AUDIT-VERIFIED, Phase 2 §4a).
- **Problem**: how should Rust services be organized relative to the existing service boundaries?
- **Requirements**: preserve database ownership; support incremental, service-by-service migration; avoid unnecessary microservices or consolidation.
- **Alternatives**: modular monolith; full consolidation; independent services (chosen).
- **Decision**: one independent, deployable Rust binary per existing service, sharing common library crates.
- **Reasons**: matches verified current topology exactly; enables incremental migration by construction.
- **Trade-offs**: more deployable units to operate than a monolith; mitigated by this already being today's operational model.
- **Security impact**: preserves RLS/trigger isolation per database.
- **Performance impact**: neutral — current topology's performance characteristics are inherited, not changed.
- **Compatibility impact**: none — external contracts unaffected by this internal decision.
- **Migration impact**: enables per-service migration sequencing (`service_migration_sequence.csv`).
- **Risks**: none beyond what the current architecture already carries.
- **Reversal cost**: low — no implementation exists yet to reverse.
- **Owner approval required**: no — this is an architecture-internal decision with no behavior-visible consequence.
- **Evidence**: `service_boundary_design.md`, Phase 1 §8, Phase 2 §4a.

## ADR-02: Tokio as the async runtime

- **Status**: PROPOSED. See `rust_technology_stack.md` §1 for full comparison. Reasons: ecosystem breadth across every other required crate. Trade-offs: none material found. Security/performance/compatibility impact: none directly. Reversal cost: high once services exist (runtime choice is pervasive) — this is why it is decided now, at the architecture stage. Owner approval: no.

## ADR-03: Axum as the HTTP framework

- **Status**: PROPOSED. See `rust_technology_stack.md` §2. Reasons: `tower` ecosystem fit, native WebSocket support avoiding a second framework for ws-gateway. Alternatives: Actix Web (actor-model middleware, rejected for ceremony mismatch with FastAPI-dependency-shaped ports). Reversal cost: medium (per-service, not workspace-wide, since each service is its own crate) — lower risk than ADR-02.

## ADR-04: SQLx as the database access layer

- **Status**: PROPOSED. See `rust_technology_stack.md` §3. **Security impact: HIGH** — this is the decision that determines whether per-request RLS context (`rls_and_tenant_isolation_design.md`) can be guaranteed. Alternatives: Diesel, SeaORM — both rejected specifically because their higher-level abstractions make uniform enforcement of "SET LOCAL as literally the transaction's first statement" structurally harder across every generated query path. Reversal cost: high per-service once query code exists. Owner approval: no, but this ADR's reasoning must be reviewed by whoever owns database-access-layer security review before the first RLS-protected service's Rust port begins.

## ADR-05: fred as the Redis client

- **Status**: PROPOSED. See `rust_technology_stack.md` §4. Compatibility impact: none — key/channel-string compatibility is a contract requirement independent of client library choice (`redis_architecture.md` §1). Reversal cost: low-medium.

## ADR-06: rust-rdkafka as the Kafka client

- **Status**: IMPLEMENTED in shared `bliss-kafka` foundation. See `rust_technology_stack.md` §5. Trade-off: depends on `librdkafka` (a C library) rather than a pure-Rust implementation — accepted for stronger rebalance/consumer-group correctness guarantees, directly relevant to the untested routed-mode rebalance interaction (`websocket_realtime_architecture.md` §3). Sticky-relay real-broker parity must be rerun after the client replacement. Reversal cost: medium.

## ADR-07: Axum-native WebSocket (tokio-tungstenite) for ws-gateway

- **Status**: PROPOSED. See `rust_technology_stack.md` §6 and `websocket_realtime_architecture.md` for the invariants that are the actual risk (not the framework choice). Reasons: no second framework needed beyond ADR-03. Risks: the framework choice is low-risk; the invariant-porting is high-risk and is tracked separately, not by this ADR.

## ADR-08: Canonical authentication architecture (closing existing cross-language divergences, not replicating either side)

- **Status**: PROPOSED. See `authentication_and_authorization_architecture.md` §1. Security impact: HIGH — closes BW2-04 (JSON-escaping bug), BW2-05 (unconfirmed kid-flood parity, addressed by porting Python's confirmed design), the `iat`/`roles`-handling divergences. Compatibility impact: none for currently-valid tokens (tightening applies going forward only, §2 of that document). Owner approval required: **YES for the audience-validation decision specifically** (whether `aud` becomes required or stays intentionally unchecked) — see `open_decisions_and_blockers.md`.

## ADR-09: Cryptographic abstraction — reproduce the existing, now-confirmed-compatible envelope format

- **Status**: PROPOSED. See `cryptography_and_key_management.md`. Evidence: this phase's discovery of `services/messaging-svc/internal/crypto` and its committed interop-vector tests, providing static (not yet dynamic) proof of Python/Go byte compatibility. Decision: Rust reproduces the identical format via `aes-gcm`+`argon2` crates, verified against the same shared hex vectors as a third-language interop test. Risk: dynamic (executed) verification has not occurred in any environment this phase could reach (no Go/Rust toolchain present) — flagged as a bounded, cheap prerequisite, not an open design question.

## ADR-10: Shared Rust workspace with one crate per cross-cutting concern

- **Status**: PROPOSED. See `cargo_workspace_design.md`. Reasons: directly closes BW-05 (duplicated Python/Go security packages) by consolidating to one implementation per concern instead of adding a third. Risk: a god-crate anti-pattern if boundaries aren't respected — mitigated by the explicit no-cycles dependency graph in that document.

## ADR-11: Database and RLS preservation — Postgres triggers/RLS stay in Postgres, unconditionally

- **Status**: PROPOSED. See `postgres_trigger_preservation.md`, `rls_and_tenant_isolation_design.md`. **Security impact: the highest of any ADR in this set** — reversing this decision (reimplementing triggers/RLS in Rust application code) would require independently reproducing every invariant currently guaranteed by Postgres itself, with no corresponding benefit. Reversal cost: very high (would require a full security re-review per mechanism). Owner approval: no — this is the brief's own explicit, non-negotiable instruction, not a discretionary choice.

## ADR-12: API compatibility strategy — compatibility-first, verified against `packages/shared`

- **Status**: PROPOSED. See `api_compatibility_architecture.md`, `frontend_compatibility_strategy.md`. No frontend rewrite required. Contract-closure is a per-route, per-service gate requirement, not a system-wide blocker.

## ADR-13: Event compatibility strategy — bidirectional mixed-fleet compatibility per topic, no schema registry

- **Status**: PROPOSED. See `kafka_event_architecture.md` §2/§4. Alternatives considered: schema registry (rejected — unjustified added infrastructure for 11 topics with no evidence of an evolution-tooling gap that justifies it).

## ADR-14: Realtime backpressure — port the existing 64-slot shed-and-replay design exactly

- **Status**: PROPOSED. See `websocket_realtime_architecture.md` §1/§4. **This is the ADR most likely to be silently violated by an implementation team "improving" the buffer size without re-running the load test that produced the original number** — flagged explicitly as a review checkpoint for `rust_architecture_risk_register.csv`.

## ADR-15: Migration strategy — strangler pattern, service-by-service, mixed-fleet operation, no big-bang cutover

- **Status**: PROPOSED. See `mixed_fleet_and_rollback_strategy.md`, `service_migration_sequence.csv`. Alternatives considered: shadow comparison (recommended as a **supplementary** technique for auth-svc/billing-svc specifically, not the primary strategy); traffic splitting at the application-routing boundary (used where the existing edge, Caddy, already supports it — not a new routing layer).

## ADR-16: GraphQL gateway disposition — retain as Node/TS, not migrated in this wave

- **Status**: PROPOSED. See `graphql_gateway_disposition.md`. Not a permanent exclusion.

## ADR-17: region-bridge disposition — owner decision required, migrate-or-retire

- **Status**: DEFERRED (requires OWNER-DECISION). See `open_decisions_and_blockers.md`. Zero production risk either way since not currently deployed (AUDIT-VERIFIED, Phase 1 §3).

## ADR-18: billing-svc tenant-isolation decision handling — D-01 is a precondition, not ported silently either direction

- **Status**: DEFERRED (requires OWNER-DECISION — D-01). See `rls_and_tenant_isolation_design.md` §3, `open_decisions_and_blockers.md`. This ADR is explicitly not marked ACCEPTED precisely because accepting it would mean choosing option A, B, or C on the owner's behalf, which this phase is not authorized to do.

---

No ADR above is marked ACCEPTED where it depends on an owner decision (ADR-08's audience-validation sub-decision, ADR-17, ADR-18). Every other ADR is PROPOSED, reflecting that this phase is architecture design, not implementation authorization — per the brief's own instruction, a PROPOSED status here does not itself authorize writing the corresponding Rust code.
