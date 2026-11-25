# Authentication and Authorization Architecture

Section 8.1, 8.2, 8.4, 8.5 of the design brief. Authentication and authorization are deliberately kept as two separate crates/concerns (`bliss-auth`, `bliss-authz`) per the brief's explicit instruction not to collapse them into one generic middleware layer.

## 1. Canonical JWT/JWKS contract (DESIGN-DECISION — the canonical, fixed contract a Rust implementation must follow; not either existing language's current, slightly divergent behavior)

Source: `docs/audits/phase5/jwt_jwks_parity.csv` (AUDIT-VERIFIED divergences) and `docs/audits/phase4/security_contract.md` (the canonical table Phase 3-4 already proposed, adopted here unchanged since no new divergence was found this phase).

| Contract point | Canonical Rust requirement | Current Python behavior | Current Go behavior | Why this ordering matters |
|---|---|---|---|---|
| Algorithm | Ed25519/EdDSA, **explicitly pinned/allowlisted**, never inferred from the JWKS key type alone | Explicit `algorithms=["EdDSA"]` allowlist | Inferred from JWKS `kty`/`crv` via `jwx` | Closes Go's structurally weaker implicit inference |
| Issuer | Required, exact match, no wildcard | Required, matches | Required, matches | Already consistent |
| Audience | **Must be explicitly decided**: "intentionally unchecked" or "required" — not left ambiguous | Not performed | Not performed | A real OWNER-DECISION this document does not resolve — see `open_decisions_and_blockers.md` |
| Clock skew | 30 seconds | 30s (explicit "matches Go" comment) | 30s | Already matched by design |
| Required claims | `sub`, `exp`, `iat`, `org_id` | `sub`, `exp`, `iat` required | `exp` required; `sub` checked post-parse; `iat` **not required** | Rust must require `iat` on every service, closing today's Go-side gap |
| `exp: 0` | Always "already expired," never "no expiration" | PyJWT compares wall-clock regardless — already correct | Explicit patch added for a `jwx` library quirk | A known footgun a naive Rust JWT crate could reproduce — `jsonwebtoken`/`josekit` must be verified against this case explicitly during implementation |
| `roles` claim | Always minted as a JSON array; every verifier treats a non-array as a hard parse failure, not a silent coercion or drop | Coerces non-array to one-element list | Silently drops to `nil` on type-assertion failure | Rust picks **reject**, not either existing behavior — a non-conforming token is a bug signal, not something to paper over |
| `kid`-miss handling | Single-flighted, cooldown-bounded re-fetch (closing BW2-05's unconfirmed Go-side parity) | Custom `JwksCache`, 300s TTL, 10s kid-miss cooldown | Third-party `jwx` `jwk.Cache`, 5-minute min-refresh only; cooldown-equivalent unconfirmed | `bliss-auth` ports Python's explicit cooldown design, the only one of the two actually confirmed to have this defense |
| Error responses | A fixed, closed set of machine-readable `code` strings; never raw internal exception/library text | Controlled `exc.code` via `HTTPException` | **Raw string concatenation**, inlines `err.Error()` on the authz-reject path (BW2-04, a standalone bug: a `"`/`\` in the text breaks the JSON) | `bliss-error` (see `error_handling_and_reliability.md`) closes this for every Rust service |
| Authorization-version check | Every implementation calls the same Redis-backed guard contract; per-service opt-ins (e.g. Go's `AllowAdminsWhenOrgSuspended`, used by notification-svc) listed explicitly, not left implicit in one language's source | `authz_version.guard_from_env(...)` | `authzver.Guard.Check(...)` with per-service opt-in flags | `bliss-authz`'s API takes an explicit `GuardOptions` struct enumerating every opt-in found across both languages — confirm the Python side's own opt-in equivalent (if any) during auth's migration gate, OPEN |

## 2. Transition and compatibility strategy

**Decision**: a Rust service verifying tokens minted by the still-Python auth-svc (pre-auth-svc-cutover) must accept every token the canonical contract accepts **and nothing less strict than what Python/Go accept today for already-issued, still-valid tokens** — i.e., tightening (requiring `iat`, rejecting non-array `roles`) only applies going forward, cleanly, because `iat` and array-shaped `roles` are already how auth-svc mints every token today (confirmed, Phase 2 §6: "roles claim is always an array in the minted token today"). No currently-valid token becomes invalid under the canonical contract — this is a **tightening of verification, not a breaking change to minting**, so it can roll out service-by-service without a coordinated flag day.

**Fixture-based cross-language verification** (AUDIT-VERIFIED proposal, `cross_language_test_requirements.md`, not yet built in any phase): a fixed set of JWTs signed with a throwaway test keypair (valid; expired; `exp:0`; missing `iat`; `roles` as a bare string; unknown `kid`; wrong issuer) run through the Python verifier, the Go verifier, and the Rust verifier, asserting identical accept/reject outcomes. **This must exist before any Rust JWT verifier is written**, per `testing_and_acceptance_architecture.md`.

## 3. Service-to-service authentication (brief §8.2)

Internal-service identity today is `internal_auth`(Python)/`internalauth`(Go) — package existence confirmed, exact token scheme never independently decoded in any of 5 phases (OPEN). **Decision**: consolidate into `bliss-internal-auth` (one Rust crate, `internal_service_communication.md`), but **do not design a new identity platform or service mesh** — the brief explicitly cautions against this, and nothing in the evidence base shows the existing header/token-based internal-auth pattern is insufficient for ~7 known internal relationships. Credential lifecycle/rotation for these internal tokens was never documented in any phase (OPEN — confirm the existing rotation mechanism, if any, before the first service exposing `/internal/*` ports).

Kafka client authentication (`kafka_security`/`kafkaauth`) follows the same pattern: consolidate into `bliss-kafka-auth`, implementation depth to be confirmed from source before the first Kafka-touching Rust service ports (OPEN, all 5 phases — package existence only).

## 4. Authorization model (brief §8.4)

Kept as a distinct layer from authentication, consistent with the existing system's own separation (`AuthzGuard`/`authzver.Guard` are already distinct from JWT verification in both languages):
- **User identity**: established by `bliss-auth`'s JWT verification.
- **Organization membership, role assignments, permissions**: read from the JWT's claims (`org_id`, `roles`) plus the live authorization-version check (`bliss-authz`), never re-derived independently per service.
- **Ownership**: enforced at the database layer by the owner-invariant triggers (`postgres_trigger_preservation.md`) — not re-implemented in `bliss-authz`.
- **Tenant isolation**: enforced at the database layer by RLS (`rls_and_tenant_isolation_design.md`) — `bliss-authz` is a request-level guard, not a data-access guard; the two are deliberately separate layers so a bug in one does not silently disable the other.
- **Session revocation**: the authorization-version mechanism (§9 bump triggers, Redis propagation, 20s ws-gateway ping-tick backstop) — see `audit_integrity_architecture.md` for the token-minting read-order contract this depends on.
- **MFA-sensitive operations**: `user_has_verified_mfa()` is read live from the database at the moment of an ownership-transfer attempt, never from a token claim (AUDIT-VERIFIED, Phase 5 §8) — a Rust `bliss-authz` must not introduce a token-claim shortcut for this check, since the existing design deliberately avoids trusting a potentially-stale claim for this specific, security-critical decision.
- **Service-level authorization**: each service's own route-level checks (e.g. `OrgAdminDep`-equivalent) stay per-service business logic in `bliss-contracts`/handler code, not centralized into `bliss-authz`.

## 5. Security architecture diagram

See `target_system_architecture.mmd` for the system-wide view. The authentication/authorization-specific flow:

```
Client --(bearer JWT)--> Rust service
  -> bliss-auth::verify_bearer()  [EdDSA verify, JWKS fetch/cache, canonical-contract checks]
  -> bliss-authz::check()          [Redis authz:v:<user_id> vs claims.av; fail-closed on Redis error]
  -> (if RLS database) bliss-db::with_org_context(claims.org_id, ...)  [SET LOCAL app.org_id]
  -> handler business logic
  -> (on a mutation affecting authz_version) Postgres trigger bumps authz_version
       -> auth-svc's bliss-outbox-pattern publish loop -> Redis authz:v:* (Lua conditional-set)
       -> authz:changed pub/sub -> ws-gateway force-closes affected sockets within one 20s ping tick
```

This is the existing Workflow #3 trace (`docs/audits/phase5/critical_workflows_complete.md`), unchanged in the target design except for the implementing language.
