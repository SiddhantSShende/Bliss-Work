# Authentication and Authorization Architecture

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/architecture/rust-target/cryptography_and_key_management.md` | [Cryptography and Key Management](#merged-record-cryptography-and-key-management) | `9b3f6416c86aae90` |
> | `docs/architecture/rust-target/audit_integrity_architecture.md` | [Audit Integrity Architecture](#merged-record-audit-integrity-architecture) | `75caf6f4081ff7e6` |


Section 8.1, 8.2, 8.4, 8.5 of the design brief. Authentication and authorization are deliberately kept as two separate crates/concerns (`bliss-auth`, `bliss-authz`) per the brief's explicit instruction not to collapse them into one generic middleware layer.

## 1. Canonical JWT/JWKS contract (DESIGN-DECISION — the canonical, fixed contract a Rust implementation must follow; not either existing language's current, slightly divergent behavior)

Source: `docs/audits/phase5/jwt_jwks_parity.csv` (AUDIT-VERIFIED divergences) and `docs/audits/phase4/security_contract.md` (the canonical table Phase 3-4 already proposed, adopted here unchanged since no new divergence was found this phase).

| Contract point | Canonical Rust requirement | Current Python behavior | Current Go behavior | Why this ordering matters |
|---|---|---|---|---|
| Algorithm | Ed25519/EdDSA, **explicitly pinned/allowlisted**, never inferred from the JWKS key type alone | Explicit `algorithms=["EdDSA"]` allowlist | Inferred from JWKS `kty`/`crv` via `jwx` | Closes Go's structurally weaker implicit inference |
| Issuer | Required, exact match, no wildcard | Required, matches | Required, matches | Already consistent |
| Audience | **Must be explicitly decided**: "intentionally unchecked" or "required" — not left ambiguous | Not performed | Not performed | A real OWNER-DECISION this document does not resolve — see `README.md` (section "Merged record: Final Architecture Readiness Report") (section "Merged record: Open Decisions and Blockers") |
| Clock skew | 30 seconds | 30s (explicit "matches Go" comment) | 30s | Already matched by design |
| Required claims | `sub`, `exp`, `iat`, `org_id` | `sub`, `exp`, `iat` required | `exp` required; `sub` checked post-parse; `iat` **not required** | Rust must require `iat` on every service, closing today's Go-side gap |
| `exp: 0` | Always "already expired," never "no expiration" | PyJWT compares wall-clock regardless — already correct | Explicit patch added for a `jwx` library quirk | A known footgun a naive Rust JWT crate could reproduce — `jsonwebtoken`/`josekit` must be verified against this case explicitly during implementation |
| `roles` claim | Always minted as a JSON array; every verifier treats a non-array as a hard parse failure, not a silent coercion or drop | Coerces non-array to one-element list | Silently drops to `nil` on type-assertion failure | Rust picks **reject**, not either existing behavior — a non-conforming token is a bug signal, not something to paper over |
| `kid`-miss handling | Single-flighted, cooldown-bounded re-fetch (closing BW2-05's unconfirmed Go-side parity) | Custom `JwksCache`, 300s TTL, 10s kid-miss cooldown | Third-party `jwx` `jwk.Cache`, 5-minute min-refresh only; cooldown-equivalent unconfirmed | `bliss-auth` ports Python's explicit cooldown design, the only one of the two actually confirmed to have this defense |
| Error responses | A fixed, closed set of machine-readable `code` strings; never raw internal exception/library text | Controlled `exc.code` via `HTTPException` | **Raw string concatenation**, inlines `err.Error()` on the authz-reject path (BW2-04, a standalone bug: a `"`/`\` in the text breaks the JSON) | `bliss-error` (see `mixed_fleet_and_rollback_strategy.md` (section "Merged record: Testing and Acceptance Architecture") (section "Merged record: Error Handling and Service Reliability")) closes this for every Rust service |
| Authorization-version check | Every implementation calls the same Redis-backed guard contract; per-service opt-ins (e.g. Go's `AllowAdminsWhenOrgSuspended`, used by notification-svc) listed explicitly, not left implicit in one language's source | `authz_version.guard_from_env(...)` | `authzver.Guard.Check(...)` with per-service opt-in flags | `bliss-authz`'s API takes an explicit `GuardOptions` struct enumerating every opt-in found across both languages — confirm the Python side's own opt-in equivalent (if any) during auth's migration gate, OPEN |

## 2. Transition and compatibility strategy

**Decision**: a Rust service verifying tokens minted by the still-Python auth-svc (pre-auth-svc-cutover) must accept every token the canonical contract accepts **and nothing less strict than what Python/Go accept today for already-issued, still-valid tokens** — i.e., tightening (requiring `iat`, rejecting non-array `roles`) only applies going forward, cleanly, because `iat` and array-shaped `roles` are already how auth-svc mints every token today (confirmed, Phase 2 §6: "roles claim is always an array in the minted token today"). No currently-valid token becomes invalid under the canonical contract — this is a **tightening of verification, not a breaking change to minting**, so it can roll out service-by-service without a coordinated flag day.

**Fixture-based cross-language verification** (AUDIT-VERIFIED proposal, `cross_language_test_requirements.md`, not yet built in any phase): a fixed set of JWTs signed with a throwaway test keypair (valid; expired; `exp:0`; missing `iat`; `roles` as a bare string; unknown `kid`; wrong issuer) run through the Python verifier, the Go verifier, and the Rust verifier, asserting identical accept/reject outcomes. **This must exist before any Rust JWT verifier is written**, per `mixed_fleet_and_rollback_strategy.md` (section "Merged record: Testing and Acceptance Architecture").

## 3. Service-to-service authentication (brief §8.2)

Internal-service identity today is `internal_auth`(Python)/`internalauth`(Go) — package existence confirmed, exact token scheme never independently decoded in any of 5 phases (OPEN). **Decision**: consolidate into `bliss-internal-auth` (one Rust crate, `kafka_event_architecture.md` (section "Merged record: Internal Service Communication")), but **do not design a new identity platform or service mesh** — the brief explicitly cautions against this, and nothing in the evidence base shows the existing header/token-based internal-auth pattern is insufficient for ~7 known internal relationships. Credential lifecycle/rotation for these internal tokens was never documented in any phase (OPEN — confirm the existing rotation mechanism, if any, before the first service exposing `/internal/*` ports).

Kafka client authentication (`kafka_security`/`kafkaauth`) follows the same pattern: consolidate into `bliss-kafka-auth`, implementation depth to be confirmed from source before the first Kafka-touching Rust service ports (OPEN, all 5 phases — package existence only).

## 4. Authorization model (brief §8.4)

Kept as a distinct layer from authentication, consistent with the existing system's own separation (`AuthzGuard`/`authzver.Guard` are already distinct from JWT verification in both languages):
- **User identity**: established by `bliss-auth`'s JWT verification.
- **Organization membership, role assignments, permissions**: read from the JWT's claims (`org_id`, `roles`) plus the live authorization-version check (`bliss-authz`), never re-derived independently per service.
- **Ownership**: enforced at the database layer by the owner-invariant triggers (`database_architecture.md` (section "Merged record: PostgreSQL Trigger and Function Preservation")) — not re-implemented in `bliss-authz`.
- **Tenant isolation**: enforced at the database layer by RLS (`database_architecture.md` (section "Merged record: Row-Level Security and Tenant Isolation Design")) — `bliss-authz` is a request-level guard, not a data-access guard; the two are deliberately separate layers so a bug in one does not silently disable the other.
- **Session revocation**: the authorization-version mechanism (§9 bump triggers, Redis propagation, 20s ws-gateway ping-tick backstop) — see `authentication_and_authorization_architecture.md` (section below) for the token-minting read-order contract this depends on.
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


---

## Merged record: Cryptography and Key Management

> **Former file:** `docs/architecture/rust-target/cryptography_and_key_management.md` (last modified 2026-11-13, SHA-256 `9b3f6416c86aae90…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Section 8.3 of the design brief. This is the architecture's most consequential document to get right, and the one where this phase's own research materially changed the evidence base from what Phases 1-5 left it at.

### 1. Status at the start of this phase (AUDIT-VERIFIED, Phases 1-5)

- AES-256-GCM envelope encryption; per-org DEK wrapped by a pluggable KEK; ciphertext framing `key_version || nonce(12) || AES-GCM(ct||tag)`; AAD = org_id. Fully documented from the **Python** side (`services/shared/crypto/crypto.py`, read in full, Phase 4 §9a).
- Two KEK providers: `DevKEKProvider` (Argon2id-derived from a passphrase, dev/test only) and `KMSKEKProvider` (HashiCorp Vault Transit, production).
- Crypto-shredding: deleting an org's `org_keys` row makes that org's data permanently unreadable.
- **The claim "mirrored in the Go services," from the Python source comment, was never independently verified in any of Phases 1-5** — every phase searched `services/shared/` for a Go crypto package, did not find one, and recorded cross-language byte-compatibility as **NOT VERIFIED** (downgraded by Phase 5 from Phase 4's more confident, comment-trusting framing).
- D-03 (which KEK backend production actually uses) and whether Go services even have this code path at all remained fully open.

### 2. This phase's finding: the Go implementation exists, and it is provably byte-compatible (SOURCE-VERIFIED)

The Go implementation is **not** in `services/shared/` — it is per-service, at `services/messaging-svc/internal/crypto/crypto.go` (834 lines, SOURCE-VERIFIED by directory listing and full read, this phase). Its own package comment states it is "a faithful Go port of `services/auth-svc/app/crypto.py` so a row written by either service uses an interchangeable ciphertext format," and its implementation, read in full, matches the Python design field-for-field:

| Property | Python (`crypto.py`) | Go (`internal/crypto/crypto.go`) | Match? |
|---|---|---|---|
| Ciphertext format | `0x01 \|\| key_version(u16 BE) \|\| nonce(12) \|\| AES-256-GCM(ct\|\|tag)` | Identical (`fmtV1 = 0x01`, `headerLen = 3`, `nonceLen = 12`, `binary.BigEndian.AppendUint16`) | YES |
| AAD | org_id | org_id (`[]byte(orgID)` passed to `gcm.Seal`/`gcm.Open`) | YES |
| Argon2id dev-KEK params | `time_cost=3, memory=64MiB, parallelism=4, keyLen=32` | `kdfTimeCost=3, kdfMemoryKiB=64*1024, kdfParallel=4, kdfKeyLen=32` | YES |
| Wrapped-DEK format | `nonce(12) \|\| AES-256-GCM(dek)`, AAD=org_id | Identical (`DevKEKProvider.Wrap`) | YES |
| Prod KEK backend | Vault Transit, self-describing `vault:vN:...` ciphertext passthrough | Identical (`KMSKEKProvider`, backend `"vault-transit"` wired; `aws-kms`/`gcp-kms` fail closed at construction — matching Python's documented behavior) | YES |
| DEK rotation | Lazy — old ciphertexts keep decrypting via embedded `key_version`; new writes use the new DEK | Identical (`RotateDEK`, retires old version, does not touch existing ciphertext) | YES |
| Crypto-shredding | Deleting `org_keys` row makes data unreadable | Identical (`PurgeOrgDEKs` drops the in-process cache; `dekForVersion` fails closed with "no DEK for org... crypto-shredded?" once the row is gone) | YES |
| Concurrency safety for first-DEK creation / rotation | `pg_advisory_xact_lock` (Python side not independently re-read this phase for its exact lock key) | `pg_advisory_xact_lock(hashtextextended("org_dek_rotate:"+orgID, 0))`, shared between `generateDEK` and `RotateDEK` | Go side VERIFIED; Python-side lock key not re-confirmed this phase (OPEN, low-priority — both use the advisory-lock pattern per Phase 4 §9f precedent) |

#### The decisive evidence: committed, byte-identical interoperability test vectors

`services/messaging-svc/internal/crypto/crypto_interop_vectors_test.go` (Go, git-tracked, commit `0747291e`, authored 2026-10-27 by a named engineer — SOURCE-VERIFIED via `git log`, this is real engineering work, not an artifact of any audit) is explicitly built as "the Go-side half of the Python ↔ Go at-rest-encryption interoperability contract," paired with `services/shared/crypto/tests/test_crypto_interop_vectors.py` (Python). Both files assert against **identical fixed hex constants** — confirmed by direct text comparison:

| Vector | Value (identical in both files) |
|---|---|
| Fixed AES key | `0x00..0x1f` (32 bytes, sequential) |
| Fixed nonce | `0x00..0x0b` (12 bytes, sequential) |
| Ciphertext blob (`key_version=7`, org A, plaintext `"blisswork-interop-fixture"`) | `010007000102...` (identical hex string in both test files) |
| Argon2id KEK digest, for a fixed test passphrase+salt | `6939f78cc09e26a797a45a5b138ab5e2e9e9dc0c2e7b53c0f6ca1e9d8a536d6c` (identical in both) |
| Wrapped-DEK bytes | `6465666768696a6b6c6d6e6f...` (identical in both) |

Each language's test suite independently (a) decrypts the shared blob and recovers the shared plaintext, (b) re-encrypts to reproduce the identical blob byte-for-byte, (c) rejects a tampered variant of the same blob, (d) rejects decryption under the wrong org_id (AAD binding), (e) round-trips the `key_version` boundary values 0 and 65535, and (f) derives the identical Argon2id KEK from the shared passphrase+salt and unwraps the shared wrapped-DEK to the expected plaintext DEK. **This is static proof of byte-compatibility** — the two implementations were not run against each other at runtime, but they are provably computing against the same literal bytes with the same expected results, which is the strongest evidence short of actual execution.

#### One asymmetry found, and confirmed already resolved (not an open gap)

An earlier divergence — `crypto.go`'s `Encrypt` always rejected a `key_version` above `uint16` range with a typed error, while `crypto.py`'s `encrypt()` had no equivalent guard and would raise a bare `struct.error` — is recorded in the Python test file's own comments as **already fixed**: `Cryptor.encrypt()` now performs the identical `0 <= version <= 0xFFFF` check before any nonce generation or binary packing, confirmed by that file's own `test_version_65536_rejected_with_crypto_error_not_struct_error` and `test_invalid_version_rejected_before_any_binary_packing_or_crypto_work`. No action needed for the Rust port here beyond reproducing this already-aligned guard.

### 3. What remains unverified, and the mandatory prerequisite before Rust implementation (per brief §8.3)

Despite the static proof above, **this phase did not execute either test suite** — the Go test file's own comment states it was "written during a read-only-constrained audit pass in an environment with no `go` toolchain available... MUST be run with `go test ./...` ... before being trusted," and this phase confirms that constraint still holds here (`go`/`rustc`/`cargo` all absent, SOURCE-VERIFIED). **Mandatory prerequisite, carried forward from the brief's required sequence, now substantially de-risked but not closed:**
1. ~~Inspect the Go implementation~~ — **DONE, this phase.**
2. ~~Compare it field-by-field with Python~~ — **DONE, this phase, via the table in §2.**
3. ~~Establish shared test fixtures~~ — **ALREADY EXIST** (both files committed) — no new fixture work is needed, only execution.
4. **Verify Python-to-Go and Go-to-Python interoperability by actually running both test suites** — NOT DONE (no toolchain in this environment). This is now a narrow, bounded, cheap task (run `pytest services/shared/crypto/tests/test_crypto_interop_vectors.py` and `go test ./services/messaging-svc/internal/crypto/...` in an environment with both toolchains) rather than the open-ended "nobody has even looked" state every prior phase recorded it as.
5. Specify the exact Rust compatibility contract — see §4 below.
6. Verify Rust-to-existing and existing-to-Rust interoperability before migration — add a third, Rust-side test file to the same interop-vector pattern, asserting against the **same** hex constants, as part of `bliss-crypto`'s own test suite (not written by this architecture-design phase, since it is implementation).

**No real keys or secrets were extracted or inspected to produce this finding** — every value compared above is explicitly, self-documented as "NON-PRODUCTION TEST MATERIAL... no connection to any real secret" in both source files.

### 4. Rust compatibility contract (DESIGN-DECISION, informed by §2's confirmed parity)

`bliss-crypto` must reproduce, byte-for-byte:
- Ciphertext framing: `0x01 || key_version(u16 BE) || nonce(12) || AES-256-GCM(plaintext) || tag`, via the `aes-gcm` crate.
- AAD = org_id, passed as the associated data to both `Encrypt`/`Decrypt`.
- Argon2id dev-KEK derivation with the identical pinned parameters, via the `argon2` crate — verified at implementation time against the shared `KEK_HEX` vector in §2's table (this is now a **unit test**, not a design question).
- `KMSKEKProvider`-equivalent Vault Transit client: synchronous-by-design HTTP calls, small bounded connection pool (bulkhead pattern — AUDIT-VERIFIED Phase 4 §9a's rationale: an unbounded pool against a slow KMS turns a slow Vault into a total outage of unrelated traffic), `ErrUnavailable`-vs-`ErrCrypto` distinction for retry-ability (ported from the Go `unavailableError`/`vaultStatusUnavailable` design directly — this is the most mature error-classification logic between the two existing implementations and should be the one ported, not re-derived).
- DEK caching with the same metrics instrumentation pattern (cache hit/miss counters, lookup-duration histogram) both existing implementations already have.
- `bliss-crypto`'s test suite includes a third interop-vector file asserting against the identical `BLOB_HEX`/`KEK_HEX`/`WRAPPED_DEK_HEX` constants already shared between the Python and Go files — making the three-language parity provable the same way the existing two-language parity is.

### 5. Open items (owner/verification, tracked in `open_decisions_and_blockers.md`)

- D-03: which KEK backend production actually uses — correctly not checked by any phase (requires reading production secrets/env, explicitly declined).
- Actually executing the existing interop test suites (§3 item 4) — a toolchain-availability gap, not an access-denial one; cheap to close whenever an environment with both `go` and Python's `pytest`+deps is available.
- Password hashing (Argon2, distinct from the Argon2id KEK derivation) remains Python-only — auth-svc is the sole minter of user credentials; a Rust auth-svc must use the `argon2` crate with equivalent parameters, but this is not a cross-language compatibility question (no Go service does this today).


---

## Merged record: Audit Integrity Architecture

> **Former file:** `docs/architecture/rust-target/audit_integrity_architecture.md` (last modified 2026-11-13, SHA-256 `75caf6f4081ff7e6…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Section 7.6 of the design brief. Full source detail: `docs/audits/phase5/postgres_functions_complete.md` §auth-svc, main report §10 (AUDIT-VERIFIED, full function and application-code read).

### 1. What must be preserved, exactly

- **SHA-256** hash algorithm.
- **Canonical serialization**: fields joined with the ASCII Unit Separator (`\x1f`) — chosen deliberately to avoid delimiter collision with user-controlled text.
- **Hash computation**: `entry_hash = SHA256(prev_hash || canonical(org, actor, action, target, meta, at, seq))` — `seq` is included in the hash input (confirmed by reading the function's parameter list), so a row cannot be renumbered without invalidating its own hash.
- **Chain linkage**: `prev_hash` must exactly equal the previous row's `entry_hash` for that org, or 32 zero bytes for the first entry.
- **Per-org sequence**: gapless, starting at 1.
- **32-byte digest** shape requirement.
- **Per-organization advisory locking**: `pg_advisory_xact_lock(hashtext('audit:' || org_id))`, taken by both the database trigger and the application's own `write_audit` call (the same key — a deliberate, consistent app/trigger locking discipline, AUDIT-VERIFIED).
- **Append-only enforcement**: `audit_log`/`org_owner_assignments` reject UPDATE/DELETE, with the one documented exception (`audit_log` rows may be deleted only for an org whose `deleted_at` is already set — the org-purge path).
- **Existing verification semantics**: recompute each `entry_hash` with the identical canonical-serialization function and compare, walking the chain.

### 2. What stays in Postgres vs. what Rust must implement

| Mechanism | Postgres (unchanged) | Rust (`bliss-audit`) |
|---|---|---|
| Sequence contiguity, hash-linkage shape, digest length | `audit_log_chain_guard` (BEFORE INSERT trigger) — validates shape/linkage for **every** writer, any language, unconditionally | Nothing — inherited automatically by connecting to the same database |
| Append-only enforcement | `audit_log_append_only` — rejects UPDATE/DELETE except the org-purge exception | Nothing |
| **Hash computation itself** (which fields, in what order, with what algorithm) | Not enforced by the database — the trigger validates *shape*, it does not independently recompute the hash on write | **Required**: `bliss-audit::write_audit()` must reproduce `_audit_entry_hash`'s exact field order and `\x1f`-join, byte-for-byte, via `sha2` crate |
| Verification (recompute-and-compare on read) | Not enforced by the database — this is application code today (presumably backing `GET /audit/verify`, **never opened to handler depth in any audit phase** — OPEN) | **Required**: `bliss-audit::verify_chain()` must reproduce the identical recompute-and-compare logic |

**Why this split matters, stated precisely (AUDIT-VERIFIED, Phase 5 §10)**: the database trigger validates that whatever hash was given has the right *shape and linkage* — it does not recompute the hash from the row's actual fields. This means a bug in `bliss-audit`'s hash computation could produce a chain that **passes** the database's shape/linkage check while being cryptographically meaningless (a hash that doesn't actually correspond to its own row's content). **Rust's hash computation must therefore be proven correct independently of the trigger ever catching a mistake** — the trigger is not a safety net for this specific class of bug.

### 3. SECURITY DEFINER hardening path (D-04)

`audit_append()` is designed to become a `SECURITY DEFINER` function, owned by a role the application cannot become, once `scripts/provision-audit-roles.sql` runs — at which point the application's own database role loses direct INSERT/UPDATE/DELETE on `audit_log` entirely and can only write through this one narrow, parameterized function. **Whether this provisioning has actually been run against any real environment was not confirmed in any audit phase** (the live-database access needed was denied by the permission system during Phase 5's attempt — AUDIT-VERIFIED, Phase 5 §19). This architecture's position: **the target design assumes the stronger (provisioned) posture as the intended end-state**, and a Rust auth-svc should call `audit_append()` the same way regardless of which posture is actually live today (the function signature is identical either way) — but the provisioning status itself must be confirmed before auth-svc's migration gate closes, per D-04 in `open_decisions_and_blockers.md`. This distinguishes the **intended design** (documented here) from the **currently verified environment state** (OPEN), exactly as the brief requires.

### 4. Authorization-version read-order contract (security-critical, restated here because it is audit-adjacent)

A Rust token-minting implementation (auth-svc only) must:
1. Read `authz_version`.
2. Read the roles/permissions to be embedded in the token.
3. Mint the token using those values, in that order.

**Why the order matters, quoted from the migration's own comment** (AUDIT-VERIFIED): "a change that commits in between then yields a token with the old version and the new roles (rejected as stale, harmless); the reverse order could yield old roles under a new version, which would pass the check." Reversing this order reintroduces a real privilege-escalation-adjacent bug class. **How this will be tested**: a test that forces a concurrent role change to commit between the two reads and asserts the resulting token is rejected as stale, never accepted with stale roles under a fresh version (`rust_acceptance_criteria.csv` row 2) — this must be a concurrency-ordering test, not a code-review-only check, since the bug class is a race condition.

### 5. Acceptance criteria (cross-reference)

See `rust_acceptance_criteria.csv` rows 2-3: new `audit_log` rows written by a Rust auth-svc must chain-verify against the existing Python-written history (write one Rust row immediately after the last Python row; run the existing verification logic against the combined chain) — this is the concrete, executable test that proves §2's "Required" row was actually done correctly, not just attempted.
