# Testing and Acceptance Architecture

Section 17 of the design brief.

## 1. Test layers

| Layer | Purpose | Tooling |
|---|---|---|
| Unit tests | Pure business logic, no I/O | Rust's built-in `#[test]`, per crate |
| Domain tests | Business-rule correctness within one service | `#[tokio::test]` against an in-memory or test-database fixture |
| API contract tests | Request/response shape matches the documented contract (`api_compatibility_architecture.md`) | `bliss-contracts` DTOs + snapshot-style assertion against recorded existing-implementation responses |
| Database integration tests | Query correctness against a real Postgres instance | `sqlx::test` macro (spins up a transaction per test, auto-rolled-back) against a disposable test database — never the shared/sandbox/production instance |
| RLS isolation tests | Fail-closed + cross-org-isolation behavior (`rls_and_tenant_isolation_design.md` §2) | Dedicated integration tests per RLS-protected service, part of that service's migration gate item 4 |
| Trigger invariant tests | Each owner-guard/authz-bump/audit-chain trigger still rejects what it should | Dedicated integration tests attempting each documented violation (clear an owner, remove the current owner's admin role, disable the current owner's MFA) and asserting rejection |
| Redis compatibility tests | A Python/Go-written key is correctly read by Rust, and vice versa | Disposable test Redis instance, never the shared production keyspace (`cross_language_test_requirements.md`'s proposal, adopted here) |
| Kafka compatibility tests | Bidirectional mixed-fleet compatibility per topic (`mixed_fleet_and_rollback_strategy.md` §4) | A Rust consumer joining the same group as an existing consumer handles an existing-producer message without error, and vice versa |
| WebSocket concurrency tests | The full invariant checklist in `websocket_realtime_architecture.md` §1 | The existing 46-file Go test suite's scenarios, translated to Rust |
| Cryptographic interoperability tests | Byte-for-byte parity across Python/Go/Rust | The existing `crypto_interop_vectors_test.go`/`test_crypto_interop_vectors.py` pair, extended with a third Rust file against the identical hex constants (`cryptography_and_key_management.md` §4) |
| JWT/JWKS parity tests | Identical accept/reject outcomes across all three languages for a fixed fixture set | The fixture set proposed in `cross_language_test_requirements.md` (valid; expired; `exp:0`; missing `iat`; non-array `roles`; unknown `kid`; wrong issuer) |
| End-to-end business workflow tests | A full workflow (e.g. session refresh and revocation, Workflow #3) behaves identically end-to-end | Existing `e2e` CI job (AUDIT-VERIFIED, `ci.yml`), extended to run against a Rust-containing mixed fleet |
| Performance tests | Capacity targets are met — see `performance_and_capacity_requirements.md` | `loadtest/` harness, reused and extended (not replaced) |
| Fault-injection tests | Node failure, Kafka rebalance, Redis unavailability all fail closed/recover correctly | New tests, specifically required for ws-gateway's routed mode (`websocket_realtime_architecture.md` §6) and for `bliss-crypto`'s `ErrUnavailable` classification |
| Frontend compatibility tests | `packages/shared`'s existing test suite (e.g. `WsClient.replay.test.ts`) passes unmodified against the Rust implementation | Existing frontend test tooling, run against the Rust service instead of its predecessor |

## 2. Cross-language parity fixtures (brief §17.2)

| Parity pair | Fixture status | Action required |
|---|---|---|
| Python ↔ Rust JWT | Proposed, not built (`cross_language_test_requirements.md`) | Build before any Rust JWT verifier is written |
| Go ↔ Rust JWT | Same fixture set as above, run against all three | Same |
| Python ↔ Rust encryption | **Fixtures already exist** (`crypto_interop_vectors_test.go`/`test_crypto_interop_vectors.py`) — this phase's new finding | Add a third Rust file against the identical constants; execute all three (none has been executed yet — no toolchain in this environment) |
| Go ↔ Rust encryption | Same fixtures as above | Same |
| Existing ↔ Rust API contracts | Per-route, built as each route reaches contract depth (`api_compatibility_architecture.md` §3) | Ongoing, per migration gate |
| Existing ↔ Rust Kafka events | Per-topic, built as each topic's schema is documented (`kafka_event_architecture.md` §2) | Ongoing, per migration gate |
| Existing ↔ Rust WebSocket clients | `packages/shared`'s existing `WsClient.replay.test.ts` and any other existing frontend WS test | Run against the Rust ws-gateway before considering that port complete |
| Existing ↔ Rust Redis contracts | Disposable-instance key/value read/write test for every must-stay-identical key family in `redis_architecture.md` §1 | Build as part of each affected service's migration gate |

## 3. Regression acceptance — starting point is `rust_acceptance_criteria.csv`, not a vague "all tests pass"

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

## 4. Architecture quality gates

| Gate | Definition of done |
|---|---|
| Security | Every item in `authentication_and_authorization_architecture.md`/`cryptography_and_key_management.md`/`audit_integrity_architecture.md` verified per that service's migration gate |
| Correctness | Business-rule and domain tests pass; no known-regression carried forward silently |
| Compatibility | `api_compatibility_architecture.md`/`frontend_compatibility_strategy.md`'s per-route/per-client verification complete for that service |
| Performance | `performance_and_capacity_requirements.md`'s provisional targets met, or explicitly re-baselined with real data and re-measured |
| Reliability | `error_handling_and_reliability.md`'s graceful-shutdown/retry/idempotency requirements verified |
| Maintainability | Code review confirms no circular crate dependencies (`cargo_workspace_design.md` §4), no service-specific logic leaked into a shared crate |
| Observability | `observability_architecture.md`'s instrumentation conventions present and exporting to the (now-restored, see that document) observability stack |
| Data integrity | `database_architecture.md`/`postgres_trigger_preservation.md`'s fidelity requirements verified |

**A service is not migration-ready simply because it compiles** — per the brief's explicit instruction, restated here as the organizing principle of this entire document.
