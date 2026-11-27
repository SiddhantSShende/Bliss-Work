# Database Architecture

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `docs/architecture/rust-target/database_migration_strategy.md` | [Database Migration Strategy (Schema Evolution Policy)](#merged-record-database-migration-strategy-schema-evolution-policy) | `022573c77ae608d9` |
> | `docs/architecture/rust-target/postgres_trigger_preservation.md` | [PostgreSQL Trigger and Function Preservation](#merged-record-postgresql-trigger-and-function-preservation) | `b5ba9c2cc3690e12` |
> | `docs/architecture/rust-target/rls_and_tenant_isolation_design.md` | [Row-Level Security and Tenant Isolation Design](#merged-record-row-level-security-and-tenant-isolation-design) | `8f830ba9f92300f0` |
> | `docs/architecture/rust-target/outbox_and_background_jobs.md` | [Outbox Pattern and Background Jobs](#merged-record-outbox-pattern-and-background-jobs) | `4248db2b2c2e8a99` |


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
2. Call the owning service's internal HTTP API (sticky-relay→sticky-svc, etc. — see `kafka_event_architecture.md` (section "Merged record: Internal Service Communication")).

**This is a hard constraint for the Rust migration**: no Rust service may be granted a connection string or role for a database it does not own.

## 4. Transaction boundaries and connection-pool requirements

- One `sqlx::PgPool` per service, matching today's one-role-per-database model.
- For the 6 RLS-protected databases, every request-scoped unit of work must run inside a single `sqlx::Transaction`, with `SET LOCAL app.org_id = $1` issued as that transaction's first statement — see `database_architecture.md` (section below) for the full mandatory design.
- Pool sizing: current services connect directly to Postgres with no pgbouncer-equivalent (confirmed, Phase 2 §4b); observed connection counts were low (44 of `max_connections=200`, 22%) but in a near-zero-load sandbox (Phase 3 §1) — treat as a provisional starting point only, not a load-tested ceiling (`mixed_fleet_and_rollback_strategy.md` (section "Merged record: Testing and Acceptance Architecture") (section "Merged record: Performance and Capacity Requirements")).
- No service runs as a superuser or table-owning role; this is both today's reality (AUDIT-VERIFIED, Phase 2 §4a) and a **hard requirement** for every owner-invariant trigger, RLS policy, and the audit-chain's `SECURITY DEFINER` hardening to keep working (`database_architecture.md` (section below) §1).

## 5. Schema evolution policy

See `database_architecture.md` (section below) for the full policy. Summary: keep the existing per-service `migrations/` directory and SQL-file convention; keep `scripts/check-migrations.mjs`/`check-migrations-policy.mjs`'s existing CI gate (SOURCE-VERIFIED, this phase — both scripts exist in `scripts/`); do not introduce a second, Rust-specific migration tool/format per service.

## 6. What this document explicitly does not do

- It does not propose consolidating any of the 9 databases.
- It does not propose removing any database's RLS/trigger mechanism.
- It does not resolve D-01/D-02/D-03/D-04 — those remain OWNER-DECISION, tracked in `README.md` (section "Merged record: Final Architecture Readiness Report") (section "Merged record: Open Decisions and Blockers").

## 7. Constraint-level detail — known gap carried forward

Only messagingdb's CHECK constraints were sampled in detail (15 of 932 raw rows, confirming real business-rule checks exist alongside NOT-NULL-derived rows: a 100MB attachment-size ceiling, ~12 enum-style `= ANY(ARRAY[...])` checks). The other 8 databases' CHECK-constraint composition is counted but not sampled (OPEN, carried from Phase 4/5 — `database_constraints_complete.csv`). **Rust migration implication, DESIGN-DECISION**: before any service's Rust port begins, its own CHECK constraints must be sampled with `pg_get_constraintdef` and used as the authoritative source for that service's Rust `enum` type definitions — do not re-derive value sets from application code alone (this is a per-service migration-gate item, see `mixed_fleet_and_rollback_strategy.md` (section "Merged record: Service Migration Gate Template")).


---

## Merged record: Database Migration Strategy (Schema Evolution Policy)

> **Former file:** `docs/architecture/rust-target/database_migration_strategy.md` (last modified 2026-11-13, SHA-256 `022573c77ae608d9…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Section 7.7 of the design brief. DESIGN-DECISION throughout. No executable SQL migration is produced here, per the architecture-only constraint.

### 1. Keep the existing migration mechanism

**Decision**: each service keeps its own `migrations/` directory of hand-written, numbered SQL files, run by whatever runner the service's language currently uses (Python services' own migration runner, Go services' own, confirmed per-service by the existing `migrations/` directories — AUDIT-VERIFIED). A Rust port of a service inherits that service's existing migration history unchanged and continues adding new migrations in the same numbered-SQL-file format. **No new, Rust-specific migration DSL or tool is introduced** — `sqlx migrate` is available but not adopted as the house convention, specifically to avoid a second migration format existing per service during the mixed-fleet window (`mixed_fleet_and_rollback_strategy.md`).

**Rationale**: `scripts/check-migrations.mjs` and `scripts/check-migrations-policy.mjs` already provide a CI-enforced migration-backcompat gate across the whole repository (SOURCE-VERIFIED, this phase — both files exist at `services/../scripts/`; AUDIT-VERIFIED as part of the `migration-backcompat` CI job, Phase 1 §1). Changing the migration mechanism per service as part of a Rust port would require either reworking this CI gate per-service during the transition or losing its coverage for exactly the services being ported — neither is justified by anything in the brief's requirements.

### 2. Expand-and-contract for every schema change touching a service mid-migration

For any service with a live Python/Go implementation still receiving traffic during its own Rust port (the strangler window, see `mixed_fleet_and_rollback_strategy.md`):
1. **Expand**: add new columns/tables as nullable/additive; never rename or drop a column the old implementation still reads.
2. **Dual-write period**: both implementations (old language, new Rust) must be able to read and write the expanded schema correctly — verified per the service's migration gate (`service_migration_gate_template.md`).
3. **Contract**: only after full cutover to the Rust implementation (old language's deploy fully removed) may a column be dropped or renamed, in a subsequent migration.

### 3. Backward and mixed-version compatibility

A migration must never require the old (Python/Go) and new (Rust) implementations to be deployed atomically — Postgres migrations and service deploys are already decoupled in the current system (confirmed by the existing `migration-backcompat` CI job's very existence, which tests exactly this property today). This property is preserved, not introduced.

### 4. Rollback safety

Every migration must have a tested rollback path (matching whatever convention the existing `migration-backcompat` CI job already checks for — not independently re-derived here, since this is existing CI behavior being extended to Rust-service migrations, not redesigned). A Rust service's first migration (if any schema change is needed to support the port itself, which is not expected for most services since the Rust port should initially target the *existing* schema unchanged) must be forward/backward compatible with the Python/Go version still running during canary rollout.

### 5. Index creation strategy

New indexes required by a Rust port's query patterns (if a Rust service's query shape differs meaningfully from its predecessor's) must be created with `CREATE INDEX CONCURRENTLY` to avoid locking production tables — standard Postgres practice, not currently verified as the existing convention (OPEN — the existing migration files were not checked for this specific pattern in any audit phase) but required going forward regardless of what the existing convention turns out to be.

### 6. Data backfills

No data backfill is anticipated for most services, since the Rust port targets the existing schema as-is. The two services with a currently-undecided gap (billing-svc/notification-svc/email-worker's tenant-isolation mechanism, D-01/D-02) may require a backfill-free RLS-enablement migration (adding `ENABLE ROW LEVEL SECURITY` + the standard `apply_org_isolation()` policy to existing tables) **if and only if** the owner decision in `open_decisions_and_blockers.md` resolves toward adding it. That migration is additive (RLS being enabled does not change existing data) and backward-compatible (the old application code does not set `app.org_id` and so would see zero rows if it ran under a role that also had `FORCE ROW LEVEL SECURITY` applied without updating its connection code first) — meaning **this specific migration must be sequenced with the Rust cutover of the affected service, not run independently against the still-live Python/Go version**, since the old code has no concept of the session variable RLS depends on.

### 7. Constraint introduction

New CHECK/FK constraints discovered necessary during a service's Rust port (e.g. closing a previously-undiscovered business-rule gap) follow standard Postgres safe-migration practice: add as `NOT VALID`, validate separately (`VALIDATE CONSTRAINT`) to avoid a long table lock, consistent with the existing CASCADE/NO ACTION fidelity requirement in `database_architecture.md` §2.

### 8. Migration ordering and ownership

Each service's migrations remain owned by that service's team/codeowners, exactly as today (one `migrations/` directory per service, no shared migration namespace). A Rust port does not introduce a cross-service migration dependency.


---

## Merged record: PostgreSQL Trigger and Function Preservation

> **Former file:** `docs/architecture/rust-target/postgres_trigger_preservation.md` (last modified 2026-11-13, SHA-256 `b5ba9c2cc3690e12…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Section 7.4 of the design brief. Full source detail is in `docs/audits/phase5/postgres_functions_complete.md` and `postgres_triggers_complete.csv` (AUDIT-VERIFIED, every function body read in full) — this document states, per mechanism, whether Postgres continues enforcing it unchanged, whether Rust must add corresponding behavior, and the evidence/owner status.

### Standing recommendation (stated once; applies to every row below)

**Keep every trigger and RLS policy listed here in Postgres.** They are language-independent — a Rust service connecting to the same database inherits every guarantee automatically, with zero Rust code. The only way any guarantee is lost during migration is (a) a Rust service connects as a superuser or table-owning role, voiding the owner-invariants migration's own documented caveat, or (b) a schema "cleanup" during the port removes a trigger/policy. Both are avoidable by policy and by the migration-gate review in `service_migration_gate_template.md`, not by writing more Rust code (AUDIT-VERIFIED recommendation, Phase 5 `trigger_migration_requirements.md`).

### Per-mechanism disposition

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

### Preferred design, stated explicitly

The preferred design for every mechanism above where Postgres already enforces it is: **the Rust port changes nothing about the database layer, and gains the guarantee for free.** This is the lowest-risk option available in this migration, and the brief's own instruction ("do not move any of the database-enforced invariants... into Rust application code during the port unless there is a specific, stated reason to leave Postgres behind for that data") is followed exactly — no mechanism in the table above is proposed for a move into Rust application code.

### Confirmed negative (AUDIT-VERIFIED, Phase 5)

A targeted grep for `CREATE TRIGGER` across billing-svc's, notification-svc's, and email-worker's migration directories returned zero matches. These three services have no database-level integrity enforcement of any kind — not merely "RLS specifically is missing." This sharpens D-01/D-02's scope precisely: there is nothing partial to preserve for these three; the decision is binary (add a mechanism, or explicitly accept its absence).


---

## Merged record: Row-Level Security and Tenant Isolation Design

> **Former file:** `docs/architecture/rust-target/rls_and_tenant_isolation_design.md` (last modified 2026-11-13, SHA-256 `8f830ba9f92300f0…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Section 7.2-7.3 of the design brief. This is the single most security-critical document in this directory — read it before writing any Rust database-access code for any of the 6 RLS-protected services.

### 1. The existing mechanism (AUDIT-VERIFIED, Phase 5 §7a — full source read of the canonical copy, `task-svc/migrations/009_org_isolation.sql`)

A reusable `apply_org_isolation(target_table, org_column)` function, defined independently per service (one canonical copy per database — "a function lives in exactly one database," per the migration's own comment), does:
```sql
ALTER TABLE <target_table> ENABLE ROW LEVEL SECURITY;
ALTER TABLE <target_table> FORCE ROW LEVEL SECURITY;  -- required because the service's own role OWNS the table
CREATE POLICY ... USING (
    <org_column> = current_setting('app.org_id', true)::uuid
    OR current_setting('app.bypass_rls', true) = 'on'
) WITH CHECK (same);
```
**Fails closed**: an unset `app.org_id` session variable yields zero rows, not an error and not all rows — "a forgotten `SET LOCAL app.org_id` becomes a visible bug, not a silent leak" (the migration's own words, AUDIT-VERIFIED). `app.bypass_rls` is a deliberate escape hatch used only by trigger-raised, system-internal writers for the duration of their own statement (e.g. `call_participant_stints_track()` raises it to write the stints ledger) — **never** by ordinary request-path code.

Present in: authdb, integrationsdb, messagingdb, stickydb, taskdb, telemetrydb. **Absent in**: billingdb, notificationdb, emaildb (D-01/D-02, `open_decisions_and_blockers.md`).

### 2. Mandatory Rust design requirements (brief §7.2, items 1-10, answered)

| Requirement | Rust design |
|---|---|
| 1. Every tenant-scoped request establishes its organization context | `bliss-db::with_org_context(pool, org_id, f)` is the **only** sanctioned way any RLS-service's Rust code touches the database for a tenant-scoped operation — there is no lower-level pool-access escape hatch exposed to application code |
| 2. Context applied within the correct transaction | `SET LOCAL` is issued as literally the first statement on the `Transaction` object the closure then uses; `SET LOCAL`'s own Postgres semantics scope it to that transaction only — it cannot leak to a later statement in a different transaction on the same connection, because Postgres itself resets it at `COMMIT`/`ROLLBACK` |
| 3. Transaction-scoped session configuration equivalent to `SET LOCAL` | Literally `SET LOCAL` — no simulation needed; SQLx's `Transaction` type maps directly onto a single Postgres transaction, so there is no translation layer that could lose this property |
| 4. Never allow org context to leak between pooled connections | Guaranteed by (2)+(3): the connection returns to `PgPool` only after `COMMIT`/`ROLLBACK`, at which point Postgres has already reset the `SET LOCAL` value — the next borrower of that connection starts with no `app.org_id` set, which (per the fail-closed design) shows as zero rows, not another tenant's rows, if `with_org_context` is somehow bypassed |
| 5. Missing context handled fail-closed | Inherited automatically from the existing RLS policy design — no Rust-side code change can make this fail open, short of connecting as the table-owning role, which requirement (7) below forbids |
| 6. Carefully controlled bypass behavior | `bliss-db` does **not** expose a bypass helper to application code. The only legitimate bypass path is Postgres-side, inside the existing triggers (e.g. `call_participant_stints_track()`) — a Rust port of messaging-svc's trigger-maintained tables does not need its own bypass path at all, because the trigger (kept in Postgres) already does this |
| 7. Never use a superuser or table-owning role for ordinary requests | Hard requirement, stated in `database_architecture.md` §4 — a Rust service's connection string must use the same narrowly-privileged, non-owner role the current Python/Go service uses. This is a deployment-configuration property `bliss-db` cannot enforce in code; it must be an explicit, verified property of each service's Rust deployment config, checked as part of that service's migration gate |
| 8. Background jobs establish tenant context | Any Rust background job (outbox poller, scheduled task) that touches an RLS-protected table on behalf of a specific org must call `with_org_context` exactly like a request handler; a job that legitimately needs to act across all orgs (e.g. a maintenance binary) must either iterate per-org with context set each time, or run as a job explicitly authorized to use the system-internal bypass pattern — the same distinction the existing triggers already draw between ordinary writers and system-internal ones |
| 9. Transaction retries restore correct context | `with_org_context` re-issues `SET LOCAL` on every call — a retry is a brand-new call to `with_org_context` (a brand-new transaction), so there is no "stale context from a failed attempt" state to restore incorrectly. This is a structural property of the API, not a behavior callers must remember |
| 10. Cancellation/rollback leaves no session state behind | Covered by (2)-(4): Postgres resets `SET LOCAL` on any transaction end, including `ROLLBACK` triggered by a dropped future/cancelled Tokio task — SQLx's `Transaction::drop` issues an implicit `ROLLBACK` if neither `commit()` nor `rollback()` was called, so a cancelled Rust request cannot leave `app.org_id` set on a connection returned to the pool |

### 3. Databases without RLS (billingdb, notificationdb, emaildb) — explicit alternatives, not a silent gap

Per brief §7.3, carrying forward D-01/D-02 (`migration_decisions_required.md`) without resolving them here:

| Option | Description | When appropriate |
|---|---|---|
| A. Preserve application-level filtering, verified | Rust port adds an explicit `WHERE org_id = $1` (or equivalent) to every query, reviewed specifically for completeness during that service's migration gate, with no database-level backstop | If the owner confirms this was always the intentional model and a review finds no gap |
| B. Introduce approved RLS | Add `apply_org_isolation()` to the affected tables as part of (or immediately before) that service's Rust cutover, since the old Python/Go code has no `app.org_id`-setting convention and would see zero rows under `FORCE ROW LEVEL SECURITY` without being updated first — this makes RLS-enablement and Rust-cutover for these 3 services a single coordinated change, not two independent ones | If the owner decides the gap should be closed, consistent with Phase 5's recommended-option framing for D-01 |
| C. Accept the risk explicitly, documented | Ship the Rust port with the same absence of database-level tenant isolation, with an explicit, dated sign-off recorded in that service's migration gate artifact | Only with explicit owner sign-off; never as a silent default |

**This document does not choose between A/B/C** — that is D-01/D-02's owner decision. What it does fix: **whichever option is chosen, it must be chosen once, explicitly, before that service's Rust cutover**, and the choice must be recorded in `service_migration_gate_template.md`'s instance for that service, not left to whichever engineer happens to port the first query.

### 4. Operational note for `bliss-db`'s implementation (non-binding detail, for the implementation phase)

`SET LOCAL app.org_id` requires `app.org_id` to be parameterizable safely — Postgres does not allow bind parameters in `SET`. `bliss-db` must validate `org_id` is a well-formed UUID (reject anything else before constructing the SQL string) and use `format!("SET LOCAL app.org_id = '{org_id}'")` only after that validation, never interpolate an unvalidated value — this is the one place in the RLS design where a naive implementation could reintroduce an injection risk the existing Python/Go implementations presumably already guard against (not independently verified which exact guard each uses — OPEN, flag for the implementation phase to confirm against `services/task-svc/app/db.py`-equivalent code before writing `bliss-db`).


---

## Merged record: Outbox Pattern and Background Jobs

> **Former file:** `docs/architecture/rust-target/outbox_and_background_jobs.md` (last modified 2026-11-13, SHA-256 `4248db2b2c2e8a99…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Sections 10.2 and 5.9 of the design brief.

### 1. Existing pattern (AUDIT-VERIFIED, Phase 1 §8/§12, BW-04)

Nearly every service pairs an `outbox` table (transactional-outbox, written in the same transaction as the business change) with `consumed_events`/`idempotency_keys` tables on the consume side — a consistent, system-wide pattern, implemented independently per service per language (Python and Go each have their own poller code today, not shared). telemetry-svc is the one exception found with no `outbox` table — it appears to be a pure consumer/sink (INFERRED, not contradicted by any phase).

### 2. Target design: one shared `bliss-outbox` crate, not one implementation per service

**Decision**: a single `bliss-outbox` crate implements the poller loop once — `OutboxPoller::run(pool, kafka_producer, table_name)` — reused by every Rust service with an `outbox` table, instead of being reimplemented per service as today. This directly closes the Phase 1 §8 (BW-04) risk: "a Rust migration must reimplement this pattern per-service correctly... or risk silently reintroducing duplicate-delivery bugs this system has clearly already fixed once."

#### Poller behavior (preserves exactly)
1. Poll for unpublished outbox rows (`published_at IS NULL`) on an interval.
2. Publish each to its target Kafka topic.
3. Mark `published_at` on confirmed delivery.
4. Exponential backoff (`next_attempt_at`, 1s doubling to ~4 minutes — the exact policy found in `messagingdb`'s `0042_outbox_wakeup_and_backoff.sql`, AUDIT-VERIFIED Phase 5 §11) for rows Kafka rejects for a reason about the row itself, so a handful of permanently-unpublishable rows cannot starve the queue behind them — retried forever, never silently dropped, never blocking healthy rows.

#### Optional latency acceleration
Where the owning database has `outbox_wake_after_insert` (messagingdb only, confirmed) or a future equivalent is added, the Rust poller may additionally `LISTEN outbox_wake` and poll immediately on notification, matching the existing ~400ms p95 latency improvement this trigger was built for (AUDIT-VERIFIED measurement, Phase 5 §11: pre-trigger p50 159ms/p95 425ms/max 482ms). This is **optional** per `postgres_trigger_preservation.md` — a Rust port that only polls (no `LISTEN`) is still correct, just slower than the current best case; `rust_acceptance_criteria.csv` row 8 requires only that p95 not regress past the pre-trigger baseline, not that the trigger be used.

### 3. Idempotent-consumer side

Each service's `consumed_events`/idempotency-key table pattern is preserved per-service, via `bliss-kafka`'s consumer wrapper: before processing a message, check-and-insert into the service's own idempotency table in the same transaction as the business effect (or, where the existing design uses a separate dedup table read before the transaction, preserve that exact ordering rather than assuming the two are interchangeable — confirm per service during its migration gate).

### 4. Dedicated worker binaries — kept as separate binaries, not folded into main servers

| Current binary | Service | Rust target |
|---|---|---|
| email-worker's 2 Kafka consumers (invite, relay) | email-worker | 2 Tokio tasks in `rust/apps/email-worker`'s single binary (preserves today's single-process design) |
| `outbox_poller.py` | billing-svc | Uses `bliss-outbox` directly inside `rust/apps/billing-svc` |
| `refresh_worker.py`, `outbox_drain.py` | integrations-svc | Tokio background tasks inside `rust/apps/integrations-svc` |
| `schedule_worker.py` | task-svc | Tokio background task inside `rust/apps/task-svc` |
| `sweeper.py`, `reconcile.py` | telemetry-svc | Tokio background tasks inside `rust/apps/telemetry-svc` |
| sweep/redrive split (sticky-svc/sticky-relay) | sticky-svc, sticky-relay | Preserved as two separate services, exactly as today |
| `cmd/outbox-redrive` | ws-gateway | Separate small Rust binary `rust/apps/outbox-redrive` |
| `cmd/backfill-threads`, `cmd/prune-event-tables`, `cmd/gc-attachments`, `cmd/redrive-dead-letters` | messaging-svc | Separate small Rust binaries within `rust/apps/messaging-svc`'s crate, each its own `[[bin]]` target |
| Cross-service org-deletion purge (`org_purge_tables`/`org_purge.py` family) | auth-svc, task-svc, telemetry-svc, notification-svc | Each service's own Rust purge job, coordinated via events exactly as today — no central orchestrator introduced |

**Decision, per brief §5.9**: no new job-queue system (no Sidekiq/Celery-equivalent, no new scheduler) is introduced. Kafka-driven processing and the database outbox pattern are already sufficient for every background-job need found in the audits; adding a second messaging/job-queue system is explicitly not justified and not done.

### 5. Background job authentication and tenant context

Every background job above that touches an RLS-protected table must call `bliss-db::with_org_context` per org, exactly as request-path code does (`rls_and_tenant_isolation_design.md` §2, item 8) — a maintenance binary that needs to act across all orgs (e.g. `gc-attachments`) iterates per-org, setting context each time, rather than running under a bypass role.
