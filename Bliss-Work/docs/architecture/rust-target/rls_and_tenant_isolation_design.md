# Row-Level Security and Tenant Isolation Design

Section 7.2-7.3 of the design brief. This is the single most security-critical document in this directory — read it before writing any Rust database-access code for any of the 6 RLS-protected services.

## 1. The existing mechanism (AUDIT-VERIFIED, Phase 5 §7a — full source read of the canonical copy, `task-svc/migrations/009_org_isolation.sql`)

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

## 2. Mandatory Rust design requirements (brief §7.2, items 1-10, answered)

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

## 3. Databases without RLS (billingdb, notificationdb, emaildb) — explicit alternatives, not a silent gap

Per brief §7.3, carrying forward D-01/D-02 (`migration_decisions_required.md`) without resolving them here:

| Option | Description | When appropriate |
|---|---|---|
| A. Preserve application-level filtering, verified | Rust port adds an explicit `WHERE org_id = $1` (or equivalent) to every query, reviewed specifically for completeness during that service's migration gate, with no database-level backstop | If the owner confirms this was always the intentional model and a review finds no gap |
| B. Introduce approved RLS | Add `apply_org_isolation()` to the affected tables as part of (or immediately before) that service's Rust cutover, since the old Python/Go code has no `app.org_id`-setting convention and would see zero rows under `FORCE ROW LEVEL SECURITY` without being updated first — this makes RLS-enablement and Rust-cutover for these 3 services a single coordinated change, not two independent ones | If the owner decides the gap should be closed, consistent with Phase 5's recommended-option framing for D-01 |
| C. Accept the risk explicitly, documented | Ship the Rust port with the same absence of database-level tenant isolation, with an explicit, dated sign-off recorded in that service's migration gate artifact | Only with explicit owner sign-off; never as a silent default |

**This document does not choose between A/B/C** — that is D-01/D-02's owner decision. What it does fix: **whichever option is chosen, it must be chosen once, explicitly, before that service's Rust cutover**, and the choice must be recorded in `service_migration_gate_template.md`'s instance for that service, not left to whichever engineer happens to port the first query.

## 4. Operational note for `bliss-db`'s implementation (non-binding detail, for the implementation phase)

`SET LOCAL app.org_id` requires `app.org_id` to be parameterizable safely — Postgres does not allow bind parameters in `SET`. `bliss-db` must validate `org_id` is a well-formed UUID (reject anything else before constructing the SQL string) and use `format!("SET LOCAL app.org_id = '{org_id}'")` only after that validation, never interpolate an unvalidated value — this is the one place in the RLS design where a naive implementation could reintroduce an injection risk the existing Python/Go implementations presumably already guard against (not independently verified which exact guard each uses — OPEN, flag for the implementation phase to confirm against `services/task-svc/app/db.py`-equivalent code before writing `bliss-db`).
