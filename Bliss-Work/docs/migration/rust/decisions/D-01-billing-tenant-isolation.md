# D-01 — Billing tenant isolation and database roles

**Status:** recommendation prepared; owner decision remains open
**Scope:** `billing-svc` only. No production policy, role, database, or traffic was changed.

## Exact unresolved question

Was the lack of database-enforced tenant isolation in billing intentional, and which
model is approved for the Rust service: application predicates only, PostgreSQL RLS,
or a documented risk acceptance? If RLS is selected, which tables and cross-tenant
jobs may use a system scope, and what rate-limit and rollback behavior is required?
The complete owner questions remain in [owner-decisions.md](../owner-decisions.md#d-01-billing-svc-and-d-02-email-worker-notification-svc-tenant-isolation).

## Repository evidence

- Billing's ten migrations define no RLS policies and the service does not establish
  an `app.org_id` transaction setting. The initial schema declares `org_id` as plain
  UUID columns, not cross-database foreign keys
  ([0001_billing_schema.sql](../../../../services/billing-svc/migrations/0001_billing_schema.sql)).
- Nine business tables are directly organization-keyed:
  `billing_accounts`, `credit_ledger`, `credit_purchases`,
  `org_billing_state`, `org_membership_billing`, `billing_renewal_runs`,
  `membership_renewal_runs`, `org_low_balance_alert_state`, and
  `support_donations`.
- `credit_purchase_attempts` has no `org_id`; it resolves through
  `purchase_id -> credit_purchases.id`. `outbox` has no `org_id`. Global/system
  tables include `credit_packages`, `billing_pricing`, `platform_operators`,
  `fx_rate_cache`, and migration bookkeeping.
- The existing data-access path includes org-scoped requests, follow-up lookups by
  row ID, payment-provider webhook resolution, renewal/reconciliation scans, and
  outbox publication. Those system paths cannot be treated as ordinary tenant
  requests. The verified source analysis is
  [d01-d02-security-model.md](../analysis/d01-d02-security-model.md).
- `/internal/v1/billing/*` is not end-user JWT-authenticated. Its handlers accept a
  service-specific `X-Internal-Token` from auth-svc and take `org_id` from the URL
  ([internal.py](../../../../services/billing-svc/app/routes/internal.py)). This is
  an explicit privileged service boundary; the URL parameter is not itself proof
  that the caller may act for that organization.
- The billing database role owns its schema. RLS without `FORCE ROW LEVEL SECURITY`
  would therefore not constrain that role. The current staging Compose harness uses
  the PostgreSQL bootstrap account and cannot prove runtime-role RLS behavior.
- No billing rate limiter is present in the service. An upstream limiter is not
  established by repository evidence.

## Recommended architecture

Recommend **RLS plus mandatory application-level organization predicates** (owner
option B), with a separate non-login system-scope path:

1. Enable and `FORCE ROW LEVEL SECURITY` on the nine organization-keyed tables.
   Policies should compare `org_id` with a transaction-local, fail-closed tenant
   context. Set that context from verified claims inside each transaction; never
   accept an organization setting supplied only by a request header or URL.
2. Keep explicit `org_id = $n` predicates on every tenant read, update, and delete,
   including follow-up-by-ID queries. RLS is a second barrier, not a replacement
   for auditable application scoping.
3. Add `org_id` to `credit_purchase_attempts`, backfill it only through its parent
   purchase, and enforce consistency with a composite foreign key or equivalent
   database constraint. Do not infer the organization from the gateway order ID.
4. Classify `outbox` rows before adding tenant policies. Tenant events should carry
   and validate an `org_id`; known global events should remain explicitly global.
   A narrowly privileged publisher should claim/publish rows without granting the
   normal API role cross-tenant table access. Do not assume every existing payload
   is tenant-owned until each event type is checked.
5. Keep pricing/catalog tables without tenant RLS, but grant only the required
   read/write operations. Restrict platform-operator writes to the existing
   platform-operator authorization path. Keep FX cache and migration metadata
   system-only.
6. Use a non-superuser runtime role that is neither table owner nor `BYPASSRLS`.
   Use a separate migration owner. Do not implement a caller-settable
   `app.bypass_rls` escape hatch. Prefer one transaction per business operation;
   apply tenant context with transaction-local scope before any tenant query.
7. For webhook resolution and scheduled scans, first authenticate/validate the
   external event or select a bounded candidate, then enter a per-organization
   transaction for tenant writes. Use a narrowly granted database function or
   separate system worker for cross-org candidate discovery and outbox publication;
   do not give the HTTP runtime role a general cross-tenant bypass.
8. Add rate limiting before cutover. The owner must select route classes, keys
   (IP/user/org), budgets, storage, and Redis-outage behavior; the recommendation
   is to require a limit for purchase/donation creation and other costly public
   operations, but not to invent numeric limits or fail-open/fail-closed behavior.

### Internal auth-svc route decision

The current internal token authenticates the calling service, not an end user or
individual organization. The owner must decide whether that trust boundary is
accepted:

| Option | Consequence | Security implication |
|---|---|---|
| Keep the dedicated service token and org-in-path contract (**recommended only with explicit acceptance**) | Preserves current auth-svc integration and idempotent membership updates. | Any holder of the token can request actions for any path org; require authenticated service identity, network restriction, strict route allowlist, UUID validation, and audit by caller/org/operation. Do not treat URL org as independent authorization. |
| Replace/augment it with a signed, audience-scoped assertion carrying org and operation | Stronger caller/tenant binding; requires a coordinated auth-svc contract change. | Enforce `aud=billing-svc`, expiry, issuer, and allowed operation; reject URL/claim mismatches. Key rotation and claim compatibility become deployment dependencies. |
| Keep the token but execute through a narrowly scoped database operation | Limits the DB role's reachable writes while preserving the HTTP contract. | The database operation must validate allowed state transitions; do not make the general API role a cross-tenant system role. |

Recommendation: do not silently change the legacy contract during migration. Preserve
it only if the owner accepts the service-token trust boundary and tests that the
token cannot be used by unrelated services; otherwise coordinate a signed,
audience-scoped contract before cutover. The Rust database role must not acquire a
general RLS bypass just to support these routes.

### Alternatives and consequences

| Option | Consequence | Security implication |
|---|---|---|
| A — application predicates only | Lowest schema/role change; all queries and jobs must be exhaustively audited. | One missed predicate exposes cross-org rows; no database backstop. |
| B — RLS plus app predicates (**recommended**) | Requires transaction context, role separation, schema changes, and a coordinated cutover. | Strongest defense in depth if the app role cannot bypass RLS; unsafe if the runtime owns tables or uses a privileged role. |
| C — explicit risk acceptance | No RLS migration; document residual exposure and compensating controls. | Deliberately accepts application-query mistakes as a tenant-isolation risk; requires named owner and expiry/review. |

## Migration, rollback, and owner approval

RLS cannot be enabled on production tables while the legacy Python process uses a
role that does not set tenant context: its requests/jobs could fail or tempt a
`BYPASSRLS` grant that defeats the control. First prove role behavior in a throwaway
database with production-equivalent grants, exercise the Rust path, and stage the
cutover/rollback sequence. Keep the Go implementation and its original access path
unchanged until an approved cutover. Do not treat a privileged legacy role as an
acceptable permanent rollback strategy.

**Owner approval required:** answers to D-01 questions 1–7 and the billing portion
of question 12, including the treatment of donations, global outbox events, the
auth-svc internal-token trust boundary, rate-limit policy, and any statutory
retention exception.
This document recommends a design; it does not select a business or security
decision on the owner's behalf.

## Required acceptance tests after approval

- Run every billing migration against a disposable PostgreSQL instance; assert the
  expected policies, `FORCE ROW LEVEL SECURITY`, grants, and non-owner /
  non-superuser / non-`BYPASSRLS` runtime role.
- Prove two-tenant read/write isolation, wrong-org row-ID access denial, missing
  context denial, and pool reuse/context reset.
- Exercise purchase-attempt parent/org consistency, webhook order resolution,
  renewal and reconciliation scans, low-balance jobs, donation workflows, and
  outbox publication under their approved scopes.
- Verify rollback in a disposable environment without granting the normal runtime
  role `BYPASSRLS`; test the legacy rollback path only under the explicitly approved
  temporary role/configuration.
- Differentially test API, payment, ledger, idempotency, retry, and event behavior
  against the Go/Python legacy contracts; test the approved limiter budgets and
  outage behavior.

**Service unblocked by approval:** billing-svc data-access and deployment design.
**Not unblocked by this decision:** other services or production cutover.

## Rust implementation implications (billing-svc is NOT_STARTED)

- Nothing is written, deliberately: the data-access layer differs by option. Under **B** the service uses `bliss-db` tenant scopes
  (transaction-local `app.org_id`, fail-closed) and system scopes for webhook/renewal/outbox work, and the startup check
  `require_forced_rls` for the nine tables; under **A** it would use the same API with no policies behind it; under **C** the same
  code plus the documented acceptance.
- Billing migrations are shared with the running Go/Python service through the migration ledger. A new RLS migration applied for Rust
  would also apply to the legacy process, which sets no tenant context, so it must not be applied to any shared database before cutover.
- No rate limiter exists in legacy billing; the Rust service must not invent one (see [D-06](D-06-task-svc-rate-limits.md)).

## Decision form (owner to complete)

| # | Decision | Options | Recommended | Owner answer |
|---|---|---|---|---|
| 1 | Tenant-isolation model for billing | A application predicates only / B RLS + predicates / C documented risk acceptance (named owner, expiry) | **B** | |
| 2 | Auth-svc internal token trust boundary (`X-Internal-Token`, org in URL) | keep service token with allow-list and audit / signed audience-scoped assertion / token plus narrow DB operation | keep token **only with explicit acceptance**, else signed assertion | |
| 3 | Treatment of `support_donations` and global outbox events | tenant-owned / explicitly global | classify each event type before any policy | |
| 4 | Rate limiting on purchase/donation/costly routes | route classes, keys, budgets, storage, Redis-outage behaviour | require a limit; owner supplies numbers and outage behaviour | |
| 5 | Retention exception for ledger/purchase data | statutory period, deletion on org delete | owner / legal to state | |
| 6 | Runtime DB role | non-owner, non-superuser, non-BYPASSRLS with separate migration owner | **yes** | |
| 7 | Rollback posture | disposable-environment proof first; no permanent privileged legacy role | **yes** | |

Unblocked by an answer: billing-svc data-access design only. Not unblocked: any deployment or traffic change.
