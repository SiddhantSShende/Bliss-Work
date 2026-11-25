# Open Decisions and Blockers

Section 16 of the design brief. Per-item: current status, design impact, implementation impact, owner, verification required, whether architecture design can proceed, whether a specific service's implementation is blocked. **Architecture design proceeded on every item below** — no bounded owner decision blocked this document set from being written, per the brief's own instruction.

## D-01: billing-svc has neither rate limiting nor database-enforced tenant isolation

- **Current status**: VERIFIED absence of both (two independent greps, zero matches each — AUDIT-VERIFIED, Phase 4 BW4-01, Phase 5 §7b). Intent undetermined — source code shows what exists, not why.
- **Design impact**: `rls_and_tenant_isolation_design.md` §3 defines three explicit options (A: preserve+verify application-level filtering; B: add RLS+rate limiting; C: accept risk with sign-off) without choosing between them.
- **Implementation impact**: billing-svc's Rust port cannot begin until this resolves, because "port faithfully" and "port with RLS/rate-limiting added" are different code to write (`service_migration_sequence.csv` row 10's prerequisite).
- **Owner**: whoever owns billing-svc's security/compliance posture.
- **Verification required**: a direct conversation (the audits' own recommended first step, not more code reading) — "confirm this is intentional" before deciding whether to add the missing mechanisms.
- **Architecture design blocked?** No — this document and `rls_and_tenant_isolation_design.md` fully specify the decision space.
- **Implementation blocked?** Yes, for billing-svc specifically. No other service's implementation is affected.

## D-02: notification-svc and email-worker have no database-enforced tenant isolation

- **Current status**: same method, same finding, lower urgency (neither handles payment data; AUDIT-VERIFIED, Phase 5).
- **Design/implementation impact**: same shape as D-01, scoped to these two services (`service_migration_sequence.csv` rows 3, 5's prerequisites).
- **Owner**: likely the same conversation as D-01.
- **Verification required**: same as D-01, bundled.
- **Architecture design blocked?** No.
- **Implementation blocked?** Yes, for notification-svc and email-worker specifically.

## D-03: which KEK backend does production actually use

- **Current status**: `KMSKEKProvider`/Vault Transit is the documented production code path in both Python and (this phase's finding) Go; which `DATA_KEK_PROVIDER` value and `VAULT_ADDR` production actually runs is unknown — correctly not checked, since doing so requires reading production secrets/environment configuration (AUDIT-VERIFIED, Phase 4 BW4-02, carried through Phase 5).
- **Design impact**: `cryptography_and_key_management.md` §4 designs `bliss-crypto` to support both KEK providers regardless of which is live, so this decision does not block the Rust crypto design itself.
- **Implementation impact**: the Rust Vault Transit client (`bliss-crypto`'s `VaultTransitKekProvider`) must be built and tested either way; which provider a given deployment's Rust service actually uses at runtime is a configuration value, not a code difference.
- **Owner**: whoever manages production configuration.
- **Verification required**: a direct, simple question — not a code-reading task.
- **Architecture design blocked?** No.
- **Implementation blocked?** No — the Rust implementation supports both; only the *deployment configuration* for a specific environment needs this answer, and only at actual deploy time.

## D-04: has `scripts/provision-audit-roles.sql` been run?

- **Current status**: unknown — the live-database privilege check needed was denied by Phase 5's own permission system after a partial success (AUDIT-VERIFIED, Phase 5 §19). `scripts/provision-audit-roles.sql` and `scripts/provision-audit-roles-revert.sql` both exist in the repository (SOURCE-VERIFIED, this phase's own directory listing).
- **Design impact**: `audit_integrity_architecture.md` §3 designs for the stronger (provisioned) posture as the intended end-state, explicitly distinguished from the currently-unconfirmed live state.
- **Implementation impact**: none either way — `bliss-audit` calls `audit_append()` identically regardless of which privilege posture is currently live, since the function signature doesn't change.
- **Owner**: no approval needed for the check itself (read-only); approval needed only if the answer is "not yet provisioned" and someone decides to run the provisioning script.
- **Verification required**: a one-line, read-only privilege check (`\dp audit_log` or equivalent) against a real environment.
- **Architecture design blocked?** No.
- **Implementation blocked?** No.

## Region-bridge: migrate or retire (new, this phase — not a numbered D-item in the prior audits, elevated to the same tracking format here)

- **Current status**: fully implemented in source, absent from `docker-compose.prod.yml`, not running in the one live host inspected (AUDIT-VERIFIED, Phase 1 §3).
- **Design impact**: `rust_service_architecture.md`'s region-bridge row is explicitly left unassigned pending this decision; `service_migration_sequence.csv` row 14 cannot be completed.
- **Implementation impact**: zero either way — there is no current production behavior to preserve or risk.
- **Owner**: whoever owns cross-region replication strategy.
- **Verification required**: none — this is a product/roadmap decision, not a technical unknown.
- **Architecture design blocked?** No.
- **Implementation blocked?** Only region-bridge's own row; nothing else depends on it.

## Audience (`aud`) claim validation — decide, don't leave ambiguous

- **Current status**: both Python and Go silently skip `aud` validation today (AUDIT-VERIFIED, consistent gap, not a divergence). The canonical contract (`authentication_and_authorization_architecture.md` §1) requires this be **explicitly decided**, not left as-is by default.
- **Owner**: whoever owns the JWT/session security model.
- **Architecture design blocked?** No — the canonical contract table states the requirement to decide; it does not decide on the owner's behalf.
- **Implementation blocked?** `bliss-auth` cannot ship its final verification logic for this one field until decided, but every other field's verification logic is unaffected.

## Additional blockers carried forward, with design/implementation impact stated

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
