# BlissWork Rust Target Architecture

This directory is the complete output of the Rust Target Architecture design phase: a design-only phase that specifies how BlissWork's Python/Go/Node backend can be progressively replaced by Rust without breaking existing frontends, data, security guarantees, or business workflows. **No Rust code, Python/Go/Node source, database schema, dependency manifest, Docker/deploy file, or infrastructure was created, modified, or executed to produce this directory.** See `final_architecture_readiness.md` §"Read-only compliance confirmation" for the explicit checklist.

## How to read this directory

Start with `final_architecture_readiness.md` for the executive summary and verdict, then follow the links below for the area you need. Every document distinguishes evidence quality using this legend, used consistently across the whole directory:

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

Phases 1-5 searched `services/shared/` for a Go equivalent of `services/shared/crypto/crypto.py` and never found one, leaving "cryptographic cross-language byte compatibility" marked **NOT VERIFIED** in every prior report. This phase located the actual Go implementation — it is **not** in `services/shared`, it is per-service at `services/messaging-svc/internal/crypto/crypto.go` — and found it ships with a committed, byte-for-byte interoperability test (`crypto_interop_vectors_test.go`, paired with `services/shared/crypto/tests/test_crypto_interop_vectors.py`). Both files assert against the **identical** fixed hex vectors (ciphertext blob, Argon2id-derived KEK, wrapped DEK). This is now **SOURCE-VERIFIED (static)**: the two languages' envelope-encryption formats, AAD binding, and Argon2id KDF parameters are provably byte-compatible by direct comparison of the vectors, not merely by reading a source comment claiming parity. The one gap still open: neither test suite has been **executed** in this environment (no Go toolchain is installed here — confirmed, not assumed), so this is a static proof, not a dynamic one. See `cryptography_and_key_management.md` for full detail and `open_decisions_and_blockers.md` for the remaining verification step.

## Navigation

### Core documents
- [current_state_architecture.md](current_state_architecture.md) — the existing system, as it actually is today
- [target_architecture.md](target_architecture.md) — the target design, at the level a new engineer needs first
- [architecture_decision_records.md](architecture_decision_records.md) — all 18 required ADRs
- [rust_technology_stack.md](rust_technology_stack.md) — runtime/framework/library selection and rationale
- [cargo_workspace_design.md](cargo_workspace_design.md) — crate layout
- [service_boundary_design.md](service_boundary_design.md) — architectural style and domain ownership
- [service_catalog_and_disposition.csv](service_catalog_and_disposition.csv) — every current component → target disposition
- [service_dependency_matrix.csv](service_dependency_matrix.csv) — who calls whom, how
- [target_system_architecture.mmd](target_system_architecture.mmd) — the target-state diagram

### Backend and data architecture
- [rust_service_architecture.md](rust_service_architecture.md)
- [database_architecture.md](database_architecture.md)
- [database_migration_strategy.md](database_migration_strategy.md)
- [rls_and_tenant_isolation_design.md](rls_and_tenant_isolation_design.md)
- [postgres_trigger_preservation.md](postgres_trigger_preservation.md)
- [redis_architecture.md](redis_architecture.md)
- [kafka_event_architecture.md](kafka_event_architecture.md)
- [outbox_and_background_jobs.md](outbox_and_background_jobs.md)
- [websocket_realtime_architecture.md](websocket_realtime_architecture.md)
- [internal_service_communication.md](internal_service_communication.md)

### Security and compatibility
- [authentication_and_authorization_architecture.md](authentication_and_authorization_architecture.md)
- [cryptography_and_key_management.md](cryptography_and_key_management.md)
- [audit_integrity_architecture.md](audit_integrity_architecture.md)
- [api_compatibility_architecture.md](api_compatibility_architecture.md)
- [frontend_compatibility_strategy.md](frontend_compatibility_strategy.md)
- [graphql_gateway_disposition.md](graphql_gateway_disposition.md)
- [error_handling_and_reliability.md](error_handling_and_reliability.md)

### Migration and testing
- [service_migration_sequence.csv](service_migration_sequence.csv)
- [service_migration_blueprints.md](service_migration_blueprints.md)
- [service_migration_gate_template.md](service_migration_gate_template.md)
- [mixed_fleet_and_rollback_strategy.md](mixed_fleet_and_rollback_strategy.md)
- [testing_and_acceptance_architecture.md](testing_and_acceptance_architecture.md)
- [performance_and_capacity_requirements.md](performance_and_capacity_requirements.md)
- [observability_architecture.md](observability_architecture.md)
- [open_decisions_and_blockers.md](open_decisions_and_blockers.md)
- [rust_architecture_risk_register.csv](rust_architecture_risk_register.csv)
- [final_architecture_readiness.md](final_architecture_readiness.md)

All 37 required deliverables from the design brief are present. None was judged "not applicable."

## Source baseline

Every document here cites, rather than re-derives, the five prior audit phases:
- `forensic_audit.md` (Phase 1, repo root)
- `forensic_audit_phase2/phase2_audit.md` (Phase 2)
- `forensic_audit_phase3/phase3_audit.md` (Phase 3)
- `docs/audits/phase4/*` (Phase 4)
- `docs/audits/phase5/*` (Phase 5, including `migration_decisions_required.md`'s D-01 through D-04)

Baseline recorded at the start of this phase: branch `Prod-Sid`, commit `63ecf26b`. Pre-existing working-tree state (`docker-compose.prod.yml` modified; `docker-compose.prod.yml.bak.*`, `infra/caddy/Caddyfile.internal`, `infra/caddy/Caddyfile.waf.bak.*`, `forensic_audit.md`, `forensic_audit_phase2/`, `forensic_audit_phase3/`, `docs/audits/`, and this phase's own new `docs/architecture/rust-target/` directory) was left untouched except for this directory's own new files. No Rust toolchain is installed in this environment (`rustc`/`cargo` both absent — confirmed, not assumed); no Go toolchain either (`go` absent). Neither was installed by this phase.
