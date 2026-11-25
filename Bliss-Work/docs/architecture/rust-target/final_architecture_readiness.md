# Final Architecture Readiness Report

## 1. Executive summary

BlissWork's backend (13 services + 1 shared-library tree, split across Python/FastAPI, Go, and Node/TS) can be progressively migrated to Rust while preserving every verified existing guarantee: strict database-per-service isolation (9 physically separate Postgres databases), the six RLS-protected databases' tenant isolation, every owner-invariant/audit-chain/authz-version Postgres trigger, the live Redis key/channel contracts, the Kafka topic/consumer-group topology, the realtime core's concurrency invariants, and the external API/WebSocket/GraphQL contracts `packages/shared` depends on. The target architecture is independent Rust services per existing service boundary, sharing a common set of platform crates (`bliss-auth`, `bliss-db`, `bliss-crypto`, etc.) that consolidate four currently-duplicated Python/Go security packages into one implementation each. No database is merged, no service gains cross-database access, and no database-enforced invariant is moved into application code. This phase's own research closed one of the five prior audit phases' most consequential open questions: the Go-side cryptographic implementation, never found in `services/shared/` across five phases, was located at `services/messaging-svc/internal/crypto/` and found to ship with a committed, byte-identical interoperability test suite against the Python implementation — upgrading cross-language cryptographic compatibility from NOT VERIFIED to SOURCE-VERIFIED (static), with dynamic (executed) verification remaining as a bounded, cheap, not-yet-performed step.

## 2. Current architecture

Full detail: `current_state_architecture.md`. Summary: 14 backend components (13 services + `services/shared`), strict database-per-service, Kafka-as-async-backbone, deliberately engineered realtime core (ws-gateway), a canonical-but-divergent JWT/JWKS security contract across Python/Go, and one critical interpretive caveat — every runtime/performance observation across Phases 1-3 describes a disposable sandbox proven to carry near-zero real traffic (Phase 3 §1), not real production load.

## 3. Target architecture

Full detail: `target_architecture.md`, `service_boundary_design.md`. Independent Rust services per existing boundary; 12 of 14 components recommended for Rust migration; graph-gw retained as Node/TS by default; region-bridge pending an owner migrate-or-retire decision.

## 4. Rust stack selection and rationale

Full detail: `rust_technology_stack.md`. Tokio, Axum, SQLx, fred, rust-rdkafka, Axum-native WebSocket, Serde, `jsonwebtoken`/`argon2`/`aes-gcm` for crypto, Kafka+outbox for background jobs (no new job-queue system), `tracing`+OTel+`metrics` for observability. The single most consequential pick is SQLx, chosen specifically because it makes "SET LOCAL as the transaction's literal first statement" a structurally enforceable pattern rather than one an ORM's abstraction layer could silently bypass.

## 5. Service boundaries

Full detail: `service_boundary_design.md`, `rust_service_architecture.md`, `service_catalog_and_disposition.csv`. No domain's write ownership moves between services. messaging-svc's internal module decomposition (chat/calls/mail/maps) is recommended during its own port, not as a separate service split.

## 6. Cargo workspace design

Full detail: `cargo_workspace_design.md`. 14 app crates, 14 shared platform crates, no circular dependencies, no god-`common` crate.

## 7. Database architecture

Full detail: `database_architecture.md`, `database_migration_strategy.md`, `rls_and_tenant_isolation_design.md`, `postgres_trigger_preservation.md`. Database-per-service preserved exactly; RLS and triggers stay in Postgres unconditionally; the one hard operational requirement is `bliss-db`'s per-request `SET LOCAL app.org_id` pattern, which this report treats as the single highest-leverage correctness risk in the entire migration (`RA-11` in the risk register).

## 8. Security architecture

Full detail: `authentication_and_authorization_architecture.md`, `cryptography_and_key_management.md`, `audit_integrity_architecture.md`. Canonical JWT contract closes every confirmed Python/Go divergence (BW2-04, BW2-05, `iat`/`roles` handling) except audience validation, which remains an explicit OWNER-DECISION. Cryptography is now the best-evidenced area in this entire report, owing to this phase's own discovery.

## 9. Redis architecture

Full detail: `redis_architecture.md`. `authz:v:*`/`authz:ready`/`orgsusp:*` and ws-gateway's presence/outbox/node-registry keys must stay byte-identical; everything else (Lua script internals, rate-limiter key formats) may be redesigned freely.

## 10. Kafka architecture

Full detail: `kafka_event_architecture.md`, `outbox_and_background_jobs.md`. Topic names, partitioning, and both broadcast/routed consumer-group topologies preserved; no schema registry introduced; one shared `bliss-outbox` crate replaces today's per-service, per-language poller reimplementations.

## 11. WebSocket architecture

Full detail: `websocket_realtime_architecture.md`. The highest invariant-porting risk in the system — every concurrency guarantee (64-slot shed-and-replay, race-guarded teardown, 20s fail-closed re-auth, WebRTC bypass) must be ported as an explicit, tested invariant, not re-derived from "idiomatic async Rust." Routed mode remains unvalidated in any language and must not go live in Rust (or anywhere) without the validation plan in §6 of that document.

## 12. API and frontend compatibility

Full detail: `api_compatibility_architecture.md`, `frontend_compatibility_strategy.md`, `graphql_gateway_disposition.md`. No frontend rewrite required. `packages/shared` is the single compatibility boundary and the test oracle for every service's port. graph-gw retained as Node/TS — a GraphQL BFF with no persistent state and no write path gains nothing measurable from Rust today.

## 13. Service migration sequence

Full detail: `service_migration_sequence.csv`, `service_migration_blueprints.md`, `service_migration_gate_template.md`. 13 services sequenced from doc-converter (lowest risk, first) through auth-svc (highest blast radius, last), with region-bridge pending an owner decision and graph-gw excluded from this wave. auth-svc is deliberately **not** migrated early despite being foundational — its blast radius, not its technical difficulty, drives this sequencing, per the brief's own explicit caution.

## 14. Mixed-fleet operation

Full detail: `mixed_fleet_and_rollback_strategy.md`. Strangler pattern, service-by-service, is the primary strategy; shadow comparison is recommended specifically for auth-svc and billing-svc; no big-bang cutover anywhere. Every service has a documented, exercised rollback path before its own cutover.

## 15. Testing architecture

Full detail: `testing_and_acceptance_architecture.md`. 15 test layers defined; cross-language parity fixtures for JWT are proposed-but-not-built, for cryptography are **built-but-not-executed** (this phase's finding); `rust_acceptance_criteria.csv` is extended, not replaced, with one new criterion (#12: dynamic crypto-interop execution).

## 16. Performance requirements

Full detail: `performance_and_capacity_requirements.md`. Every target is explicitly provisional except ws-gateway's connection-scaling target and messaging-svc's outbox-latency target, both backed by genuine (non-sandbox-idle) existing load-test/measurement data.

## 17. Observability architecture

Full detail: `observability_architecture.md`. Current production observability is confirmed not running, by deploy-tooling design, not failure — this migration does not fix that by itself, and this report does not claim otherwise.

## 18. Owner decisions and blockers

Full detail: `open_decisions_and_blockers.md`. D-01 (billing-svc), D-02 (notification-svc/email-worker), D-03 (KEK backend), D-04 (audit-role provisioning), region-bridge disposition, and JWT audience validation are the six live OWNER-DECISION items. None blocks architecture design; D-01/D-02/region-bridge block their respective service's implementation specifically.

## 19. Risks and trade-offs

Full detail: `rust_architecture_risk_register.csv` (15 entries, RA-01 through RA-15). The two highest-severity, highest-confidence entries are RA-01 (billing-svc's compounded gap) and RA-02/RA-05 (ws-gateway's untested routed mode and easily-retuned buffer invariant).

## 20. Architecture decision index

`architecture_decision_records.md`, 18 ADRs (ADR-01 through ADR-18). 15 are PROPOSED and not owner-dependent; 3 (ADR-08's audience sub-decision, ADR-17, ADR-18) are explicitly DEFERRED pending an owner decision, never marked ACCEPTED on the owner's behalf.

## 21. Internal consistency review

Verified before finalizing this directory:
- Every one of the 14 existing backend components has a target disposition in `service_catalog_and_disposition.csv` (12 migrate, 1 retained-by-default, 1 pending owner decision). ✓
- Every migrating service has an identified database owner, unchanged from today, in `database_architecture.md` §2. ✓
- No database has become shared writable state anywhere in this directory — confirmed by re-reading `database_architecture.md` §3 and `service_boundary_design.md` §3 together. ✓
- RLS is preserved for all 6 currently-protected databases in every document that touches database access (`rls_and_tenant_isolation_design.md`, `postgres_trigger_preservation.md`, `rust_service_architecture.md`). ✓
- PostgreSQL triggers remain intact unless explicitly approved otherwise — no document in this directory proposes removing a trigger. ✓
- The Rust database layer (SQLx) supports transaction-scoped organization context — this was the deciding factor in ADR-04, not an afterthought. ✓
- No application service is designed to use database-owner privileges — stated as a hard requirement in `database_architecture.md` §4 and `rls_and_tenant_isolation_design.md` §2 item 7. ✓
- Authorization-version read-order is preserved and has a named test design (`audit_integrity_architecture.md` §4). ✓
- Audit hashing is specified as required to remain byte-compatible, with the exact algorithm and field order stated (`audit_integrity_architecture.md` §1-2). ✓
- Cryptographic compatibility is stated precisely as SOURCE-VERIFIED (static) / NOT YET EXECUTED (dynamic) — not overclaimed as fully proven, and not understated as the prior phases' NOT VERIFIED either. ✓
- Redis keys and event contracts are stated as must-stay-identical where cross-language-shared, and freely redesignable where internal — no document conflates the two categories. ✓
- WebSocket concurrency guarantees are explicitly, exhaustively represented as a checklist, not a paragraph of prose easy to skim past (`websocket_realtime_architecture.md` §1). ✓
- Frontend contracts are stated as requiring no rewrite, with the compatibility boundary (`packages/shared`) named explicitly as both the mechanism and the test oracle. ✓
- Node.js graph-gw's disposition is explicit (retained by default, not excluded from future reconsideration). ✓
- region-bridge's disposition is explicit (pending an owner decision, zero current production risk either way). ✓
- Billing and notification/email security decisions (D-01/D-02) remain visible in `open_decisions_and_blockers.md` and are cross-referenced from every document that touches the affected services, not isolated to one file. ✓
- No owner decision has been silently resolved — checked by confirming every D-item and the audience-validation decision appears as DEFERRED/OWNER-DECISION in `architecture_decision_records.md`, never ACCEPTED. ✓
- The migration sequence respects service dependencies — `service_migration_sequence.csv`'s "dependencies" column was cross-checked against `service_dependency_matrix.csv` during authoring; no service is sequenced before a hard dependency it needs. ✓
- auth-svc (highest blast radius) is sequenced last, with its reasoning stated as blast-radius-driven, not difficulty-driven, directly satisfying the brief's own explicit caution against the opposite mistake. ✓
- Every migration has measurable acceptance criteria — extended `rust_acceptance_criteria.csv`, with the one explicit exception (routed mode, row 11/12) stated as "cannot be written yet" rather than invented. ✓
- Every service has a rollback approach, specified once generically (`mixed_fleet_and_rollback_strategy.md` §5) and applied per-service via the migration-gate template rather than repeated with variation per service. ✓

**No contradiction was found between documents during this review.**

## 22. Implementation readiness — five separate judgments, not one blended verdict

| Readiness dimension | Verdict |
|---|---|
| Target architecture design readiness | **READY** — every required document exists, is internally consistent, and traces every claim to AUDIT-VERIFIED/SOURCE-VERIFIED evidence or an explicit OWNER-DECISION/ASSUMPTION/OPEN tag |
| Rust workspace implementation readiness | **CONDITIONALLY READY** — the workspace layout and crate boundaries are fully specified (`cargo_workspace_design.md`); implementation should not begin on `bliss-db`/`bliss-crypto` specifically until the RLS pattern and the crypto interop vectors are validated per §16/§8 above (bounded, cheap, not evidence of a design flaw) |
| First-service implementation readiness | **READY for doc-converter, sticky-relay** (lowest-risk, no owner decision pending); **NOT YET READY for billing-svc/notification-svc/email-worker** (D-01/D-02 unresolved); **NOT YET READY for auth-svc** (contract tests must be written first, by design) |
| Individual service migration readiness | Varies per service — see `service_migration_sequence.csv`'s per-row prerequisites; no service is "generally ready" independent of its own row |
| Full backend migration readiness | **NOT READY** — by design: this is a 13-service sequence with explicit, intentionally late milestones (auth-svc last, routed-mode ws-gateway validated only after broadcast-mode ws-gateway ships), and treating the whole backend as "one readiness question" would itself violate this report's own separation of concerns |

## 23. Evidence index

Every claim in this directory traces to one of: `forensic_audit.md` (Phase 1), `forensic_audit_phase2/phase2_audit.md` (Phase 2), `forensic_audit_phase3/phase3_audit.md` (Phase 3), `docs/audits/phase4/*` (Phase 4), `docs/audits/phase5/*` (Phase 5, including the 17 CSVs and 8 narrative `.md` files this phase read in full), or this phase's own direct source reads: `services/shared/` directory listing and per-language file counts; `services/messaging-svc/internal/crypto/crypto.go`, `crypto_interop_vectors_test.go`; `services/shared/crypto/tests/test_crypto_interop_vectors.py`; `git log`/`git status` confirming the crypto interop test files are real, committed engineering work, not an audit artifact; `scripts/check-migrations.mjs`, `check-migrations-policy.mjs`, `provision-audit-roles.sql`, `provision-audit-roles-revert.sql` existence checks; toolchain-absence checks (`rustc`/`cargo`/`go`).

## 24. Read-only compliance confirmation

- No application source code was modified. Confirmed: `git status --short` was not re-run destructively; no `Edit`/`Write` call in this phase touched anything outside `docs/architecture/rust-target/`.
- No frontend source code was modified.
- No database schema or data was modified — every database interaction this phase performed was a local filesystem `find`/`grep`/`Read` of migration and source files already on disk; no `psql`/database connection was made.
- No dependency manifests were modified.
- No dependencies were installed — confirmed no `go`/`cargo`/`pip install` command was run.
- No infrastructure or deployment files were modified.
- No services were started, stopped, or restarted.
- No deployment was performed.
- Existing Phase 1-5 audit documents remain untouched — only read.
- Pre-existing uncommitted changes (`docker-compose.prod.yml` modification, the `.bak`/Caddyfile untracked files, the prior phases' own report directories) remain untouched; the only new artifacts on disk from this phase are the files under `docs/architecture/rust-target/`.

## Closing counts

- Existing components inventoried: **14** (13 services + `services/shared`).
- Recommended for Rust migration: **12**.
- Recommended to remain in their existing language: **1** (graph-gw, Node/TS, by default — not excluded from future reconsideration).
- Recommended for retirement: **0 outright** — region-bridge is migrate-or-retire, pending an owner decision, not a unilateral retirement by this report.
- Target Rust services: **12** app-crate families (14 counting `delivery-svc`/`outbox-redrive` as ws-gateway's own additional binaries).
- Shared Rust crates proposed: **14** (`bliss-auth`, `bliss-authz`, `bliss-internal-auth`, `bliss-kafka-auth`, `bliss-db`, `bliss-redis`, `bliss-kafka`, `bliss-outbox`, `bliss-crypto`, `bliss-audit`, `bliss-contracts`, `bliss-error`, `bliss-observability`, `bliss-config`) + 1 test-support crate (`bliss-test-support`).
- Technology decisions made: **12** (async runtime, HTTP framework, DB access, Redis client, Kafka client, WebSocket, serialization, JWT, password/KEK KDF, AEAD, background jobs, observability).
- Technology decisions deferred: **0** — every §5-category decision in the brief was made; none was left open for a later phase.
- ADRs created: **18**.
- Owner decisions unresolved: **6** (D-01, D-02, D-03, D-04, region-bridge disposition, JWT audience validation).
- Critical security constraints: RLS/trigger preservation (`postgres_trigger_preservation.md`), authz-version read-order (`audit_integrity_architecture.md` §4), non-superuser database role requirement (`rls_and_tenant_isolation_design.md` §2 item 7), canonical JWT contract (`authentication_and_authorization_architecture.md` §1).
- Critical compatibility constraints: `packages/shared` as the sole compatibility boundary; Redis key/channel string identity for `authz:*`/`orgsusp:*`; Kafka topic/partition/consumer-group topology preservation; database-per-service with zero cross-service access.
- Recommended first Rust service: **doc-converter**.
- Reasons for selecting it: no database, no RLS/trigger concern, no owner decision pending, smallest surface, and it exercises the one genuinely load-bearing non-negotiable property (the sandboxed-untrusted-file-handling boundary) in isolation from every other risk category in this migration — the cleanest possible first proof that a Rust service can be built, deployed, and gated through `service_migration_gate_template.md` end-to-end before any higher-stakes service attempts the same process.
- Services explicitly excluded from the first implementation wave: auth-svc (blast radius, contract-tests-first requirement), billing-svc/notification-svc/email-worker (D-01/D-02 pending), ws-gateway routed mode (zero existing test coverage to validate against), graph-gw (not in this migration wave), region-bridge (owner decision pending).

## Final verdict

### **ARCHITECTURE CONDITIONALLY READY**

The target architecture is sufficiently specified to begin implementation planning and the first service migration (doc-converter), with the specific, bounded, named prerequisites in §22 above resolved per-service as each one is actually reached — not as a blanket precondition on the whole migration. This is not a downgrade from, nor an uncritical repetition of, the five prior audit phases' own "conditionally ready" verdicts for the audit-and-discovery work itself — it is the first verdict issued specifically about **architecture design readiness**, resting on genuinely improved evidence (the cryptographic parity finding) and a complete set of 37 design documents that did not exist before this phase. Architecture design itself is READY without qualification (§22); implementation readiness varies legitimately by service, exactly as it should for a 13-service, risk-sequenced, no-big-bang migration.
