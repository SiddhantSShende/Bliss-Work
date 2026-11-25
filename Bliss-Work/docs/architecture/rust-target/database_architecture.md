# Database Architecture

Section 7.1 of the design brief. AUDIT-VERIFIED facts are cited directly; decisions are DESIGN-DECISION.

## 1. Hard constraint

**Preserve database-per-service ownership exactly.** No database is merged, no service gains cross-database write access, no schema is consolidated "to simplify Rust code." This is not a conservative default chosen out of caution alone — it reflects that database-per-service is the *strongest*-verified architectural property in the entire five-phase audit: 9 **physically separate** Postgres databases (not schemas), each with its own narrowly-privileged role, superuser granting `CONNECT` only (AUDIT-VERIFIED, Phase 2 §4a). Breaking this during a Rust port would be a deliberate regression with no corresponding requirement driving it.

## 2. Per-database ownership table

| Database | Owning service | RLS | Triggers | FKs | Migration ownership |
|---|---|---|---|---|---|
| authdb | auth-svc | YES (6 of 9 group) | 12 (owner invariants, authz bump, audit chain) | 1 | `services/auth-svc/migrations/` |
| billingdb | billing-svc | **NO (gap, D-01)** | 0 | 2 (both NO ACTION) | `services/billing-svc/migrations/` |
| emaildb | email-worker | **NO (gap, D-02)** | 0 | 0 | `services/email-worker/migrations/` |
| integrationsdb | integrations-svc | YES | 0 | 4 (2 CASCADE, 2 SET NULL) | `services/integrations-svc/migrations/` |
| messagingdb | messaging-svc | YES (+ table-specific policy on `call_participant_stints`) | 2 (outbox wake, call stints) | 11 (majority CASCADE) | `services/messaging-svc/migrations/` |
| notificationdb | notification-svc | **NO (gap, D-02)** | 0 | 0 | `services/notification-svc/internal/db/migrations/` |
| stickydb | sticky-svc | YES | 0 | 0 | `services/sticky-svc/migrations/` |
| taskdb | task-svc | YES | 0 | 8 (5 CASCADE, 3 NO ACTION) | `services/task-svc/migrations/` |
| telemetrydb | telemetry-svc | YES | 0 | 0 | `services/telemetry-svc/migrations/` |

Source: `docs/audits/phase5/database_integrity_complete.csv` and `database_constraints_complete.csv` (AUDIT-VERIFIED).

## 3. Permitted cross-service access: none

No service reads or writes another service's database directly, in any phase of the audit (AUDIT-VERIFIED, Phase 1 §8, Phase 2 §4a). Services that need another service's data either:
1. Own their own Kafka-consumed projection table (e.g. each of the 5 services with `org_keys` maintains its own independent copy, not a shared table) — DESIGN-DECISION: this pattern is kept exactly; a Rust port does not introduce a shared `org_keys` service, because crypto-shredding depends on each service's DEKs being independently deletable.
2. Call the owning service's internal HTTP API (sticky-relay→sticky-svc, etc. — see `internal_service_communication.md`).

**This is a hard constraint for the Rust migration**: no Rust service may be granted a connection string or role for a database it does not own.

## 4. Transaction boundaries and connection-pool requirements

- One `sqlx::PgPool` per service, matching today's one-role-per-database model.
- For the 6 RLS-protected databases, every request-scoped unit of work must run inside a single `sqlx::Transaction`, with `SET LOCAL app.org_id = $1` issued as that transaction's first statement — see `rls_and_tenant_isolation_design.md` for the full mandatory design.
- Pool sizing: current services connect directly to Postgres with no pgbouncer-equivalent (confirmed, Phase 2 §4b); observed connection counts were low (44 of `max_connections=200`, 22%) but in a near-zero-load sandbox (Phase 3 §1) — treat as a provisional starting point only, not a load-tested ceiling (`performance_and_capacity_requirements.md`).
- No service runs as a superuser or table-owning role; this is both today's reality (AUDIT-VERIFIED, Phase 2 §4a) and a **hard requirement** for every owner-invariant trigger, RLS policy, and the audit-chain's `SECURITY DEFINER` hardening to keep working (`postgres_trigger_preservation.md` §1).

## 5. Schema evolution policy

See `database_migration_strategy.md` for the full policy. Summary: keep the existing per-service `migrations/` directory and SQL-file convention; keep `scripts/check-migrations.mjs`/`check-migrations-policy.mjs`'s existing CI gate (SOURCE-VERIFIED, this phase — both scripts exist in `scripts/`); do not introduce a second, Rust-specific migration tool/format per service.

## 6. What this document explicitly does not do

- It does not propose consolidating any of the 9 databases.
- It does not propose removing any database's RLS/trigger mechanism.
- It does not resolve D-01/D-02/D-03/D-04 — those remain OWNER-DECISION, tracked in `open_decisions_and_blockers.md`.

## 7. Constraint-level detail — known gap carried forward

Only messagingdb's CHECK constraints were sampled in detail (15 of 932 raw rows, confirming real business-rule checks exist alongside NOT-NULL-derived rows: a 100MB attachment-size ceiling, ~12 enum-style `= ANY(ARRAY[...])` checks). The other 8 databases' CHECK-constraint composition is counted but not sampled (OPEN, carried from Phase 4/5 — `database_constraints_complete.csv`). **Rust migration implication, DESIGN-DECISION**: before any service's Rust port begins, its own CHECK constraints must be sampled with `pg_get_constraintdef` and used as the authoritative source for that service's Rust `enum` type definitions — do not re-derive value sets from application code alone (this is a per-service migration-gate item, see `service_migration_gate_template.md`).
