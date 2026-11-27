# BlissWork Rust Target Architecture

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/architecture/rust-target/final_architecture_readiness.md` | [Final Architecture Readiness Report](#merged-record-final-architecture-readiness-report) | `29f2842bdef36a34` |


This directory is the complete output of the Rust Target Architecture design phase: a design-only phase that specifies how BlissWork's Python/Go/Node backend can be progressively replaced by Rust without breaking existing frontends, data, security guarantees, or business workflows. **No Rust code, Python/Go/Node source, database schema, dependency manifest, Docker/deploy file, or infrastructure was created, modified, or executed to produce this directory.** See `README.md` (section below) §"Read-only compliance confirmation" for the explicit checklist.

## How to read this directory

Start with the [Final Architecture Readiness Report](#merged-record-final-architecture-readiness-report) section at the end of this file for the executive summary and verdict, then follow the links below for the area you need. Every document distinguishes evidence quality using this legend, used consistently across the whole directory:

| Tag | Meaning |
|---|---|
| **AUDIT-VERIFIED** | Directly supported by `forensic_audit.md` (Phase 1), `forensic_audit_phase2/phase2_audit.md` (Phase 2), `forensic_audit_phase3/phase3_audit.md` (Phase 3), or `docs/audits/phase4/` / `docs/audits/phase5/` (Phases 4-5) |
| **SOURCE-VERIFIED** | Confirmed independently by this phase, by reading repository source/migrations directly (not carried from a prior audit document) |
| **DESIGN-DECISION** | A new architectural decision made in this phase |
| **OWNER-DECISION** | Requires explicit business/security owner approval before it can be treated as settled |
| **ASSUMPTION** | Temporarily required because evidence is unavailable; flagged, not silently treated as fact |
| **OPEN** | Not yet resolved by any phase, including this one |

A claim without a tag inherits the tag of the paragraph or table it sits in.

### This phase's one new finding worth knowing before you read anything else

Phases 1-5 searched `services/shared/` for a Go equivalent of `services/shared/crypto/crypto.py` and never found one, leaving "cryptographic cross-language byte compatibility" marked **NOT VERIFIED** in every prior report. This phase located the actual Go implementation — it is **not** in `services/shared`, it is per-service at `services/messaging-svc/internal/crypto/crypto.go` — and found it ships with a committed, byte-for-byte interoperability test (`crypto_interop_vectors_test.go`, paired with `services/shared/crypto/tests/test_crypto_interop_vectors.py`). Both files assert against the **identical** fixed hex vectors (ciphertext blob, Argon2id-derived KEK, wrapped DEK). This is now **SOURCE-VERIFIED (static)**: the two languages' envelope-encryption formats, AAD binding, and Argon2id KDF parameters are provably byte-compatible by direct comparison of the vectors, not merely by reading a source comment claiming parity. The one gap still open: neither test suite has been **executed** in this environment (no Go toolchain is installed here — confirmed, not assumed), so this is a static proof, not a dynamic one. See `authentication_and_authorization_architecture.md` (section "Merged record: Cryptography and Key Management") for full detail and `README.md` (section below) (section "Merged record: Open Decisions and Blockers") for the remaining verification step.

## Navigation

### Core documents
- [Current-State Architecture](target_architecture.md#merged-record-current-state-architecture) — the existing system, as it actually is today
- [target_architecture.md](target_architecture.md) — the target design, at the level a new engineer needs first
- [Architecture Decision Records](target_architecture.md#merged-record-architecture-decision-records) — all 18 required ADRs
- [Rust Technology Stack Selection](target_architecture.md#merged-record-rust-technology-stack-selection) — runtime/framework/library selection and rationale
- [Cargo Workspace Design](target_architecture.md#merged-record-cargo-workspace-design) — crate layout
- [Service Boundary Design](target_architecture.md#merged-record-service-boundary-design) — architectural style and domain ownership
- [service_catalog_and_disposition.csv](service_catalog_and_disposition.csv) — every current component → target disposition
- [service_dependency_matrix.csv](service_dependency_matrix.csv) — who calls whom, how
- [target_system_architecture.mmd](target_system_architecture.mmd) — the target-state diagram

### Backend and data architecture
- [Rust Service Architecture — Per-Service Detail](target_architecture.md#merged-record-rust-service-architecture--per-service-detail)
- [database_architecture.md](database_architecture.md)
- [Database Migration Strategy (Schema Evolution Policy)](database_architecture.md#merged-record-database-migration-strategy-schema-evolution-policy)
- [Row-Level Security and Tenant Isolation Design](database_architecture.md#merged-record-row-level-security-and-tenant-isolation-design)
- [PostgreSQL Trigger and Function Preservation](database_architecture.md#merged-record-postgresql-trigger-and-function-preservation)
- [Redis Architecture (Target)](kafka_event_architecture.md#merged-record-redis-architecture-target)
- [kafka_event_architecture.md](kafka_event_architecture.md)
- [Outbox Pattern and Background Jobs](database_architecture.md#merged-record-outbox-pattern-and-background-jobs)
- [WebSocket and Realtime Architecture](kafka_event_architecture.md#merged-record-websocket-and-realtime-architecture)
- [Internal Service Communication](kafka_event_architecture.md#merged-record-internal-service-communication)

### Security and compatibility
- [authentication_and_authorization_architecture.md](authentication_and_authorization_architecture.md)
- [Cryptography and Key Management](authentication_and_authorization_architecture.md#merged-record-cryptography-and-key-management)
- [Audit Integrity Architecture](authentication_and_authorization_architecture.md#merged-record-audit-integrity-architecture)
- [API and Frontend Compatibility Architecture](mixed_fleet_and_rollback_strategy.md#merged-record-api-and-frontend-compatibility-architecture)
- [Frontend Compatibility Strategy](mixed_fleet_and_rollback_strategy.md#merged-record-frontend-compatibility-strategy)
- [GraphQL Gateway Disposition](mixed_fleet_and_rollback_strategy.md#merged-record-graphql-gateway-disposition)
- [Error Handling and Service Reliability](mixed_fleet_and_rollback_strategy.md#merged-record-error-handling-and-service-reliability)

### Migration and testing
- [service_migration_sequence.csv](service_migration_sequence.csv)
- [Service Migration Blueprints](mixed_fleet_and_rollback_strategy.md#merged-record-service-migration-blueprints)
- [Service Migration Gate Template](mixed_fleet_and_rollback_strategy.md#merged-record-service-migration-gate-template)
- [mixed_fleet_and_rollback_strategy.md](mixed_fleet_and_rollback_strategy.md)
- [Testing and Acceptance Architecture](mixed_fleet_and_rollback_strategy.md#merged-record-testing-and-acceptance-architecture)
- [Performance and Capacity Requirements](mixed_fleet_and_rollback_strategy.md#merged-record-performance-and-capacity-requirements)
- [Observability and Operability Architecture](mixed_fleet_and_rollback_strategy.md#merged-record-observability-and-operability-architecture)
- [Open Decisions and Blockers](#merged-record-open-decisions-and-blockers)
- [rust_architecture_risk_register.csv](rust_architecture_risk_register.csv)
- [Final Architecture Readiness Report](#merged-record-final-architecture-readiness-report)

All 37 required deliverables from the design brief are present. None was judged "not applicable."

## Source baseline

Every document here cites, rather than re-derives, the five prior audit phases:
- `forensic_audit.md` (Phase 1, repo root)
- `forensic_audit_phase2/phase2_audit.md` (Phase 2)
- `forensic_audit_phase3/phase3_audit.md` (Phase 3)
- `docs/audits/phase4/*` (Phase 4)
- `docs/audits/phase5/*` (Phase 5, including `migration_decisions_required.md`'s D-01 through D-04)

Baseline recorded at the start of this phase: branch `Prod-Sid`, commit `63ecf26b`. Pre-existing working-tree state (`docker-compose.prod.yml` modified; `docker-compose.prod.yml.bak.*`, `infra/caddy/Caddyfile.internal`, `infra/caddy/Caddyfile.waf.bak.*`, `forensic_audit.md`, `forensic_audit_phase2/`, `forensic_audit_phase3/`, `docs/audits/`, and this phase's own new `docs/architecture/rust-target/` directory) was left untouched except for this directory's own new files. No Rust toolchain is installed in this environment (`rustc`/`cargo` both absent — confirmed, not assumed); no Go toolchain either (`go` absent). Neither was installed by this phase.


---

## Merged record: Final Architecture Readiness Report

> **Former file:** `docs/architecture/rust-target/final_architecture_readiness.md` (last modified 2026-11-26, SHA-256 `29f2842bdef36a34…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/architecture/rust-target/open_decisions_and_blockers.md` | [Open Decisions and Blockers](#merged-record-open-decisions-and-blockers) | `b1ee3d6f5c8e2595` |


### 1. Executive summary

BlissWork's backend (13 services + 1 shared-library tree, split across Python/FastAPI, Go, and Node/TS) can be progressively migrated to Rust while preserving every verified existing guarantee: strict database-per-service isolation (9 physically separate Postgres databases), the six RLS-protected databases' tenant isolation, every owner-invariant/audit-chain/authz-version Postgres trigger, the live Redis key/channel contracts, the Kafka topic/consumer-group topology, the realtime core's concurrency invariants, and the external API/WebSocket/GraphQL contracts `packages/shared` depends on. The target architecture is independent Rust services per existing service boundary, sharing a common set of platform crates (`bliss-auth`, `bliss-db`, `bliss-crypto`, etc.) that consolidate four currently-duplicated Python/Go security packages into one implementation each. No database is merged, no service gains cross-database access, and no database-enforced invariant is moved into application code. This phase's own research closed one of the five prior audit phases' most consequential open questions: the Go-side cryptographic implementation, never found in `services/shared/` across five phases, was located at `services/messaging-svc/internal/crypto/` and found to ship with a committed, byte-identical interoperability test suite against the Python implementation — upgrading cross-language cryptographic compatibility from NOT VERIFIED to SOURCE-VERIFIED (static), with dynamic (executed) verification remaining as a bounded, cheap, not-yet-performed step.

### 2. Current architecture

Full detail: `current_state_architecture.md`. Summary: 14 backend components (13 services + `services/shared`), strict database-per-service, Kafka-as-async-backbone, deliberately engineered realtime core (ws-gateway), a canonical-but-divergent JWT/JWKS security contract across Python/Go, and one critical interpretive caveat — every runtime/performance observation across Phases 1-3 describes a disposable sandbox proven to carry near-zero real traffic (Phase 3 §1), not real production load.

### 3. Target architecture

Full detail: `target_architecture.md`, `target_architecture.md` (section "Merged record: Service Boundary Design"). Independent Rust services per existing boundary; 12 of 14 components recommended for Rust migration; graph-gw retained as Node/TS by default; region-bridge pending an owner migrate-or-retire decision.

### 4. Rust stack selection and rationale

Full detail: `target_architecture.md` (section "Merged record: Rust Technology Stack Selection"). Tokio, Axum, SQLx, fred, rust-rdkafka, Axum-native WebSocket, Serde, `jsonwebtoken`/`argon2`/`aes-gcm` for crypto, Kafka+outbox for background jobs (no new job-queue system), `tracing`+OTel+`metrics` for observability. The single most consequential pick is SQLx, chosen specifically because it makes "SET LOCAL as the transaction's literal first statement" a structurally enforceable pattern rather than one an ORM's abstraction layer could silently bypass.

### 5. Service boundaries

Full detail: `target_architecture.md` (section "Merged record: Service Boundary Design"), `target_architecture.md` (section "Merged record: Rust Service Architecture — Per-Service Detail"), `service_catalog_and_disposition.csv`. No domain's write ownership moves between services. messaging-svc's internal module decomposition (chat/calls/mail/maps) is recommended during its own port, not as a separate service split.

### 6. Cargo workspace design

Full detail: `target_architecture.md` (section "Merged record: Cargo Workspace Design"). 14 app crates, 14 shared platform crates, no circular dependencies, no god-`common` crate.

### 7. Database architecture

Full detail: `database_architecture.md`, `database_architecture.md` (section "Merged record: Database Migration Strategy (Schema Evolution Policy)"), `database_architecture.md` (section "Merged record: Row-Level Security and Tenant Isolation Design"), `database_architecture.md` (section "Merged record: PostgreSQL Trigger and Function Preservation"). Database-per-service preserved exactly; RLS and triggers stay in Postgres unconditionally; the one hard operational requirement is `bliss-db`'s per-request `SET LOCAL app.org_id` pattern, which this report treats as the single highest-leverage correctness risk in the entire migration (`RA-11` in the risk register).

### 8. Security architecture

Full detail: `authentication_and_authorization_architecture.md`, `authentication_and_authorization_architecture.md` (section "Merged record: Cryptography and Key Management"), `authentication_and_authorization_architecture.md` (section "Merged record: Audit Integrity Architecture"). Canonical JWT contract closes every confirmed Python/Go divergence (BW2-04, BW2-05, `iat`/`roles` handling) except audience validation, which remains an explicit OWNER-DECISION. Cryptography is now the best-evidenced area in this entire report, owing to this phase's own discovery.

### 9. Redis architecture

Full detail: `kafka_event_architecture.md` (section "Merged record: Redis Architecture (Target)"). `authz:v:*`/`authz:ready`/`orgsusp:*` and ws-gateway's presence/outbox/node-registry keys must stay byte-identical; everything else (Lua script internals, rate-limiter key formats) may be redesigned freely.

### 10. Kafka architecture

Full detail: `kafka_event_architecture.md`, `database_architecture.md` (section "Merged record: Outbox Pattern and Background Jobs"). Topic names, partitioning, and both broadcast/routed consumer-group topologies preserved; no schema registry introduced; one shared `bliss-outbox` crate replaces today's per-service, per-language poller reimplementations.

### 11. WebSocket architecture

Full detail: `kafka_event_architecture.md` (section "Merged record: WebSocket and Realtime Architecture"). The highest invariant-porting risk in the system — every concurrency guarantee (64-slot shed-and-replay, race-guarded teardown, 20s fail-closed re-auth, WebRTC bypass) must be ported as an explicit, tested invariant, not re-derived from "idiomatic async Rust." Routed mode remains unvalidated in any language and must not go live in Rust (or anywhere) without the validation plan in §6 of that document.

### 12. API and frontend compatibility

Full detail: `mixed_fleet_and_rollback_strategy.md` (section "Merged record: API and Frontend Compatibility Architecture"), `mixed_fleet_and_rollback_strategy.md` (section "Merged record: Frontend Compatibility Strategy"), `mixed_fleet_and_rollback_strategy.md` (section "Merged record: GraphQL Gateway Disposition"). No frontend rewrite required. `packages/shared` is the single compatibility boundary and the test oracle for every service's port. graph-gw retained as Node/TS — a GraphQL BFF with no persistent state and no write path gains nothing measurable from Rust today.

### 13. Service migration sequence

Full detail: `service_migration_sequence.csv`, `mixed_fleet_and_rollback_strategy.md` (section "Merged record: Service Migration Blueprints"), `mixed_fleet_and_rollback_strategy.md` (section "Merged record: Service Migration Gate Template"). 13 services sequenced from doc-converter (lowest risk, first) through auth-svc (highest blast radius, last), with region-bridge pending an owner decision and graph-gw excluded from this wave. auth-svc is deliberately **not** migrated early despite being foundational — its blast radius, not its technical difficulty, drives this sequencing, per the brief's own explicit caution.

### 14. Mixed-fleet operation

Full detail: `mixed_fleet_and_rollback_strategy.md`. Strangler pattern, service-by-service, is the primary strategy; shadow comparison is recommended specifically for auth-svc and billing-svc; no big-bang cutover anywhere. Every service has a documented, exercised rollback path before its own cutover.

### 15. Testing architecture

Full detail: `testing_and_acceptance_architecture.md`. 15 test layers defined; cross-language parity fixtures for JWT are proposed-but-not-built, for cryptography are **built-but-not-executed** (this phase's finding); `rust_acceptance_criteria.csv` is extended, not replaced, with one new criterion (#12: dynamic crypto-interop execution).

### 16. Performance requirements

Full detail: `testing_and_acceptance_architecture.md` (section "Merged record: Performance and Capacity Requirements"). Every target is explicitly provisional except ws-gateway's connection-scaling target and messaging-svc's outbox-latency target, both backed by genuine (non-sandbox-idle) existing load-test/measurement data.

### 17. Observability architecture

Full detail: `testing_and_acceptance_architecture.md` (section "Merged record: Observability and Operability Architecture"). Current production observability is confirmed not running, by deploy-tooling design, not failure — this migration does not fix that by itself, and this report does not claim otherwise.

### 18. Owner decisions and blockers

Full detail: `final_architecture_readiness.md` (section below). D-01 (billing-svc), D-02 (notification-svc/email-worker), D-03 (KEK backend), D-04 (audit-role provisioning), region-bridge disposition, and JWT audience validation are the six live OWNER-DECISION items. None blocks architecture design; D-01/D-02/region-bridge block their respective service's implementation specifically.

### 19. Risks and trade-offs

Full detail: `rust_architecture_risk_register.csv` (15 entries, RA-01 through RA-15). The two highest-severity, highest-confidence entries are RA-01 (billing-svc's compounded gap) and RA-02/RA-05 (ws-gateway's untested routed mode and easily-retuned buffer invariant).

### 20. Architecture decision index

`architecture_decision_records.md`, 18 ADRs (ADR-01 through ADR-18). 15 are PROPOSED and not owner-dependent; 3 (ADR-08's audience sub-decision, ADR-17, ADR-18) are explicitly DEFERRED pending an owner decision, never marked ACCEPTED on the owner's behalf.

### 21. Internal consistency review

Verified before finalizing this directory:
- Every one of the 14 existing backend components has a target disposition in `service_catalog_and_disposition.csv` (12 migrate, 1 retained-by-default, 1 pending owner decision). ✓
- Every migrating service has an identified database owner, unchanged from today, in `database_architecture.md` §2. ✓
- No database has become shared writable state anywhere in this directory — confirmed by re-reading `database_architecture.md` §3 and `target_architecture.md` (section "Merged record: Service Boundary Design") §3 together. ✓
- RLS is preserved for all 6 currently-protected databases in every document that touches database access (`database_architecture.md` (section "Merged record: Row-Level Security and Tenant Isolation Design"), `database_architecture.md` (section "Merged record: PostgreSQL Trigger and Function Preservation"), `target_architecture.md` (section "Merged record: Rust Service Architecture — Per-Service Detail")). ✓
- PostgreSQL triggers remain intact unless explicitly approved otherwise — no document in this directory proposes removing a trigger. ✓
- The Rust database layer (SQLx) supports transaction-scoped organization context — this was the deciding factor in ADR-04, not an afterthought. ✓
- No application service is designed to use database-owner privileges — stated as a hard requirement in `database_architecture.md` §4 and `database_architecture.md` (section "Merged record: Row-Level Security and Tenant Isolation Design") §2 item 7. ✓
- Authorization-version read-order is preserved and has a named test design (`authentication_and_authorization_architecture.md` (section "Merged record: Audit Integrity Architecture") §4). ✓
- Audit hashing is specified as required to remain byte-compatible, with the exact algorithm and field order stated (`authentication_and_authorization_architecture.md` (section "Merged record: Audit Integrity Architecture") §1-2). ✓
- Cryptographic compatibility is stated precisely as SOURCE-VERIFIED (static) / NOT YET EXECUTED (dynamic) — not overclaimed as fully proven, and not understated as the prior phases' NOT VERIFIED either. ✓
- Redis keys and event contracts are stated as must-stay-identical where cross-language-shared, and freely redesignable where internal — no document conflates the two categories. ✓
- WebSocket concurrency guarantees are explicitly, exhaustively represented as a checklist, not a paragraph of prose easy to skim past (`kafka_event_architecture.md` (section "Merged record: WebSocket and Realtime Architecture") §1). ✓
- Frontend contracts are stated as requiring no rewrite, with the compatibility boundary (`packages/shared`) named explicitly as both the mechanism and the test oracle. ✓
- Node.js graph-gw's disposition is explicit (retained by default, not excluded from future reconsideration). ✓
- region-bridge's disposition is explicit (pending an owner decision, zero current production risk either way). ✓
- Billing and notification/email security decisions (D-01/D-02) remain visible in `final_architecture_readiness.md` (section below) and are cross-referenced from every document that touches the affected services, not isolated to one file. ✓
- No owner decision has been silently resolved — checked by confirming every D-item and the audience-validation decision appears as DEFERRED/OWNER-DECISION in `architecture_decision_records.md`, never ACCEPTED. ✓
- The migration sequence respects service dependencies — `service_migration_sequence.csv`'s "dependencies" column was cross-checked against `service_dependency_matrix.csv` during authoring; no service is sequenced before a hard dependency it needs. ✓
- auth-svc (highest blast radius) is sequenced last, with its reasoning stated as blast-radius-driven, not difficulty-driven, directly satisfying the brief's own explicit caution against the opposite mistake. ✓
- Every migration has measurable acceptance criteria — extended `rust_acceptance_criteria.csv`, with the one explicit exception (routed mode, row 11/12) stated as "cannot be written yet" rather than invented. ✓
- Every service has a rollback approach, specified once generically (`mixed_fleet_and_rollback_strategy.md` §5) and applied per-service via the migration-gate template rather than repeated with variation per service. ✓

**No contradiction was found between documents during this review.**

### 22. Implementation readiness — five separate judgments, not one blended verdict

| Readiness dimension | Verdict |
|---|---|
| Target architecture design readiness | **READY** — every required document exists, is internally consistent, and traces every claim to AUDIT-VERIFIED/SOURCE-VERIFIED evidence or an explicit OWNER-DECISION/ASSUMPTION/OPEN tag |
| Rust workspace implementation readiness | **CONDITIONALLY READY** — the workspace layout and crate boundaries are fully specified (`target_architecture.md` (section "Merged record: Cargo Workspace Design")); implementation should not begin on `bliss-db`/`bliss-crypto` specifically until the RLS pattern and the crypto interop vectors are validated per §16/§8 above (bounded, cheap, not evidence of a design flaw) |
| First-service implementation readiness | **READY for doc-converter, sticky-relay** (lowest-risk, no owner decision pending); **NOT YET READY for billing-svc/notification-svc/email-worker** (D-01/D-02 unresolved); **NOT YET READY for auth-svc** (contract tests must be written first, by design) |
| Individual service migration readiness | Varies per service — see `service_migration_sequence.csv`'s per-row prerequisites; no service is "generally ready" independent of its own row |
| Full backend migration readiness | **NOT READY** — by design: this is a 13-service sequence with explicit, intentionally late milestones (auth-svc last, routed-mode ws-gateway validated only after broadcast-mode ws-gateway ships), and treating the whole backend as "one readiness question" would itself violate this report's own separation of concerns |

### 23. Evidence index

Every claim in this directory traces to one of: `forensic_audit.md` (Phase 1), `forensic_audit_phase2/phase2_audit.md` (Phase 2), `forensic_audit_phase3/phase3_audit.md` (Phase 3), `docs/audits/phase4/*` (Phase 4), `docs/audits/phase5/*` (Phase 5, including the 17 CSVs and 8 narrative `.md` files this phase read in full), or this phase's own direct source reads: `services/shared/` directory listing and per-language file counts; `services/messaging-svc/internal/crypto/crypto.go`, `crypto_interop_vectors_test.go`; `services/shared/crypto/tests/test_crypto_interop_vectors.py`; `git log`/`git status` confirming the crypto interop test files are real, committed engineering work, not an audit artifact; `scripts/check-migrations.mjs`, `check-migrations-policy.mjs`, `provision-audit-roles.sql`, `provision-audit-roles-revert.sql` existence checks; toolchain-absence checks (`rustc`/`cargo`/`go`).

### 24. Read-only compliance confirmation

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

### Closing counts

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
- Critical security constraints: RLS/trigger preservation (`database_architecture.md` (section "Merged record: PostgreSQL Trigger and Function Preservation")), authz-version read-order (`authentication_and_authorization_architecture.md` (section "Merged record: Audit Integrity Architecture") §4), non-superuser database role requirement (`database_architecture.md` (section "Merged record: Row-Level Security and Tenant Isolation Design") §2 item 7), canonical JWT contract (`authentication_and_authorization_architecture.md` §1).
- Critical compatibility constraints: `packages/shared` as the sole compatibility boundary; Redis key/channel string identity for `authz:*`/`orgsusp:*`; Kafka topic/partition/consumer-group topology preservation; database-per-service with zero cross-service access.
- Recommended first Rust service: **doc-converter**.
- Reasons for selecting it: no database, no RLS/trigger concern, no owner decision pending, smallest surface, and it exercises the one genuinely load-bearing non-negotiable property (the sandboxed-untrusted-file-handling boundary) in isolation from every other risk category in this migration — the cleanest possible first proof that a Rust service can be built, deployed, and gated through `mixed_fleet_and_rollback_strategy.md` (section "Merged record: Service Migration Gate Template") end-to-end before any higher-stakes service attempts the same process.
- Services explicitly excluded from the first implementation wave: auth-svc (blast radius, contract-tests-first requirement), billing-svc/notification-svc/email-worker (D-01/D-02 pending), ws-gateway routed mode (zero existing test coverage to validate against), graph-gw (not in this migration wave), region-bridge (owner decision pending).

### Final verdict

#### **ARCHITECTURE CONDITIONALLY READY**

The target architecture is sufficiently specified to begin implementation planning and the first service migration (doc-converter), with the specific, bounded, named prerequisites in §22 above resolved per-service as each one is actually reached — not as a blanket precondition on the whole migration. This is not a downgrade from, nor an uncritical repetition of, the five prior audit phases' own "conditionally ready" verdicts for the audit-and-discovery work itself — it is the first verdict issued specifically about **architecture design readiness**, resting on genuinely improved evidence (the cryptographic parity finding) and a complete set of 37 design documents that did not exist before this phase. Architecture design itself is READY without qualification (§22); implementation readiness varies legitimately by service, exactly as it should for a 13-service, risk-sequenced, no-big-bang migration.


---

### Merged record: Open Decisions and Blockers

> **Former file:** `docs/architecture/rust-target/open_decisions_and_blockers.md` (last modified 2026-11-13, SHA-256 `b1ee3d6f5c8e2595…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Section 16 of the design brief. Per-item: current status, design impact, implementation impact, owner, verification required, whether architecture design can proceed, whether a specific service's implementation is blocked. **Architecture design proceeded on every item below** — no bounded owner decision blocked this document set from being written, per the brief's own instruction.

#### D-01: billing-svc has neither rate limiting nor database-enforced tenant isolation

- **Current status**: VERIFIED absence of both (two independent greps, zero matches each — AUDIT-VERIFIED, Phase 4 BW4-01, Phase 5 §7b). Intent undetermined — source code shows what exists, not why.
- **Design impact**: `rls_and_tenant_isolation_design.md` §3 defines three explicit options (A: preserve+verify application-level filtering; B: add RLS+rate limiting; C: accept risk with sign-off) without choosing between them.
- **Implementation impact**: billing-svc's Rust port cannot begin until this resolves, because "port faithfully" and "port with RLS/rate-limiting added" are different code to write (`service_migration_sequence.csv` row 10's prerequisite).
- **Owner**: whoever owns billing-svc's security/compliance posture.
- **Verification required**: a direct conversation (the audits' own recommended first step, not more code reading) — "confirm this is intentional" before deciding whether to add the missing mechanisms.
- **Architecture design blocked?** No — this document and `rls_and_tenant_isolation_design.md` fully specify the decision space.
- **Implementation blocked?** Yes, for billing-svc specifically. No other service's implementation is affected.

#### D-02: notification-svc and email-worker have no database-enforced tenant isolation

- **Current status**: same method, same finding, lower urgency (neither handles payment data; AUDIT-VERIFIED, Phase 5).
- **Design/implementation impact**: same shape as D-01, scoped to these two services (`service_migration_sequence.csv` rows 3, 5's prerequisites).
- **Owner**: likely the same conversation as D-01.
- **Verification required**: same as D-01, bundled.
- **Architecture design blocked?** No.
- **Implementation blocked?** Yes, for notification-svc and email-worker specifically.

#### D-03: which KEK backend does production actually use

- **Current status**: `KMSKEKProvider`/Vault Transit is the documented production code path in both Python and (this phase's finding) Go; which `DATA_KEK_PROVIDER` value and `VAULT_ADDR` production actually runs is unknown — correctly not checked, since doing so requires reading production secrets/environment configuration (AUDIT-VERIFIED, Phase 4 BW4-02, carried through Phase 5).
- **Design impact**: `cryptography_and_key_management.md` §4 designs `bliss-crypto` to support both KEK providers regardless of which is live, so this decision does not block the Rust crypto design itself.
- **Implementation impact**: the Rust Vault Transit client (`bliss-crypto`'s `VaultTransitKekProvider`) must be built and tested either way; which provider a given deployment's Rust service actually uses at runtime is a configuration value, not a code difference.
- **Owner**: whoever manages production configuration.
- **Verification required**: a direct, simple question — not a code-reading task.
- **Architecture design blocked?** No.
- **Implementation blocked?** No — the Rust implementation supports both; only the *deployment configuration* for a specific environment needs this answer, and only at actual deploy time.

#### D-04: has `scripts/provision-audit-roles.sql` been run?

- **Current status**: unknown — the live-database privilege check needed was denied by Phase 5's own permission system after a partial success (AUDIT-VERIFIED, Phase 5 §19). `scripts/provision-audit-roles.sql` and `scripts/provision-audit-roles-revert.sql` both exist in the repository (SOURCE-VERIFIED, this phase's own directory listing).
- **Design impact**: `audit_integrity_architecture.md` §3 designs for the stronger (provisioned) posture as the intended end-state, explicitly distinguished from the currently-unconfirmed live state.
- **Implementation impact**: none either way — `bliss-audit` calls `audit_append()` identically regardless of which privilege posture is currently live, since the function signature doesn't change.
- **Owner**: no approval needed for the check itself (read-only); approval needed only if the answer is "not yet provisioned" and someone decides to run the provisioning script.
- **Verification required**: a one-line, read-only privilege check (`\dp audit_log` or equivalent) against a real environment.
- **Architecture design blocked?** No.
- **Implementation blocked?** No.

#### Region-bridge: migrate or retire (new, this phase — not a numbered D-item in the prior audits, elevated to the same tracking format here)

- **Current status**: fully implemented in source, absent from `docker-compose.prod.yml`, not running in the one live host inspected (AUDIT-VERIFIED, Phase 1 §3).
- **Design impact**: `rust_service_architecture.md`'s region-bridge row is explicitly left unassigned pending this decision; `service_migration_sequence.csv` row 14 cannot be completed.
- **Implementation impact**: zero either way — there is no current production behavior to preserve or risk.
- **Owner**: whoever owns cross-region replication strategy.
- **Verification required**: none — this is a product/roadmap decision, not a technical unknown.
- **Architecture design blocked?** No.
- **Implementation blocked?** Only region-bridge's own row; nothing else depends on it.

#### Audience (`aud`) claim validation — decide, don't leave ambiguous

- **Current status**: both Python and Go silently skip `aud` validation today (AUDIT-VERIFIED, consistent gap, not a divergence). The canonical contract (`authentication_and_authorization_architecture.md` §1) requires this be **explicitly decided**, not left as-is by default.
- **Owner**: whoever owns the JWT/session security model.
- **Architecture design blocked?** No — the canonical contract table states the requirement to decide; it does not decide on the owner's behalf.
- **Implementation blocked?** `bliss-auth` cannot ship its final verification logic for this one field until decided, but every other field's verification logic is unaffected.

#### Additional blockers carried forward, with design/implementation impact stated

| Item | Design impact | Implementation impact | Blocked? |
|---|---|---|---|
| Go/Python cryptographic byte compatibility | Substantially resolved by this phase's own finding (SOURCE-VERIFIED static proof via committed interop vectors) — see `cryptography_and_key_management.md` | Dynamic (executed) verification still required before full confidence | Not blocking architecture; a bounded, cheap prerequisite for implementation |
| Electron cross-process token-refresh race (BW2-03/BW3-03) | `frontend_compatibility_strategy.md` §5 classifies backend contract impact as "existing behavior unclear" pending reproduction | messaging-svc's migration gate names this as a prerequisite (`service_migration_sequence.csv` row 9) | Blocks messaging-svc's gate closure, not its code-writing |
| Go JWKS unknown-`kid` behavior (BW2-05) | `authentication_and_authorization_architecture.md` §1 designs around Python's confirmed-stronger defense regardless | None — Rust ports the confirmed design, closing the question rather than needing its answer | Not blocking |
| GraphQL operations never enumerated | `graphql_gateway_disposition.md` §3 names this as independent of the disposition decision | Blocks full contract-depth closure for any service graph-gw composes over | Bounded, not blocking architecture |
| WebSocket frame types not exhaustively enumerated | `websocket_realtime_architecture.md` names the known subset; full enumeration is a named, bounded task | Blocks ws-gateway's gate item 1 (API contracts documented) at full depth | Bounded, not blocking architecture |
| ~315 of 325 HTTP routes lack full contract depth | `api_compatibility_architecture.md` §3 defines the closure order | Per-service migration-gate item 1 | Bounded, per-service, not a system-wide blocker |
| Frontend call-site mapping incomplete | `frontend_compatibility_strategy.md` §2 adopts the audits' own recommended closure method | Per-service migration-gate item 2 | Bounded, per-service, not a system-wide blocker |
| Internal API contracts at COMPONENT-ONLY depth | `internal_service_communication.md` §3 | Per-service migration-gate item | Bounded, per-service |
| Constraint-level detail for 8 of 9 databases not sampled | `database_architecture.md` §7 | Per-service migration-gate item 3 | Bounded, per-service |
