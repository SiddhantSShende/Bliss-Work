# Database Migration Strategy (Schema Evolution Policy)

Section 7.7 of the design brief. DESIGN-DECISION throughout. No executable SQL migration is produced here, per the architecture-only constraint.

## 1. Keep the existing migration mechanism

**Decision**: each service keeps its own `migrations/` directory of hand-written, numbered SQL files, run by whatever runner the service's language currently uses (Python services' own migration runner, Go services' own, confirmed per-service by the existing `migrations/` directories — AUDIT-VERIFIED). A Rust port of a service inherits that service's existing migration history unchanged and continues adding new migrations in the same numbered-SQL-file format. **No new, Rust-specific migration DSL or tool is introduced** — `sqlx migrate` is available but not adopted as the house convention, specifically to avoid a second migration format existing per service during the mixed-fleet window (`mixed_fleet_and_rollback_strategy.md`).

**Rationale**: `scripts/check-migrations.mjs` and `scripts/check-migrations-policy.mjs` already provide a CI-enforced migration-backcompat gate across the whole repository (SOURCE-VERIFIED, this phase — both files exist at `services/../scripts/`; AUDIT-VERIFIED as part of the `migration-backcompat` CI job, Phase 1 §1). Changing the migration mechanism per service as part of a Rust port would require either reworking this CI gate per-service during the transition or losing its coverage for exactly the services being ported — neither is justified by anything in the brief's requirements.

## 2. Expand-and-contract for every schema change touching a service mid-migration

For any service with a live Python/Go implementation still receiving traffic during its own Rust port (the strangler window, see `mixed_fleet_and_rollback_strategy.md`):
1. **Expand**: add new columns/tables as nullable/additive; never rename or drop a column the old implementation still reads.
2. **Dual-write period**: both implementations (old language, new Rust) must be able to read and write the expanded schema correctly — verified per the service's migration gate (`service_migration_gate_template.md`).
3. **Contract**: only after full cutover to the Rust implementation (old language's deploy fully removed) may a column be dropped or renamed, in a subsequent migration.

## 3. Backward and mixed-version compatibility

A migration must never require the old (Python/Go) and new (Rust) implementations to be deployed atomically — Postgres migrations and service deploys are already decoupled in the current system (confirmed by the existing `migration-backcompat` CI job's very existence, which tests exactly this property today). This property is preserved, not introduced.

## 4. Rollback safety

Every migration must have a tested rollback path (matching whatever convention the existing `migration-backcompat` CI job already checks for — not independently re-derived here, since this is existing CI behavior being extended to Rust-service migrations, not redesigned). A Rust service's first migration (if any schema change is needed to support the port itself, which is not expected for most services since the Rust port should initially target the *existing* schema unchanged) must be forward/backward compatible with the Python/Go version still running during canary rollout.

## 5. Index creation strategy

New indexes required by a Rust port's query patterns (if a Rust service's query shape differs meaningfully from its predecessor's) must be created with `CREATE INDEX CONCURRENTLY` to avoid locking production tables — standard Postgres practice, not currently verified as the existing convention (OPEN — the existing migration files were not checked for this specific pattern in any audit phase) but required going forward regardless of what the existing convention turns out to be.

## 6. Data backfills

No data backfill is anticipated for most services, since the Rust port targets the existing schema as-is. The two services with a currently-undecided gap (billing-svc/notification-svc/email-worker's tenant-isolation mechanism, D-01/D-02) may require a backfill-free RLS-enablement migration (adding `ENABLE ROW LEVEL SECURITY` + the standard `apply_org_isolation()` policy to existing tables) **if and only if** the owner decision in `open_decisions_and_blockers.md` resolves toward adding it. That migration is additive (RLS being enabled does not change existing data) and backward-compatible (the old application code does not set `app.org_id` and so would see zero rows if it ran under a role that also had `FORCE ROW LEVEL SECURITY` applied without updating its connection code first) — meaning **this specific migration must be sequenced with the Rust cutover of the affected service, not run independently against the still-live Python/Go version**, since the old code has no concept of the session variable RLS depends on.

## 7. Constraint introduction

New CHECK/FK constraints discovered necessary during a service's Rust port (e.g. closing a previously-undiscovered business-rule gap) follow standard Postgres safe-migration practice: add as `NOT VALID`, validate separately (`VALIDATE CONSTRAINT`) to avoid a long table lock, consistent with the existing CASCADE/NO ACTION fidelity requirement in `database_architecture.md` §2.

## 8. Migration ordering and ownership

Each service's migrations remain owned by that service's team/codeowners, exactly as today (one `migrations/` directory per service, no shared migration namespace). A Rust port does not introduce a cross-service migration dependency.
