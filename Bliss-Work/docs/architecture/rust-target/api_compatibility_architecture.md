# API and Frontend Compatibility Architecture

Section 12.1 of the design brief. See `frontend_compatibility_strategy.md` for §12.2 and `graphql_gateway_disposition.md` for §12.3.

## 1. Compatibility-first mandate

**No existing frontend requires a rewrite as a consequence of this migration.** Every Rust service must preserve, for every route it replaces: HTTP methods, paths, headers, request/response body shapes, status codes, error formats, authentication/authorization behavior, pagination/filtering/sorting conventions, file upload/download behavior, idempotency behavior, and rate-limit semantics (where present). This is the brief's own explicit instruction, and it is achievable because of one structural fact: **all three frontends share exactly one API/WebSocket/GraphQL client implementation** (`packages/shared`, AUDIT-VERIFIED Phase 1 §11) — compatibility only has to be verified against this one client's expectations, not three independently-written ones.

## 2. Current contract-documentation depth (AUDIT-VERIFIED, `docs/audits/phase5/api_inventory_reconciled.csv`)

- 325 total HTTP routes (201 Python, confirmed exact; 124 Go) — this exact figure supersedes every prior phase's "~330" estimate.
- ~10 of 325 have full contract-depth documentation (request/response schema, auth dependency verified by reading the handler).
- GraphQL operations: never enumerated by name (0 of however many exist) — see `graphql_gateway_disposition.md`.
- WebSocket message types: partially named (signaling + presence/hello/renew frames), not an exhaustively closed list — see `websocket_realtime_architecture.md`.
- Internal service APIs: 7 relationships named, 0 at full contract depth — see `internal_service_communication.md`.

## 3. Contract-closure requirement (DESIGN-DECISION, directly answering brief §12.1's "where the existing contract is not fully documented")

**No route may be ported to Rust until it is individually brought to full contract depth first.** This is not a system-wide blocker requiring all 325 routes closed before any migration starts — it is a **per-route, per-service** requirement enforced by `service_migration_gate_template.md`'s gate item 1. The recommended closure order (AUDIT-VERIFIED proposal, Phase 5 `api_contract_gaps.md`, adopted unchanged):
1. Enumerate `graph-gw`'s GraphQL schema (single bounded file-pair effort) — closes that gap entirely regardless of migration sequencing.
2. Enumerate ws-gateway's complete WebSocket frame-type list from `internal/contract` (likely one small Go file).
3. Pick the highest-risk ~20-30 of the remaining ~315 under-documented routes (payment, auth, org-lifecycle first, matching `service_migration_sequence.csv`'s own risk ranking) and bring each to full contract depth as part of its owning service's migration gate — not as a separate, standalone documentation sprint.

## 4. Preserving each contract dimension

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

## 5. Shared frontend client as the compatibility boundary

`packages/shared` is not modified by this architecture or by any individual service's migration — it is the **test oracle**. A Rust-ported service's contract compliance is proven by running the existing frontend's test suite (where one exists, e.g. `WsClient.replay.test.ts`) and the existing E2E CI job (`ci.yml`'s `e2e` job, AUDIT-VERIFIED Phase 1 §1) against the Rust implementation, unmodified, before considering that service's port complete.

## 6. Mixed-fleet compatibility — see `mixed_fleet_and_rollback_strategy.md`

A single frontend build must be able to talk to a backend fleet where some services are Rust and others are still Python/Go, simultaneously, for the duration of each service's own migration window — this is the routing/ownership-at-the-contract-level requirement from brief §12.4, addressed fully in that document rather than here (to avoid duplicating the strangler-pattern decision).
