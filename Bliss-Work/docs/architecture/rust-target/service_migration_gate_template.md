# Service Migration Gate Template

Section 15.3 of the design brief: no service may be replaced until every item below is satisfied. This is a reusable checklist — each service's actual migration produces its own filled-in instance of this template (not created by this architecture-design phase, since filling it in for a specific service is implementation-adjacent discovery work, but the template itself and the general evidentiary bar for each item is defined here).

## Gate checklist

| # | Item | Evidentiary bar | Where the general requirement is specified |
|---|---|---|---|
| 1 | API contracts documented | Every route this service owns is at full contract depth (request/response schema, auth dependency verified by reading the handler, middleware chain, DB/Redis/Kafka operations) — not merely location-level (`method + path + file:line`) | `api_compatibility_architecture.md` §3 |
| 2 | Frontend consumers identified | Every `packages/shared` call site hitting this service's routes is identified, even if the full `packages/shared` surface enumeration (a separate, larger task) isn't complete | `frontend_compatibility_strategy.md` §2 |
| 3 | Database behavior documented | Table ownership, FK/cascade rules, CHECK-constraint enum definitions, partitioning strategy (if any) are all confirmed via `pg_get_constraintdef`/`information_schema`, not assumed from migration-file reading alone | `database_architecture.md` §2, §7 |
| 4 | RLS and trigger behavior preserved | For RLS-protected services: a test proving fail-closed behavior (no `org_id` context → zero rows) and a test proving cross-org isolation (org A's context cannot read org B's rows) both pass against the Rust implementation. For trigger-protected tables: each invariant is individually exercised and confirmed still enforced (attempt to violate it in a non-production test database; confirm rejection regardless of which language issued the SQL) | `rls_and_tenant_isolation_design.md`, `postgres_trigger_preservation.md` |
| 5 | Redis contracts known | Every key/channel family this service reads or writes is identified with its exact string, data type, and TTL — cross-referenced against `redis_architecture.md` §1's must-stay-identical list if applicable | `redis_architecture.md` |
| 6 | Kafka contracts known | Every topic this service produces/consumes is identified, and (if any event schema for that topic is not yet documented) that documentation is completed as part of this gate, not deferred past it | `kafka_event_architecture.md` §2 |
| 7 | Authentication and authorization verified | This service's JWT verification matches the canonical contract (`authentication_and_authorization_architecture.md`); any per-service authorization opt-in (e.g. Go's `AllowAdminsWhenOrgSuspended`) is explicitly documented, not silently dropped or silently added | `authentication_and_authorization_architecture.md` §1, §4 |
| 8 | Encryption requirements verified, if applicable | For the 5 services with `org_keys`: `bliss-crypto` usage proven against the shared interop-vector fixtures (executed, not merely read) for this specific service's data | `cryptography_and_key_management.md` |
| 9 | Business workflows traced sufficiently | Every workflow this service is the primary owner of (per `docs/audits/phase5/business_workflow_traceability.csv`) is traced at least to PARTIAL status if it was COMPONENT-ONLY before this service's migration began — a Rust port must not ship with *less* workflow understanding than the audits already achieved | `docs/audits/phase5/business_workflow_traceability.csv` |
| 10 | Existing tests and regression criteria identified | This service's existing test files (Python/Go) are translated to exercise the same scenarios against the Rust implementation — not rewritten from scratch with different coverage, and not skipped because "the framework changed" | `testing_and_acceptance_architecture.md` |
| 11 | Mixed-fleet compatibility demonstrated | The Rust implementation is proven to interoperate with every still-Python/Go service it depends on or is depended on by, for the duration this service will run in a mixed fleet | `mixed_fleet_and_rollback_strategy.md` |
| 12 | Rollback strategy documented | A specific, named rollback path exists (revert to the old deploy, re-point the edge, restore the old consumer group) and has been exercised at least once in a non-production environment | `mixed_fleet_and_rollback_strategy.md` §4 |

## Service-specific additions (where `service_migration_sequence.csv` names one)

A service's gate instance may add items beyond the 12 above where its own CSV row's "prerequisites" column names something specific (e.g. billing-svc's D-01 resolution, auth-svc's pre-written contract-test suite, ws-gateway's full invariant checklist walkthrough). These additions are not optional extras — they are this template's general items 1-12 made concrete for that service's specific risk profile, per `service_migration_blueprints.md`.

## What "gate passed" means

A service's gate is considered passed only when all 12 items (plus any service-specific additions) have a recorded, evidenced answer — not when the Rust code compiles, not when a manual smoke test succeeds, and not on a deadline. This is the operational enforcement mechanism behind `architecture_decision_records.md` ADR-11/ADR-14's non-negotiable invariant-preservation decisions: an implementation team cannot silently skip RLS verification or WebSocket backpressure invariant testing and still claim the service is "migrated."
