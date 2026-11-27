# billing-svc Python-to-Rust migration

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `rust-services/billing-svc/REQUESTS.md` | [billing-svc: requests to the lead](#merged-record-billing-svc-requests-to-the-lead) | `b9395d33865b3db4` |


> **Update 2026-11-26 (verified against the repository).** `billing-svc` **is** a member of the `rust-services` Cargo workspace (it is listed in `rust-services/Cargo.toml`), contrary to the "not a workspace member" statements below, which describe the state when this document was written. Deployment and running state: [Current state at a glance](MIGRATION_STATUS.md#current-state-at-a-glance-verified-2026-11-26).


Updated 2026-11-23. **Status: IMPLEMENTATION_IN_PROGRESS, SOURCE ONLY.** Every Rust file listed below was written
without a compiler and has never been compiled, run or tested; nothing here claims it compiles or matches legacy
behaviour (it is "intended to match legacy `file:line`"). The crate is not a workspace member and has no
`Cargo.lock` entry (see `rust-services/billing-svc/REQUESTS.md`). The Python service and its ten migrations remain
the rollback path and the specification. **Owner decision D-01 is OPEN and was not decided**: no RLS policy, no
rate limiter, no new auth scheme and no schema change were added.

## 1. Legacy inventory and Rust mapping

Legacy: `services/billing-svc` (FastAPI, SQLAlchemy/asyncpg, aiokafka, httpx, structlog), 24 routes, 10 migrations,
one in-process worker (outbox poller), two CLI jobs.

### HTTP

| Legacy | Rust | Notes |
|---|---|---|
| `GET /healthz` `{"status":"ok"}` | `routes/health.rs` | no version key |
| `GET /readyz` | `routes/health.rs` | DB `SELECT 1` (failure = unhandled 500 as legacy), then 503 `not_ready` + missing Razorpay setting NAMES |
| `GET /metrics` | `routes/health.rs` | `bliss_http_metrics` recorder + shared-crate metrics |
| `GET /api/v1/billing/balance`, `/ledger` (`limit` 1..200 default 50, `before` cursor), `/balance/reconcile` (org_admin) | `routes/balance.rs` | |
| `GET|POST /packages`, `GET|PATCH /packages/{id}`, `GET /pricing`, `PUT /pricing/{key}` | `routes/catalog.rs` | writes need `platform_operators` row; pricing change also emits `billing.pricing_changed.v1` |
| `POST /purchases/quote`, `POST /purchases` (201, `Idempotency-Key`), `GET /purchases/{id}` (all org_admin) | `routes/purchases.rs` | quote in `pricing.rs`, FX in `fx.rs` |
| `POST /purchases/{id}/retry`, `/confirm` (org_admin) | `routes/resolution.rs` | |
| `GET /donations/limits`, `POST /donations` (201), `GET /donations` (`limit` 1..50 default 20, `before`), `GET /donations/{id}` (any member; no `confirm` route) | `routes/donations.rs` | donations via AEIV, see section 9 |
| `GET /internal/v1/billing/donations/pending`, `GET .../donations/{id}`, `POST .../donations/apply` | `routes/donations_internal.rs` | `X-Internal-Token`; AEIV state applied by `donation_sync.rs`; section 9 |
| `POST /webhooks/razorpay` | `routes/webhook.rs` | HMAC over raw bytes |
| `PUT /internal/v1/billing/orgs/{org_id}/init`, `POST|DELETE .../memberships/{user_id}` | `routes/internal.rs` | `X-Internal-Token` (`BILLING_INTERNAL_TOKEN`), 401 on mismatch / unset |
| unknown path / wrong method | `routes/mod.rs` | `{"detail":"Not Found"}` / `{"detail":"Method Not Allowed"}` (Starlette bodies, not the error envelope) |
| `RequestIDMiddleware`, `BodySizeLimitMiddleware` (1 MiB, Content-Length only, plain text 413/400), `CORSMiddleware(WEB_ORIGIN, credentials, `*`)` | `middleware.rs` | Starlette CORS reproduced (preflight 200/400, `Vary: Origin`, credentials header on every Origin request) |
| error envelope `{"error":{code,message,requestId[,details]}}`, pydantic 422 shapes | `bliss-error`, `error.rs`, `validate.rs`, `dto.rs` | FastAPI order: JSON decode -> auth dependencies -> all field errors in declaration order |

### Domain, workers, jobs

| Legacy | Rust | Notes |
|---|---|---|
| `ledger.py` (locked, idempotent grants/debits, exemptions, low-balance alert) | `ledger.rs`, `exemptions.rs` | alert event `membership.low_balance`, once per org per UTC day, re-armed on top-up |
| `purchase_settlement.py` (state machine) | `settlement.rs` | `validate_paid_amount` with exact decimals; `purchase:{id}` grant key |
| `purchase_order_orchestration.py`, `purchase_attempts.py` | `orders.rs` | 3-phase durable-receipt order creation |
| `razorpay.py` | `razorpay.rs` | create/find-by-receipt/get/list, checkout + webhook HMAC (hex, constant time, fail closed) |
| `fx.py`, `pricing_quote.py` | `fx.rs`, `pricing.rs`, `dec.rs` | no fallback rate; Decimal ROUND_HALF_UP |
| `renewal.py`, `membership_commitment.py` | `renewal.rs`, `commitment.rs`, `timeutil.rs` | trial/grace/suspend/recover, no back-charge |
| `reconciliation.py` | `reconciliation.rs` | ambiguous-order recovery + stale-purchase reconciliation |
| `outbox_helpers.py`, `outbox_poller.py` | `store/outbox.rs`, `bliss_outbox_worker` | topic `billing.events.v1` (key `orgId` or `orgId:userId`), `billing.pricing_changed.v1` (key = pricing key); lock key `taskboard:billing:outbox-drain`; 500 ms poll, batch 100, 1 MiB limit, 600 attempts, ack before mark |
| `jobs/run_renewals.py`, `jobs/run_reconciliation.py` | `jobs.rs` + `main.rs` | `billing-svc run-renewals [--dry-run]`, `billing-svc run-reconciliation [--dry-run] [--max-age-minutes N] [--limit N]` |
| `db.py` migrations (lock `billing-svc:migrations`, checksum ledger) | `bliss_db::migrate::run_with_lock_key` | migrations are reused unchanged from `services/billing-svc/migrations` |
| `config.py` (`_enforce_prod_safety`, Razorpay readiness) | `config.rs` | pre-existing slice, extended with URL/broker helpers |
| `auth.py`, `platform_authz.py` | `auth.rs` + `bliss-auth` + `bliss-authz` | EdDSA/JWKS/issuer, `RearmOnReject` authz guard, org_admin role, `platform_operators` |

## 2. Implemented / blocked / remaining

| Item | Status |
|---|---|
| All public, webhook and internal routes; DTOs and validation; auth; CORS/body-size/request-id; 404/405 | Written (uncompiled) |
| Settlement, ledger, quote/FX, order creation + recovery, retry, confirm, webhook (purchase and donation branches) | Written (uncompiled) |
| Renewals (trial/grace/suspend/recover), commitments, init, reconciliation, both CLIs | Written (uncompiled) |
| Outbox events + shared single-drainer publisher, graceful shutdown, healthcheck subcommand, Dockerfile, non-prod overlay | Written (uncompiled, unbuilt) |
| Unit tests (pure logic) in each module; `#[ignore]` PostgreSQL tests `tests/postgres.rs` + `run-postgres-tests.sh` | Written, **never run** |
| **Blocked on D-01**: database-enforced tenant isolation (RLS policies, forced-RLS startup check, `org_id` on `credit_purchase_attempts`/`outbox`, runtime role split), system-scope policy for webhook/scans, rate limiting, signed internal assertion | Not implemented (by design) |
| Differential test vs the real Python service (API, events, money paths) | Not started |
| Razorpay against a real/test account (capture hedge, `receipt` filter), real FX provider | Not done (legacy has the same staging gates) |
| Compile, clippy, tests, image build | Not done (forbidden on this host) |

## 3. The D-01 boundary: exactly what is blocked and where

All SQL is in `rust-services/billing-svc/src/store/`. Every unit of work starts with `Store::begin(Scope)`:
`Scope::Org(org)` -> `bliss_db::Db::begin(Tenant)` (sets `app.org_id`, unread today), `Scope::System(Purpose)` ->
`begin_system(CrossOrgWorker)` (sets `app.bypass_rls`, unread today). Handlers and domain modules never touch SQL.
The `system-scope` feature is enabled only for this. `require_forced_rls` is NOT called. Whatever D-01 answers, the
change is confined to (a) `Store::begin`, (b) the I/S-class statements below, (c) a new migration, (d) startup.

Application-level filtering is ported as legacy has it: org-scoped entry queries (class O) and, afterwards, by-id
statements (class I) and cross-org scans (class S). Class I/S statements (the "~30 by-id statements" of
`MASTER_MIGRATION_AUDIT.md` (section "Merged record: D-01 / D-02 security model: facts for the owner decision") section 2.2), each documented in its function doc with the legacy `file:line`:

* purchases: `fetch_by_id`, `lock_by_id` (FOR UPDATE), `set_gateway_order_id`, `backfill_gateway_order_id`,
  `mark_completed`, `set_failed_reason`, `mark_order_failure`, `set_gateway_last_event`, `stale_pending_ids` (S).
* attempts (no `org_id` column; all by purchase / attempt / gateway order id): `insert_pending`, `find_ambiguous`,
  `resolve_order_id`, `resolve_purchase_id`, `mark_captured`, `mark_failed`, `captured_order_id`, `latest`,
  `supersede`, `non_final`, `ambiguous_before` (S).
* donations (schema of migration 0011): `existing_by_key`, `insert_pending`, `fetch`, `list` (O); `recent_creations`,
  `has_open_aeiv_donation` (O, abuse guards); `lock_razorpay_by_gateway_order_id` (S, webhook, direct-flow rows only),
  `mark_completed`, `mark_failed` (I, legacy webhook branch); `list_pending`, `fetch_by_id`, `lock_for_apply`,
  `remember_order`, `apply_update`, `insert_transition` (S, auth-svc / AEIV apply).
* memberships: `due_memberships` (S, renewal scan; per-membership work is `(org_id, user_id)`-filtered).
* ledger: the `before` cursor subselect `SELECT created_at FROM credit_ledger WHERE id = $` has no org predicate
  (the outer query does), preserved.
* outbox: no org column; cross-org by design.

Also deferred, not invented: the internal routes still take `org_id` from the URL path under the single per-callee
`X-Internal-Token` (D-01 question 7); no rate limiter exists (legacy has none; D-06 / D-01 question 4).

## 4. Deliberate differences from legacy (all recorded, none are decisions)

1. **Order-creation lock**: legacy holds a session-scoped `pg_try_advisory_lock(hashtext(key))` on a dedicated pooled
   connection across the Razorpay call. `bliss-db` offers only `Tx`, and a session lock taken in a `Tx` would leak
   onto the pooled connection, so `store::OrderLock` holds the transaction-scoped `pg_try_advisory_xact_lock` on an
   open, otherwise empty `Tx` for the same window. Same key (`purchase_order:{id}` / `donation_order:{id}`), same
   key space (interlocks with a running Python replica), still non-blocking, no row locked; released by rollback
   even on cancellation or a dead connection (no explicit unlock to fail).
2. **Non-UUID `org_id` in a JWT** is a 500 on every JWT route (the scoped transaction needs a UUID); legacy only
   failed org-scoped queries. auth-svc only mints UUIDs.
3. `json_invalid` 422: the decoder message is always `Expecting value` and the position is serde's column; Python's
   varies by failure.
4. `createdAt` datetime errors: only speedate's wording for the common failures; rarer ones use a generic reason.
5. 405 responses carry a sorted `Allow`; legacy's order is a Python set (random). `/docs`, `/redoc`, `/openapi.json`
   (non-production) and the Starlette trailing-slash redirect are not reproduced.
6. Service log lines use the structlog dialect (`bliss-observability`); shared-crate lines use `tracing` JSON.
7. HTTP RED metrics are added (legacy had none; additive, see REQUESTS.md question 3).
8. `Db::connect` refuses a superuser/BYPASSRLS role outside development (shared default); legacy did not check
   (REQUESTS.md question 2).
9. Razorpay timeouts: connect 10 s + read 10 s (httpx's per-phase timeouts), redirects not followed.
10. Timestamps cross the database as `to_char` text and numerics/jsonb as text (no chrono/json/decimal in sqlx).

## 5. Legacy quirks reproduced on purpose (do not "fix" in the port)

* `FxUnavailableError`, `RazorpayDisabledError` and transport errors escape as `500` wherever legacy has no `except`
  (quote/initiate on FX failure; `retry` on any Razorpay failure; `confirm` on anything but an HTTP >= 400 answer;
  `POST /donations` with the gateway disabled leaves a pending row and answers 500).
* (Superseded by section 9: donations no longer call Razorpay from billing-svc.)
* Internal routes: body 422 precedes the token 401; a malformed uuid is a 500 after the token check.
* Python `or` semantics (`requested_credits or credits`, `total_payable_inr_cents or amount_cents` for the order
  amount but `is None` for settlement), `bool` counting as a number in `billing_pricing` values, `int(float)`
  truncation, and `str(int(paise) / 100)` float repr for the settlement amount.
* Reconciliation lists `pending` attempts with a NULL order id as `None` (Razorpay rejects it: `api_error`).

## 6. Cross-service contracts observed

* Kafka: only producer; topics `billing.events.v1` and `billing.pricing_changed.v1`; no `eventId` in payloads
  (legacy has none); keys as above; `kind` values `membership.low_balance`, `membership.suspended`,
  `membership.grace_started`; timestamps `isoformat()` with `+00:00`. Consumer: notification-svc.
* auth-svc -> billing: `/internal/v1/billing/*` with `X-Internal-Token` = `BILLING_INTERNAL_TOKEN`.
  billing -> auth-svc: `POST /internal/v1/admin/exemptions/check` with `AUTH_INTERNAL_TOKEN` (2 s, fail-open).
* Redis: only through `bliss-authz` (`authz:v:*`, `orgsusp:*`, `authz:ready`); `AUTHZ_REDIS_URL`/`REDIS_URL`
  required in production.
* Idempotency keys that must stay byte-identical across a Python-to-Rust cutover: `purchase:{purchase_id}`,
  `membership_renewal:{org}:{user}:{period_start.isoformat()}` (microseconds kept when non-zero),
  `credit-debit:{org}:{key}` (advisory lock), `purchase_order:{id}` / `donation_order:{id}`.
* Metrics emitted: `http_*` (instrumentator names), `authz_check_total`, `db_pool_*`, `outbox_dead_lettered_total`,
  `billing_donation_snapshot_mismatch_total`, `billing_donation_snapshots_total{outcome,trigger}`,
  `billing_donation_rate_limited_total`, `billing_donation_in_progress_refused_total`.

## 9. Donations via AEIV (port of the 2026-11-25 legacy change, migration `0011_donations_via_aeiv.sql`)

Legacy snapshot -> current legacy: `donation_sync.py`, `donation_metrics.py`, `routes/internal_donations.py` (new),
rewritten `routes/donations.py` / `donation_confirmation.py` / `donation_queries.py`, the `razorpay_webhook.py`
provider filter, `DonationRequest`/`DonationResponse` schemas and four settings. Ported to `src/donation_sync.rs`,
`src/donation_metrics.rs`, `src/routes/{donations,donations_internal}.rs`, `src/store/donations.rs`, `dto.rs`,
`config.rs`, `routes/webhook.rs`. The SQL files are NOT copied: the shared migration runner applies the legacy
`services/billing-svc/migrations` directory (including 0011) at image build.

Behaviour: billing-svc creates only a `pending` USD record (`payment_provider='aeiv'`); it never contacts AEIV or
Razorpay for a donation and never settles one from a browser (no `confirm` route: the router answers its plain
404). A donation changes state only when auth-svc forwards a verified AEIV event or pull snapshot to
`POST /internal/v1/billing/donations/apply` (versioned, idempotent, refund totals only grow, mismatch refused and
counted, audit row in `support_donation_transitions`). No outbox rows and no Kafka messages are produced by any of
this (legacy neither). The Razorpay webhook now resolves only `payment_provider='razorpay'` donations.

Settings (names, defaults and bounds as `app/config.py`; a set value that is unparseable or out of range fails
startup): `DONATIONS_ENABLED` (default **true**; gates NEW donations only, 503; history, status, a retry with a known
`Idempotency-Key`, AEIV snapshots and webhooks keep working), `DONATION_MAX_PER_HOUR` (10, >=1), `DONATION_OPEN_MINUTES`
(30, >=1), `DONATION_MAX_USD` (5000, 1..=1,000,000; OWNER DECISION in legacy: set to the limit AEIV confirms). There is
no separate AEIV enable flag or AEIV secret in billing-svc.

Known differences (all refuse; none accepts what Python refuses): integers beyond `i64` in a snapshot are `invalid`
(Python: `mismatch` or a 500); `paid_at` is parsed in the extensible ISO 8601 forms only (not the compact basic forms
that Python 3.13 `fromisoformat` also takes) and a zoneless `paid_at` is read as UTC; a `donation_id` must be a JSON
string; the `prometheus_client` `*_created` series are not emitted; `Idempotency-Key` header bytes that are not ASCII
are treated as absent (as the pre-existing `idempotency_key` helper, shared with purchases).

Tests: unit tests for the snapshot validator/decision table, config bounds, DTOs, response mapper and metrics; 8
`#[ignore]` PostgreSQL tests in `tests/postgres.rs` translate the legacy `test_donation_events.py` / `test_donations.py`
at store level (apply flow, refunds, disputes, mismatch/orphan/legacy/invalid, pull, concurrency, idempotent
creation, paging and isolation, abuse-guard queries, pending list, webhook filter, DB constraints). They have NOT
been run (no PostgreSQL on this host). Not tested at all: the HTTP status codes and headers of the new routes
(including 401 vs 422 order, 429 `Retry-After`, 503, 404 for malformed ids), which need a running service with a JWT.

## 7. Uncompiled files (all of them)

`rust-services/billing-svc/`: `Cargo.toml`, `Dockerfile`, `Dockerfile.dockerignore`, `deploy/docker-compose.rust.yml`,
`REQUESTS.md`, `tests/postgres.rs`, `tests/run-postgres-tests.sh`, and `src/`: `lib.rs main.rs app.rs auth.rs
commitment.rs config.rs dec.rs dto.rs error.rs exemptions.rs fx.rs jobs.rs ledger.rs logx.rs middleware.rs orders.rs
pricing.rs pyval.rs razorpay.rs reconciliation.rs renewal.rs settlement.rs state.rs timeutil.rs validate.rs` and
`routes/{mod,balance,catalog,donations,health,internal,purchases,resolution,webhook}.rs`,
`store/{mod,attempts,catalog,donations,ledger,membership,outbox,purchases}.rs`.
(`config.rs`, `dec.rs`, `timeutil.rs` pre-existed as an unregistered fragment and were kept; `config.rs` gained three helpers.)

## 8. What remains, in priority order

1. Register the crate, compile, `clippy -D warnings`, run the unit tests, fix what the compiler finds (expect many:
   this is ~8,500 lines never seen by rustc).
2. Run `tests/run-postgres-tests.sh` on a development host.
3. Differential harness against the real Python service on an isolated stack: money paths (quote rounding, settlement,
   webhook replay/double-capture, retry, reconciliation with a mock Razorpay), idempotent replay, renewal state
   machine, 422/401/403/404/405 shapes and the CORS/body-size behaviour, outbox events byte for byte.
4. Real Razorpay test-mode run (capture hedge, `receipt` filter) and a real FX provider call, as legacy requires.
5. D-01 answer, then the localized change in `store/` (+ migration, role split, staging harness role).
6. Review of the items in section 4 with the owner (esp. 1 and 8) and `pyval`/`dec` edge cases (28-digit Decimal
   context vs i128 coefficients).


---

## Merged record: billing-svc: requests to the lead

> **Former file:** `rust-services/billing-svc/REQUESTS.md` (last modified 2026-11-25, SHA-256 `b9395d33865b3db4…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

STATUS: everything in `billing-svc/` was written without a compiler; nothing was compiled, tested or executed.

### LOCK-EDITS

`billing-svc` is NOT a workspace member and has NO `Cargo.lock` entry. The lead must (1) add `"billing-svc"` to
`[workspace] members` and (2) add a `[[package]] name = "billing-svc"` entry. Every external crate below is already
in `Cargo.lock` (same names/versions/features as `sticky-svc` / `task-svc`); only the new package entry changes.

Dependencies of package `billing-svc` (direct):

* path crates: `bliss-auth`, `bliss-authz`, `bliss-config`, `bliss-db` (**feature `system-scope`**), `bliss-error`
  (feature `axum`), `bliss-http-metrics`, `bliss-internal-auth`, `bliss-kafka`, `bliss-observability`,
  `bliss-outbox-worker`, `bliss-redis`.
* external (already locked): `axum 0.8`, `form_urlencoded 1`, `hmac`, `metrics`, `metrics-exporter-prometheus 0.16`,
  `reqwest`, `serde`, `serde_json`, `sha2`, `sqlx`, `thiserror`, `tokio` (+`signal`), `tracing`,
  `tracing-subscriber 0.3` (`env-filter`, `json`), `uuid 1` (`v4`, `v7`, `serde`).

Relative to the pre-existing fragment manifest: ADDED `bliss-db`, `bliss-http-metrics`, `bliss-outbox-worker`,
`bliss-redis`, `form_urlencoded`, `metrics`, `metrics-exporter-prometheus`, `sqlx`, `tracing-subscriber`; REMOVED the
`[dev-dependencies]` `http-body-util` and `tower` (nothing uses them yet). Nothing else changed.

### SHARED-CRATE-REQUESTS

1. `bliss-db`: a way to hold a **session-scoped** advisory lock on a dedicated connection that is not part of a
   `Tx` (legacy `pg_try_advisory_lock` for `purchase_order:{id}` / `donation_order:{id}`). billing works around it
   with a transaction-scoped lock held by an open `Tx` (`store::OrderLock`, same key space, released by rollback);
   no change is required, but a native "dedicated lock connection" would match legacy 1:1.
2. `bliss-outbox-worker`: `OutboxTx::insert` / `claim` (in `bliss-outbox`) bind `serde_json::Value` / decode jsonb,
   which needs sqlx's `json` feature, while the workspace builds sqlx without it. billing's own insert
   (`store::outbox::enqueue`) casts text to jsonb and does not depend on it, but the shared worker's `claim` does:
   please confirm the lead's sqlx feature set compiles `bliss-outbox`.

### NEW-CRATES-NEEDED

None. (A `chrono`-free design is used throughout: `timeutil.rs`, `dec.rs`; D-C1 is untouched.)

### QUESTIONS

1. D-01 (all questions in the packet). Until answered billing keeps legacy behaviour and `store/` is the only
   place that changes (see the migration doc, "D-01 boundary").
2. `PrivilegedRolePolicy`: billing follows the siblings (warn in `TB_ENV=development`, otherwise refuse a
   superuser/BYPASSRLS role). Legacy did not check, and the billing STAGING compose stack connects as the Postgres
   bootstrap superuser, so the Rust candidate would refuse to start there. Is a non-superuser staging role
   acceptable (D-01 question 4d), or should billing carry an explicit, named development override?
3. Metrics: legacy billing exposed no HTTP RED metrics. `bliss_http_metrics::instrument` is wired (additive,
   observation only) so billing appears in the `http_requests_total` alerts; remove if not wanted.
4. Scheduling of `run-renewals` / `run-reconciliation`: legacy had no production unit for either; none is added.
