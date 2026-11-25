# Audit Integrity Architecture

Section 7.6 of the design brief. Full source detail: `docs/audits/phase5/postgres_functions_complete.md` §auth-svc, main report §10 (AUDIT-VERIFIED, full function and application-code read).

## 1. What must be preserved, exactly

- **SHA-256** hash algorithm.
- **Canonical serialization**: fields joined with the ASCII Unit Separator (`\x1f`) — chosen deliberately to avoid delimiter collision with user-controlled text.
- **Hash computation**: `entry_hash = SHA256(prev_hash || canonical(org, actor, action, target, meta, at, seq))` — `seq` is included in the hash input (confirmed by reading the function's parameter list), so a row cannot be renumbered without invalidating its own hash.
- **Chain linkage**: `prev_hash` must exactly equal the previous row's `entry_hash` for that org, or 32 zero bytes for the first entry.
- **Per-org sequence**: gapless, starting at 1.
- **32-byte digest** shape requirement.
- **Per-organization advisory locking**: `pg_advisory_xact_lock(hashtext('audit:' || org_id))`, taken by both the database trigger and the application's own `write_audit` call (the same key — a deliberate, consistent app/trigger locking discipline, AUDIT-VERIFIED).
- **Append-only enforcement**: `audit_log`/`org_owner_assignments` reject UPDATE/DELETE, with the one documented exception (`audit_log` rows may be deleted only for an org whose `deleted_at` is already set — the org-purge path).
- **Existing verification semantics**: recompute each `entry_hash` with the identical canonical-serialization function and compare, walking the chain.

## 2. What stays in Postgres vs. what Rust must implement

| Mechanism | Postgres (unchanged) | Rust (`bliss-audit`) |
|---|---|---|
| Sequence contiguity, hash-linkage shape, digest length | `audit_log_chain_guard` (BEFORE INSERT trigger) — validates shape/linkage for **every** writer, any language, unconditionally | Nothing — inherited automatically by connecting to the same database |
| Append-only enforcement | `audit_log_append_only` — rejects UPDATE/DELETE except the org-purge exception | Nothing |
| **Hash computation itself** (which fields, in what order, with what algorithm) | Not enforced by the database — the trigger validates *shape*, it does not independently recompute the hash on write | **Required**: `bliss-audit::write_audit()` must reproduce `_audit_entry_hash`'s exact field order and `\x1f`-join, byte-for-byte, via `sha2` crate |
| Verification (recompute-and-compare on read) | Not enforced by the database — this is application code today (presumably backing `GET /audit/verify`, **never opened to handler depth in any audit phase** — OPEN) | **Required**: `bliss-audit::verify_chain()` must reproduce the identical recompute-and-compare logic |

**Why this split matters, stated precisely (AUDIT-VERIFIED, Phase 5 §10)**: the database trigger validates that whatever hash was given has the right *shape and linkage* — it does not recompute the hash from the row's actual fields. This means a bug in `bliss-audit`'s hash computation could produce a chain that **passes** the database's shape/linkage check while being cryptographically meaningless (a hash that doesn't actually correspond to its own row's content). **Rust's hash computation must therefore be proven correct independently of the trigger ever catching a mistake** — the trigger is not a safety net for this specific class of bug.

## 3. SECURITY DEFINER hardening path (D-04)

`audit_append()` is designed to become a `SECURITY DEFINER` function, owned by a role the application cannot become, once `scripts/provision-audit-roles.sql` runs — at which point the application's own database role loses direct INSERT/UPDATE/DELETE on `audit_log` entirely and can only write through this one narrow, parameterized function. **Whether this provisioning has actually been run against any real environment was not confirmed in any audit phase** (the live-database access needed was denied by the permission system during Phase 5's attempt — AUDIT-VERIFIED, Phase 5 §19). This architecture's position: **the target design assumes the stronger (provisioned) posture as the intended end-state**, and a Rust auth-svc should call `audit_append()` the same way regardless of which posture is actually live today (the function signature is identical either way) — but the provisioning status itself must be confirmed before auth-svc's migration gate closes, per D-04 in `open_decisions_and_blockers.md`. This distinguishes the **intended design** (documented here) from the **currently verified environment state** (OPEN), exactly as the brief requires.

## 4. Authorization-version read-order contract (security-critical, restated here because it is audit-adjacent)

A Rust token-minting implementation (auth-svc only) must:
1. Read `authz_version`.
2. Read the roles/permissions to be embedded in the token.
3. Mint the token using those values, in that order.

**Why the order matters, quoted from the migration's own comment** (AUDIT-VERIFIED): "a change that commits in between then yields a token with the old version and the new roles (rejected as stale, harmless); the reverse order could yield old roles under a new version, which would pass the check." Reversing this order reintroduces a real privilege-escalation-adjacent bug class. **How this will be tested**: a test that forces a concurrent role change to commit between the two reads and asserts the resulting token is rejected as stale, never accepted with stale roles under a fresh version (`rust_acceptance_criteria.csv` row 2) — this must be a concurrency-ordering test, not a code-review-only check, since the bug class is a race condition.

## 5. Acceptance criteria (cross-reference)

See `rust_acceptance_criteria.csv` rows 2-3: new `audit_log` rows written by a Rust auth-svc must chain-verify against the existing Python-written history (write one Rust row immediately after the last Python row; run the existing verification logic against the combined chain) — this is the concrete, executable test that proves §2's "Required" row was actually done correctly, not just attempted.
