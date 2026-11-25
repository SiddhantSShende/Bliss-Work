# Internal Service Communication

Covers the brief's internal-API portion of §6.3/§12.4, backed by `docs/audits/phase5/internal_api_contracts.csv` (AUDIT-VERIFIED, all rows COMPONENT-ONLY — none of these contracts has been opened to full request/response/retry/idempotency depth in any audit phase).

## 1. Known internal relationships (contract depth: COMPONENT-ONLY for all seven)

| Caller | Receiver | Protocol | Auth mechanism | Status |
|---|---|---|---|---|
| sticky-relay | sticky-svc | HTTP (`STICKY_INTERNAL_BASE` config) | internal auth, not decoded | COMPONENT-ONLY |
| `delivery-svc` (routed mode only, not deployed) | ws-gateway `/internal/push` | HTTP | `WS_GATEWAY_INTERNAL_TOKEN`-named env var, not decoded | COMPONENT-ONLY |
| ws-gateway delivery-ack dispatcher | messaging-svc `/internal/messages/delivered` | HTTP, batched | `MESSAGING_INTERNAL_TOKEN`-named env var, not decoded | COMPONENT-ONLY |
| auth-svc | doc-converter | HTTP (`doc_converter_client.py`) | not opened | COMPONENT-ONLY (conversion is idempotent by construction — same input produces same output) |
| task-svc | messaging-svc (`task_discussions` bridging) | protocol not confirmed (HTTP or Kafka) | not opened | COMPONENT-ONLY |
| (various) | auth-svc `/internal/*`, `/internal/v1/admin/*` | HTTP | distinct internal-auth dependency, INFERRED from prefix convention only | COMPONENT-ONLY |
| (various, likely notification-svc/ws-gateway/task-svc) | messaging-svc `internal_*.go` handlers | HTTP, `X-Internal-Token` header pattern | header pattern confirmed by grep, not decoded | COMPONENT-ONLY |

## 2. Target design

**Decision: keep every internal relationship as direct service-to-service HTTP, authenticated by a shared internal-auth mechanism, consolidated into the `bliss-internal-auth` crate (`cargo_workspace_design.md`).** No internal API gateway or service mesh is introduced — the brief explicitly cautions against unnecessary microservices/abstractions, and nothing in the evidence base identifies a problem (discovery, load balancing, mTLS gap) that a mesh would solve and direct HTTP does not already solve adequately for ~7 known call sites.

### Per-relationship Rust target
- **sticky-relay → sticky-svc**: unchanged shape — an HTTP client with the same base-URL config pattern, `bliss-internal-auth` for the token.
- **`delivery-svc` → ws-gateway `/internal/push`**: unchanged — both are the same Rust crate's binaries (`rust_service_architecture.md`); this becomes an internal contract between two binaries built from one `Cargo.toml` workspace member, formalized with a `bliss-contracts` DTO.
- **ws-gateway → messaging-svc `/internal/messages/delivered`**: unchanged, batched semantics preserved exactly (the existing batching behavior — "batches client `message.ack` frames" — must be read from source and ported, not re-derived, since no phase recorded its batch-size/interval parameters — OPEN, confirm during ws-gateway's migration gate).
- **auth-svc → doc-converter**: unchanged; idempotent-by-construction simplifies this to the lowest-risk internal relationship in the system.
- **task-svc ↔ messaging-svc**: the protocol itself (HTTP vs. Kafka) must be confirmed by reading `task_discussions`-bridging source **before** either service's Rust port begins, since the migration-gate requirement ("its database behavior is documented," `service_migration_gate_template.md`) cannot be satisfied with an unconfirmed protocol for a cross-service dependency. This is flagged as a specific, bounded pre-migration task for whichever of task-svc/messaging-svc ports first.
- **`/internal/*` family generally**: a Rust service exposing `/internal/*` routes must use the same `bliss-internal-auth` crate as every other Rust service, closing BW-05's duplication for this specific concern — today it is `internal_auth` (Python) vs. `internalauth` (Go), each independently maintained with unverified parity (OPEN, all 5 phases).

## 3. Mandatory pre-migration closure item

Every row in §1 is at COMPONENT-ONLY contract depth. Per `service_migration_gate_template.md` gate item 1 ("API contracts documented"), **no service may be ported until its own outbound and inbound internal-API relationships are opened to at least request/response-shape depth** — this is not a system-wide blocker (it does not require closing all 7 relationships before any service ports), it is a per-service gate: e.g. sticky-relay's port requires opening its call into sticky-svc; it does not require opening ws-gateway's delivery-ack dispatcher.
