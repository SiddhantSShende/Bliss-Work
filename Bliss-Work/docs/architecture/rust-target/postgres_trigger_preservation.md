# PostgreSQL Trigger and Function Preservation

Section 7.4 of the design brief. Full source detail is in `docs/audits/phase5/postgres_functions_complete.md` and `postgres_triggers_complete.csv` (AUDIT-VERIFIED, every function body read in full) — this document states, per mechanism, whether Postgres continues enforcing it unchanged, whether Rust must add corresponding behavior, and the evidence/owner status.

## Standing recommendation (stated once; applies to every row below)

**Keep every trigger and RLS policy listed here in Postgres.** They are language-independent — a Rust service connecting to the same database inherits every guarantee automatically, with zero Rust code. The only way any guarantee is lost during migration is (a) a Rust service connects as a superuser or table-owning role, voiding the owner-invariants migration's own documented caveat, or (b) a schema "cleanup" during the port removes a trigger/policy. Both are avoidable by policy and by the migration-gate review in `service_migration_gate_template.md`, not by writing more Rust code (AUDIT-VERIFIED recommendation, Phase 5 `trigger_migration_requirements.md`).

## Per-mechanism disposition

| Mechanism | Database | Postgres continues enforcing unchanged? | Rust application code required? | Schema change proposed? | Owner approval needed? |
|---|---|---|---|---|---|
| `orgs_owner_guard`, `orgs_owner_insert_guard`, `orgs_deleted_guard`, `user_roles_owner_guard`, `users_owner_guard`, `users_owner_mfa_guard` (owner/standing invariants) | authdb | YES | NO | NO | NO — but the Rust auth-svc's DB role must be verified non-superuser/non-owner, a deployment-config check, not a schema change |
| `audit_log_append_only`, `org_owner_assignments_append_only` | authdb | YES | NO | NO | NO |
| `authz_bump_user_roles`/`authz_bump_users`/`authz_bump_owner` (authorization-version bump, write side) | authdb | YES (the bump itself) | **YES — the token-minting read-order contract** (read `authz_version` strictly before the roles stamped into the same token; see `authentication_and_authorization_architecture.md` §3) | NO | NO |
| `audit_log_chain_guard` (hash-chain shape/linkage validation) | authdb | YES | **YES — `write_audit`'s hash computation and the verify-endpoint's recompute-and-compare must be reproduced byte-for-byte in Rust** (SHA-256, `\x1f`-joined canonical fields, including `seq` in the hash input) | NO | NO |
| `audit_append()` becoming `SECURITY DEFINER` once `scripts/provision-audit-roles.sql` runs | authdb | YES, if provisioned | NO (Rust calls the same function either way) | NO | **NO for the check itself; yes only if the answer is "not yet provisioned" and someone decides to run it** — this is D-04, see `open_decisions_and_blockers.md` |
| `apply_org_isolation()` / RLS policies | authdb, integrationsdb, messagingdb, stickydb, taskdb, telemetrydb | YES | **Operational requirement only** — Rust's `bliss-db` must `SET LOCAL app.org_id` per request (`rls_and_tenant_isolation_design.md`) | NO | NO |
| `outbox_wake_after_insert` (outbox→Kafka latency hint via `pg_notify`) | messagingdb | YES, if kept | OPTIONAL — a Rust outbox consumer may simply poll (accepting the pre-trigger p95 ≈425ms baseline) or implement a `LISTEN`/`NOTIFY` consumer for near-zero latency; either is acceptance-criteria-compatible (`rust_acceptance_criteria.csv` row 8) | NO | NO |
| `call_participant_stints_track()` (presence-interval ledger) | messagingdb | YES | NO — the Rust call-handling code does not need to remember to write stint records on any of its ~20 write paths | NO | NO |
| CHECK-constraint enum definitions (e.g. `calls_kind_check`, `attachments_size_bytes_check`) | messagingdb (sampled; others OPEN) | YES | NO — but Rust `enum` type definitions must be **derived from** these constraints, not re-derived from application code (`database_architecture.md` §7) | NO | NO |
| No trigger/RLS found at all | billingdb, notificationdb, emaildb | N/A — no mechanism exists to preserve | Rust inherits whatever tenant-isolation discipline the existing application code has today (not independently verified) | Possibly — see D-01/D-02 | **YES — D-01/D-02** |

## Preferred design, stated explicitly

The preferred design for every mechanism above where Postgres already enforces it is: **the Rust port changes nothing about the database layer, and gains the guarantee for free.** This is the lowest-risk option available in this migration, and the brief's own instruction ("do not move any of the database-enforced invariants... into Rust application code during the port unless there is a specific, stated reason to leave Postgres behind for that data") is followed exactly — no mechanism in the table above is proposed for a move into Rust application code.

## Confirmed negative (AUDIT-VERIFIED, Phase 5)

A targeted grep for `CREATE TRIGGER` across billing-svc's, notification-svc's, and email-worker's migration directories returned zero matches. These three services have no database-level integrity enforcement of any kind — not merely "RLS specifically is missing." This sharpens D-01/D-02's scope precisely: there is nothing partial to preserve for these three; the decision is binary (add a mechanism, or explicitly accept its absence).
