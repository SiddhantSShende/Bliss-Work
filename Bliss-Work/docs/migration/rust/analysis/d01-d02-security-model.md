# D-01 / D-02 security model: facts for the owner decision

Date: 2026-11-17. Scope: `services/billing-svc`, `services/email-worker`, `services/notification-svc`.
Method: file reading and grep only. No `.env*` / `keys/` files read, no docker, no network, no database connection. Nothing under `services/` was modified.
This document states facts and open questions. It does not choose between options A/B/C.

Paths are relative to the project root `Bliss-Work/` (the directory containing `services/`). `file:line` cites are to the working tree as of this date (`docker-compose.prod.yml` has uncommitted edits; cited lines are from the working copy).

## 0. Findings at a glance

1. All three services have zero RLS policies and no `app.org_id` / `app.bypass_rls` / `set_config` / `SET LOCAL` anywhere in code or DDL (grep over each service tree; `docs/migration/rust/evidence/phase0/postgres-suites.txt:28-29` for billing/email, and my own grep for notification-svc, whose status was "not checked" in `docs/migration/rust/MIGRATION_STATUS.md:53`).
2. Each service role is created `LOGIN` without superuser and owns its database's `public` schema (`infra/postgres/init/02-create-roles.sh:82-91`). No role in the repo is granted `BYPASSRLS`. Exception found: the billing staging stack connects as the Postgres bootstrap (super)user (section 1.4).
3. billing-svc: 9 tables carry `org_id`; 1 is tenant-linked only via FK (`credit_purchase_attempts`); `outbox` and 4 config tables carry none. Every end-user query is org-filtered, but there are about 30 by-id / system-wide statements that are not (section 2.2).
4. email-worker: `emaildb` has no tenant column on any of its 3 tables, and has no HTTP surface. `mail_transport.covered_envelopes` stores recipient email addresses.
5. notification-svc: user-facing queries filter by `recipient_id` (from the JWT user id), never by `org_id`, and a test asserts that a notification in org A is readable after switching to org B. An `org_id`-keyed RLS policy as in the other six services would contradict that tested behaviour (section 2.4).
6. billing-svc has no rate limiter in app code, in `requirements.txt`, or at the Caddy/nginx edge in this repo. Other Python services use slowapi (section 6).
7. The design docs disagree on whether D-02 blocks the email-worker port (section 4.3).

---

## 1. Database, role and ownership model

### 1.1 Per-service summary

| | billing-svc | email-worker | notification-svc |
|---|---|---|---|
| Language | Python/FastAPI | Python, Kafka worker (no HTTP server) | Go/chi |
| Database | `billingdb` (`infra/postgres/init/01-create-databases.sql:28-29`) | `emaildb` (`01-create-databases.sql:15-17`) | `notificationdb` (`01-create-databases.sql:12`) |
| Role (init script) | `billing_user` (`02-create-roles.sh:76-79`) | `email_user` (`02-create-roles.sh:56-59`) | `notification_user` (`02-create-roles.sh:51-54`) |
| Password source (variable name) | `BILLING_DB_PASSWORD`, dev fallback in script (`02-create-roles.sh:27`) | `EMAIL_DB_PASSWORD` (`:23`) | `NOTIFICATION_DB_PASSWORD` (`:22`) |
| Connection variable | `BILLING_DATABASE_URL` (`app/config.py:15`) | `EMAIL_DATABASE_URL` (`app/config.py:49-52`) | `NOTIFICATION_DATABASE_URL`, required (`internal/config/config.go:41,64-66`) |
| Role named in code default | `billing` (`app/config.py:15`) | `postgres` (`app/config.py:50`), rejected in prod (`:203`) | none (no default) |
| Prod TLS guard in code | `sslmode=verify-full` required (`config.py:36-37`) | `sslmode=verify-full` required (`config.py:201-202`) | none in `config.go` (only non-empty URL) |
| Inbound internal secret | `BILLING_INTERNAL_TOKEN` (`config.py:52`), required in prod (`:38-39`) | none (no inbound API) | none (no inbound internal route) |
| Outbound internal secrets | `AUTH_INTERNAL_TOKEN` (`config.py:59`) | `AUTH_/MESSAGING_/INTEGRATIONS_INTERNAL_TOKEN` (`config.py:57,68,84`) | `AUTH_INTERNAL_TOKEN` (`config.go:54`) |
| Runs own DDL at boot as its role | yes: `db.py:54-103`, called from `main.py:25` | yes: `relay_consumer.py:1583` -> `migrations.py:16-69` | yes: `cmd/server/main.go:65` -> `internal/db/db.go:92` |
| Migrations | 10 (`services/billing-svc/migrations/`) | 5 | 7 (`internal/db/migrations/001..007`) |
| RLS policies in DDL | 0 | 0 | 0 |
| Dev compose (`docker-compose.yml`) | no `billing-svc` service at all (grep: no match) | `:164-181` | `:201-218` |
| Prod compose (`docker-compose.prod.yml`) | `:1059-1086`, 2 replicas, `TB_ENV: production` | `:845-870`, 1 container | `:900-925`, 2 replicas |
| Staging compose | `docker-compose.billing-staging.yml` (section 1.4) | none | none |

### 1.2 Provisioning facts

- `infra/postgres/init/*` runs once on an empty data volume (`01-create-databases.sql:1-8`). For existing hosts billing uses `scripts/create-billing-db.sh`, run by `make prod-deploy` before services roll (`Makefile:717-729`; `scripts/create-billing-db.sh:10-14`). Role and DB names are parsed from `BILLING_DATABASE_URL` (`:65-82`), so the actual prod role name is whatever that URL says; `billing_user` is the init-script name only.
- Role attributes. `02-create-roles.sh` issues `CREATE ROLE ... LOGIN PASSWORD` with no explicit `SUPERUSER`/`BYPASSRLS` clause (PostgreSQL's default for `CREATE ROLE` is `NOSUPERUSER NOBYPASSRLS`). `create-billing-db.sh:141` creates it `NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION`, refuses if the role equals the bootstrap superuser (`:88-91`), and refuses to report success unless the schema owner equals the role and `rolsuper = f` (`:163-172`). It does not state `NOBYPASSRLS`.
- Ownership. Each role gets `GRANT ALL ON SCHEMA public` and `ALTER SCHEMA public OWNER TO <role>` (`02-create-roles.sh:82-91`; `create-billing-db.sh:152-160`). Because the service runs its own migrations, it owns every table. None of the three services' migrations contain `GRANT`, `CREATE ROLE`, `ALTER ROLE`, `OWNER TO`, or `BYPASSRLS` (grep; only comment hits on the word "granted"). The consequence stated by the repo itself: an owner bypasses RLS unless `FORCE ROW LEVEL SECURITY` is set (`docs/architecture/rust-target/rls_and_tenant_isolation_design.md:9-11`; `create-billing-db.sh:33-36`).
- `BYPASSRLS` / superuser: the only `NOBYPASSRLS` role in the repo is `audit_owner` (`scripts/provision-audit-roles.sql:35`). No live `rolsuper` / `rolbypassrls` result for `billing_user` / `email_user` / `notification_user` was found in any audit document. `docs/architecture/rust-target/database_architecture.md:38` asserts "No service runs as a superuser or table-owning role", citing Phase 2 §4a; the Phase 2 text I read (`forensic_audit_phase2/phase2_audit.md:70-100`) gives table/FK counts, not role attributes. Also note that sentence conflicts with the schema-ownership model above: services do own their tables.
- Prod postgres container env passes `AUTH/TASK/MESSAGING/NOTIFICATION/EMAIL/TELEMETRY/INTEGRATIONS/STICKY_DB_PASSWORD` but no `BILLING_DB_PASSWORD` (`docker-compose.prod.yml:558-565`). On a fresh volume `02-create-roles.sh:27` would therefore create `billing_user` with its script fallback; on existing hosts `create-billing-db.sh` syncs the password from the URL.
- Prod env: `x-svc-defaults` gives every app service the same `.env.prod`, which the compose header says carries every per-callee `X-Internal-Token` (`docker-compose.prod.yml:99-102,142-152,845-855`). Values not read.

### 1.3 Statements in the repo about intent (quoted, not inferred)

- `services/billing-svc/tests/integration/conftest.py:4-6`: "billing-svc has no RLS in phase 1, so unlike task-svc there is no least-privileged-role switch".
- `services/billing-svc/app/outbox_poller.py:43-44`: "billing-svc has no RLS (see app/db.py), so unlike task-svc/sticky-svc this drain does not need a bypass-RLS step".
- `services/billing-svc/migrations/0001_billing_schema.sql:1`: "Phase 1: schema only."
- `scripts/create-billing-db.sh:33-36,152,170`: describes handing over the schema "so RLS enforces" and says "RLS would not enforce with this configuration", though billingdb defines no policy.
- No statement was found, in code or docs, that says billing-svc, email-worker or notification-svc deliberately omit RLS.

### 1.4 Staging harness role

`docker-compose.billing-staging.yml:91-95` creates the DB with `POSTGRES_USER: ${BILLING_STAGING_POSTGRES_USER:-billing_staging}`; the image's bootstrap user is a superuser. billing-svc-staging connects with that same user (`:124,150`). A superuser bypasses RLS, so this harness (named as the verification harness in `docs/architecture/rust-target/service_migration_blueprints.md:31`) cannot exercise RLS as written. The new Rust `bliss-db` crate refuses a superuser/`BYPASSRLS` role by default (`rust-services/crates/bliss-db/src/pool.rs:85-90`, `src/config.rs:36-39,73`).

---

## 2. SQL query paths and tenant filtering

### 2.1 Tables and tenant columns

Live column inventories (`forensic_audit_phase2/*_columns.csv`) match the migration DDL: billingdb 16 tables, emaildb 3, notificationdb 5.

| Service | Tables with `org_id` | Tenant-linked indirectly | No tenant column |
|---|---|---|---|
| billing | `billing_accounts` (PK), `credit_ledger`, `credit_purchases`, `org_billing_state` (PK), `org_membership_billing`, `billing_renewal_runs`, `membership_renewal_runs`, `org_low_balance_alert_state` (PK), `support_donations` (also `user_id`) | `credit_purchase_attempts` (`purchase_id` FK -> `credit_purchases`, `0008:17`) | `outbox` (org only inside JSON payload), `credit_packages`, `billing_pricing`, `platform_operators` (user_id only), `fx_rate_cache`, `schema_migrations` |
| email | none | none | `email_consumed` (`event_id`,`recipient_id`), `mail_transport` (`mail_id`), `schema_migrations` |
| notification | `notifications` (`001:5`), `device_tokens` (`007:11`), `outbox` (`003:15`, nullable, backfilled from payload) | none | `consumed_events` (`event_id` only), `schema_migrations` |

`email_consumed.recipient_id` is overloaded: it holds inviteId, userId, ownerUserId, recipientUserId or eventId depending on event type (`email-worker/app/worker.py:243-251`). No org value exists in emaildb to backfill from, and the service may not read other databases (`worker.py:3-4`, `migrations/0001_init.sql:3-5`).

### 2.2 billing-svc: every SQL statement

Legend: **O** = filtered by org (and for donations also user); **I** = by id only, reached after an org-scoped check earlier in the same request; **S** = system-wide (no org predicate by design); **G** = global table, no tenant column.

End-user routes (org from JWT `org_id`, section 3):

| Location | Statement | Class |
|---|---|---|
| `routes/balance.py:41` | `SELECT ... FROM credit_ledger WHERE org_id = :org` | O |
| `routes/balance.py:35` | cursor subselect `SELECT created_at FROM credit_ledger WHERE id = :before` (client-supplied id) | **no org filter** (outer query is O) |
| `ledger.py:365,378,385` (`get_balance`, `reconcile_balance`) | `billing_accounts` / `credit_ledger` by `org_id` | O |
| `purchase_queries.py:17,51,73` | `_has_completed_purchase`, `_fetch_purchase_for_org`, `_existing_by_key` | O |
| `routes/purchases.py:113-127` | `INSERT credit_purchases` with `org_id = principal.org_id` | O (write) |
| `purchase_queries.py:44` `_fetch_purchase` | `SELECT * FROM credit_purchases WHERE id = :id` | **I** (callers `purchase_resolution.py:114,184`, `purchase_order_orchestration.py:163,221,230`) |
| `purchase_queries.py:61` `_latest_attempt` | `credit_purchase_attempts WHERE purchase_id` | **I** (callers `purchase_resolution.py:46,84`, after `:41`) |
| `routes/purchase_resolution.py:94` | `UPDATE credit_purchase_attempts ... WHERE id` | I |
| `routes/purchase_resolution.py:159` | `SELECT * FROM credit_purchases WHERE id FOR UPDATE` (after org-scoped fetch `:125`) | I |
| `purchase_settlement.py:159,208,251` | `UPDATE credit_purchases ... WHERE id` | I (row came from a locked, prior fetch) |
| `purchase_order_orchestration.py:166` | `UPDATE credit_purchases SET gateway_order_id ... WHERE id` | I |
| `purchase_attempts.py:33,50,63,112,122,136,149,165` | attempts by `purchase_id` / attempt id / `gateway_order_id` | I (no org column) |
| `routes/donations.py:94-95` | `support_donations WHERE org_id AND user_id AND idempotency_key` | O |
| `routes/donations.py:123-143` | `INSERT support_donations` with principal org/user | O (write) |
| `donation_queries.py:29-30` `_fetch_donation` | `WHERE id AND user_id AND org_id` | O |
| `routes/donations.py:176`; `donation_confirmation.py:61,76,85,92` | `UPDATE/SELECT support_donations WHERE id` | I (after `_fetch_donation`) |
| `routes/packages.py:36,53,76,118`; `routes/pricing.py:40,59,65` | `credit_packages`, `billing_pricing` | G |
| `platform_authz.py:19` | `SELECT 1 FROM platform_operators WHERE user_id` | G |
| `pricing_quote.py:48,60`; `fx.py:53,97,119`; `ledger.py:198`; `renewal.py:95`; `membership_commitment.py:48` | pricing / FX cache reads and cache write | G |

Internal routes (org from URL path, section 3; `routes/internal.py`):

| Location | Statement | Class |
|---|---|---|
| `renewal.py:115` (via `internal.py:47`) | `INSERT org_billing_state (org_id,...)` | O |
| `membership_commitment.py:68,73,78,87,105,117,144,164,181,207` | `billing_accounts`, `org_membership_billing` by `org_id` (+`user_id`) | O |
| `ledger.py:116,128,135,163,169,226,242,250,263` (via `grant_credits` / `debit_credits`) | account, ledger, low-balance state | O |

Legitimately cross-tenant paths (no tenant context exists when they start):

| Path | Statements | Why cross-tenant |
|---|---|---|
| Razorpay webhook `routes/razorpay_webhook.py:80-228` | `purchase_attempts.py:102` (`WHERE gateway_order_id`), `razorpay_webhook.py:104` (`support_donations WHERE gateway_order_id FOR UPDATE`), `:152` (`credit_purchases WHERE id FOR UPDATE`), `:161` (stores whole payload in `gateway_last_event`), `:133,:142` donation updates | Org is unknown until the order id is resolved to a row; it is then taken from the stored row (`purchase_settlement.py:166` uses `row.org_id`), never from the payload |
| Reconciliation job `reconciliation.py` (`jobs/run_reconciliation.py`) | `:102` (all pending purchases), `:123`, `:142` (all ambiguous attempts), `:208`, `:271`, `:294` | Scans all orgs by design |
| Renewal job `renewal.py` (`jobs/run_renewals.py`) | `:135` (`SELECT org_id,user_id FROM org_membership_billing WHERE status='active' AND next_renewal_at <= :now`, no org predicate), then per-membership statements filtered by `(org_id,user_id)` (`:213,246,265,275,322,341,367`) and `:159,187` | Scan is all orgs; per-row work is org-scoped |
| Outbox poller `outbox_poller.py:159,224` | `SELECT ... FROM outbox WHERE published_at IS NULL ... FOR UPDATE SKIP LOCKED`, `UPDATE outbox` | Table has no org column; background loop started in `main.py:29` |
| Order creation `purchase_order_orchestration.py:33-75,77-193`, `donations.py:52-87` | session-scoped advisory lock on a dedicated connection; 3 separate short sessions per order, each taking only `purchase_id` | Org not threaded through these functions (signatures take `purchase_id`, `amount_paise`) |

Scheduling of the jobs: renewal "not yet wired into infra/systemd" (`jobs/run_renewals.py:18-21`); reconciliation has only a staging unit (`infra/systemd/blisswork-billing-reconciliation-staging.service:2`, `scripts/run-billing-reconciliation.sh:11-18`). No prod unit for either was found. Those docs say billing-svc is "not yet" in the prod compose (`infra/systemd/README.md:370`), which is stale: it is at `docker-compose.prod.yml:1059`.

Existing tenant-isolation tests in billing: `tests/integration/test_api.py:46` (balance scoped), `:62` (ledger scoped), `tests/integration/test_purchases.py:114` (purchase lookup by other org). None for donations, retry/confirm by other org, or the `before` cursor. Test DB connects directly with no restricted role (`conftest.py:4-6`).

Lifecycle: no `org.deleted` consumer or org-purge in billing-svc or email-worker (grep: no match; contrast `services/shared/org_purge_tables` used by four other services, and notification-svc `consumer.go:324-326,1034-1059`). Billing rows for a deleted org persist.

### 2.3 email-worker: every SQL statement

All run from Kafka consumers inside one process (`app/__main__.py:35-63`); none has an org predicate because no table has an org column.

| Location | Statement | Notes |
|---|---|---|
| `worker.py:716` (`_claim`) | `INSERT email_consumed ... ON CONFLICT (event_id, recipient_id) DO UPDATE ... RETURNING 1` | key = event/recipient ids |
| `worker.py:755` (`_mark_sent`), `:597` (notice status) | upsert `email_consumed` | |
| `relay_consumer.py:1401,1420,1454` | insert / select / update `email_consumed` | |
| `relay_consumer.py:1086,1115` | delete / touch own pending claim (`owner='relay'`) | |
| `relay_consumer.py:1518,1531` (`_reap_once`) | **sweep of all rows** `state='pending' AND owner='relay' AND consumed_at < $1`, then delete | cross-tenant by design |
| `relay_consumer.py:880,925` | read / write `mail_transport` (`covered_envelopes` = lowercased envelope email addresses, `:886,929`) | holds PII, no org column |
| `migrations.py:21-60` | `schema_migrations` | |

Where tenant separation happens instead (not in SQL): `relay_consumer.py:1281-1283` skips a message if the recipient's `orgId` returned by auth-svc differs from the event's `orgId`; `:1318` does the same for the sender. Invite / reset / verify / notice events (`worker.py:44-58`) carry no org check; they fetch secrets by `outboxId` from auth-svc (`worker.py:313-333`) and are keyed by event id. The code has a hard-coded fallback support recipient address (`worker.py:62-64`; not reproduced here).

Tests: `tests/test_task_assignment_channel_email.py:167,235` cover other-org recipient and allocator. 28 `test_*.py` files in total.

### 2.4 notification-svc: every SQL statement

| Location | Statement | Org filter |
|---|---|---|
| `internal/httpapi/httpapi.go:185-191` | list: `WHERE recipient_id = $1 ...` (user id from JWT) | **no org filter** (by design, below) |
| `httpapi.go:383-385` | unread counts `WHERE recipient_id AND read_at IS NULL` | none |
| `httpapi.go:449-451,467` | mark one read `WHERE id AND recipient_id` | none |
| `httpapi.go:516-519` | mark all read `WHERE recipient_id` | none |
| `httpapi.go:610-625` | read-by tasks / conversation / channel / call `WHERE recipient_id ...` | none |
| `internal/push/store.go:47,52-62` | device register: delete rotated token by `(user_id, device_id)`; upsert `ON CONFLICT (token) DO UPDATE SET org_id, user_id, device_id ...` | token is globally unique, so a conflict **overwrites another user's/org's row** (`device_tokens_token_key`, `007:20`) |
| `push/store.go:72-74` | unregister `WHERE user_id AND (device_id OR token)` | by user |
| `push/store.go:85` | `TokensFor` `WHERE user_id AND is_active` (push dispatch) | by user |
| `push/store.go:103` | `DeleteToken WHERE token` (FCM-reported dead token) | none |
| `internal/consumer/consumer.go:945,966-968` | `INSERT consumed_events`; `INSERT notifications (id, org_id, ...)` with org from the Kafka event | writes org from event |
| `consumer.go:1039,1049`; `push/store.go:110` | `purgeOrg`: delete `notifications`, unpublished `outbox`, `device_tokens` `WHERE org_id = $1`, org from `org.deleted` event | org-scoped, event-driven, destructive |
| `internal/outbox/outbox.go:122-128,165,225,268,307` | publisher claims/updates `outbox` across all orgs; insert carries `org_id` | cross-tenant by design |
| `cmd/prune-event-tables/main.go` | retention delete of event tables | cross-tenant by design |
| `internal/db/db.go:143,177` | `schema_migrations` | |

By-design recipient scope: `httpapi.go:597-602` ("Recipient-owned, like markRead, so it holds after an org switch") and `internal/httpapi/read_notification_db_test.go:76-125` (`TestMarkReadAllowsRecipientOwnedNotificationAfterOrgSwitch`: a notification stored under org A is found and marked read when the caller's active org is B). The same package's `consumer/billing_test.go:109-140` asserts the opposite direction for writes: an org-A billing event creates no row under org B.

Counts: 21 `_test.go` files.

---

## 3. Endpoint classes and how org identity is derived

### 3.1 billing-svc (24 routes; `docs/audits/phase5/api_inventory_reconciled.csv:3`)

| Route (file:line of decorator) | Auth | Org source |
|---|---|---|
| `GET /healthz` `main.py:63`; `GET /readyz` `main.py:79`; `GET /metrics` `main.py:74` | none | n/a (`/readyz` returns missing Razorpay setting names, `:88-98`) |
| `GET /api/v1/billing/balance` `balance.py:17`, `/ledger` `:25` | JWT, any member (`PrincipalDep`) | JWT `org_id` (`auth.py:100,116`) |
| `GET /balance/reconcile` `balance.py:61` | JWT + `org_admin` role claim (`auth.py:135-137`) | JWT |
| `GET /packages` `packages.py:28`, `/packages/{id}` `:44`, `GET /pricing` `pricing.py:35` | JWT, any member | none (global data) |
| `POST /packages` `:64`, `PATCH /packages/{id}` `:94`, `PUT /pricing/{key}` `pricing.py:44` | JWT + row in `platform_operators` (`platform_authz.py:14-22`), not a JWT role | none (global data) |
| `POST /purchases/quote` `purchases.py:46`, `POST /purchases` `:71`, `GET /purchases/{id}` `:171`, `POST /purchases/{id}/retry` `purchase_resolution.py:38`, `/confirm` `:120` | JWT + `org_admin` | JWT |
| `POST /donations` `donations.py:102`, `GET /donations/{id}` `donation_confirmation.py:20`, `POST .../confirm` `:29` | JWT, any member | JWT (org and user) |
| `POST /webhooks/razorpay` `razorpay_webhook.py:80` | none; HMAC-SHA256 of raw body (`razorpay.py:223-234`, constant-time, fails if secret unset) | stored row, found via order id |
| `PUT /internal/v1/billing/orgs/{org_id}/init` `internal.py:34`; `POST` `:52` and `DELETE` `:78` `/orgs/{org_id}/memberships/{user_id}` | `X-Internal-Token` (`internal.py:21-23`, constant-time and fail-closed when unset: `services/shared/internal_auth/internal_auth.py:32-42`) | **URL path** |

JWT checks (`auth.py:74-130`): EdDSA via cached JWKS, issuer checked, `sub`/`exp`/`iat` required, `sub` and `org_id` required, stale-authorization guard (`:38`, `services/shared/authz_version`). No `audience` argument is passed to `jwt.decode`. The guard uses Redis (`requirements.txt:59`) and in production the process refuses to start without `AUTHZ_REDIS_URL`/`REDIS_URL` (`authz_version.py:119-121`).

Edge exposure: `/api/billing/*` routes to `billing-svc:8010` with the prefix stripped (`infra/caddy/Caddyfile.internal:204-208,339-343`; same in `Caddyfile:227,424`). Any path containing `/internal/` and any `*/metrics`, `*/docs`, `*/openapi.json` return 404 at the edge (`Caddyfile.internal:152-157,298-302`), so `/internal/v1/billing/*` is reachable only on the compose network. `/healthz`, `/readyz` and `/webhooks/razorpay` are not blocked. Coraza WAF is in blocking mode (`infra/caddy/coraza/coraza.conf:11`).

### 3.2 Places where org identity is not from a verified JWT

| Where | Source | Mitigation seen in code |
|---|---|---|
| billing internal routes (`internal.py:35-36,53-55,79-81`) | URL path `org_id` / `user_id` (plain `str`, no UUID validation in the app) | Shared secret only. The secret is one value per callee; the prod header says every app service receives the merged `.env.prod` (`docker-compose.prod.yml:99-102`). Caller documented as auth-svc only (`config.py:47-51`). Nothing binds the token to an org. |
| billing `/ledger` `before` (`balance.py:29-36`) | query string id used in an un-scoped subselect | outer query still `org_id = :org` |
| billing webhook body | payload fields `order_id`, `id`, `amount`, `currency` | HMAC; org never read from payload |
| billing client bodies | `razorpayOrderId` compared to stored `gateway_order_id` (`purchase_resolution.py:135`, `donation_confirmation.py:41`); signature checked against stored order id (`razorpay.py:209-220`) | yes |
| billing `Idempotency-Key` header | client-chosen | unique per `(org_id, key)` (`0007`), lookups org-scoped |
| email-worker Kafka `orgId` | event payload | cross-checked against auth-svc lookup (`relay_consumer.py:1272,1281,1318`); not used for any DB access |
| notification-svc Kafka `orgId` | event payload written into `notifications.org_id` (`consumer.go:966-968`) and used to purge (`:1039`); billing events fan out to admins resolved by auth-svc (`consumer/billing.go:87-104`, `orgadmins/client.go`) | UUID-format validation only (`consumer.go:886-895`) |
| notification-svc HTTP | user id and org id from verified claims (`jwtauth.go:101-102,122`); device body never carries identity (`devices.go:25-27`) | yes |

Kafka producer authentication/ACLs were not examined (`services/shared/kafka_security` exists; not read). Trust in Kafka-borne `orgId` rests on that layer.

### 3.3 email-worker and notification-svc surfaces

- email-worker: no HTTP server; health is filesystem heartbeats (`docker-compose.prod.yml:856-857,862-863`). It is a client of auth-svc `/internal/users/{id}` and `/internal/outbox-events/{id}`, messaging-svc and integrations-svc `/internal/...` with per-callee tokens (`relay_consumer.py:1221-1222`, `worker.py:324-328`, `provider_mail.py:131-132`, `attachments.py:159,189`).
- notification-svc: 11 registered handlers (`httpapi.go:72-92`; the audits count 10, apparently excluding `/metrics`): `/metrics`, `/healthz`, `/readyz` unauthenticated; `/api/v1/notifications*` (6) and `/api/v1/devices` (2) behind `verifier.Middleware` (JWT + authz-version guard, `shared/jwtauth/jwtauth.go:167`). No `/internal` route. Edge: `/api/notifications/*` (`Caddyfile.internal:179-181,314-316`).

---

## 4. What the existing documents say, and what is not decided

### 4.1 Quotations

- `docs/audits/phase5/migration_decisions_required.md:9`: billing-svc is "the only service in its peer group with no Row-Level Security migration or any other database-trigger-based integrity mechanism found".
- Same file, `:14-16`, options: "1. Confirm this is intentional ... If so, document this explicitly so a Rust port preserves the *actual* protection model rather than assuming RLS exists. 2. Treat this as a genuine gap and add the standard `apply_org_isolation()`-equivalent RLS policy ... and a rate limiter ..., either before or during the Rust port. 3. Accept the risk as-is for this specific service, with an explicit, documented sign-off, rather than silent inheritance."
- `:24`: "Option 1 first (a 30-minute conversation with whoever owns billing-svc, not more code reading) ... If the answer is 'huh, that shouldn't be the case,' Option 2 should happen **before** billing-svc is ported, not during".
- `:34-40` (D-02): "same finding ... lower severity — neither service handles payment data ... can reasonably be bundled into the same conversation as D-01".
- `docs/architecture/rust-target/rls_and_tenant_isolation_design.md:39-45`: option A "Preserve application-level filtering, verified"; B "Introduce approved RLS ... this makes RLS-enablement and Rust-cutover for these 3 services a single coordinated change, not two independent ones"; C "Accept the risk explicitly, documented ... Only with explicit owner sign-off; never as a silent default". Then: "**This document does not choose between A/B/C** ... whichever option is chosen, it must be chosen once, explicitly, before that service's Rust cutover".
- `docs/architecture/rust-target/database_migration_strategy.md:32`: the RLS enablement migration "must be sequenced with the Rust cutover of the affected service, not run independently against the still-live Python/Go version, since the old code has no concept of the session variable RLS depends on."
- `architecture_decision_records.md:90-92` (ADR-18): "Status: DEFERRED (requires OWNER-DECISION — D-01) ... explicitly not marked ACCEPTED". There is no ADR for D-02.
- `docs/architecture/rust-target/rust_architecture_risk_register.csv` RA-12: application-level tenant scoping of these three databases "was never verified by reading every query-constructing code path ... If D-01/D-02 resolve toward option A this verification becomes mandatory". Section 2 of this document is that verification for the queries as they exist today, not a sign-off.
- `docs/audits/phase5/phase5_final_migration_readiness.md:98`: "this phase did not individually open every query in these three services".
- `rls_and_tenant_isolation_design.md:30` (requirement 7): never use a superuser or table-owning role for ordinary requests. `:31` (requirement 8): background jobs must set tenant context or "run as a job explicitly authorized to use the system-internal bypass pattern".

### 4.2 Not stated anywhere I found

Who the owner is by name; whether the omission was intentional (the only code evidence is the "phase 1" comments in 1.3); whether an upstream gateway rate-limits billing (`docker-compose.prod.yml` diff mentions a "shared nginx-proxy at 192.168.30.2", whose config is not in the repo); any RLS design for tables with no `org_id` column.

### 4.3 Inconsistencies between the documents

| Topic | Statement A | Statement B |
|---|---|---|
| Does D-02 block email-worker's port? | `open_decisions_and_blockers.md:22`: "Implementation blocked? Yes" | `service_migration_blueprints.md:19`: D-02 "does not block the port itself"; `service_migration_sequence.csv` row 3: "does not block a behavior-preserving port" yet prerequisite "D-02 resolved OR explicit sign-off" |
| Must D-01 be resolved before billing work starts? | `open_decisions_and_blockers.md:9`: "port cannot begin until this resolves" | `service_migration_sequence.csv` row 10: "resolved before or explicitly accepted at cutover"; `rust_acceptance_criteria.csv:9`: "BEFORE this service is ported" |
| Billing Redis | catalog: "zero Redis usage of any kind" | `requirements.txt:59`, `auth.py:38`: Redis is required for the authz guard (indirect use) |
| notification-svc checked? | `MIGRATION_STATUS.md:53`: "not checked" | this document: 7 migrations, 0 policies |

### 4.4 Owner decisions still missing (concrete)

D-01 billing-svc:
1. Was the absence of DB-level tenant isolation in `billingdb` intentional? yes / no. (Per option 1/2 split.)
2. billingdb: A (preserve and verify app-level filtering), B (add RLS), or C (accept, signed)? One answer, recorded in the gate document.
3. If A or C: accept section 2.2's pattern (org predicate on entry queries, by-id queries afterwards) as the model, or require an `org_id` predicate on the by-id statements in the Rust port too? yes / no.
4. If B, scope: (a) RLS only on the 9 `org_id` tables, or also add `org_id` to `credit_purchase_attempts` and `outbox`? (b) Is RLS enabled only at Rust cutover (per `database_migration_strategy.md:32`), accepting that the Python service cannot run against it? (c) Which cross-org paths (webhook order-id resolution, reconciliation, renewal scan, outbox poller) may use a system-scope/bypass (`bliss-db` `system-scope` feature), and which must iterate per org? (d) Must the Rust role be non-superuser/non-`BYPASSRLS` (current `bliss-db` default), which makes the staging compose need a non-superuser role? yes / no.
5. Rate limiting for Rust billing-svc: add (yes/no)? If yes: per route class (JWT routes, donations, webhook, internal), key (IP / user / org), store (Redis, fail-open like peers, or fail-closed), and numbers. Is any upstream limiter relied upon, and where is it configured?
6. Gate semantics: may Rust implementation start before the decision, with sign-off required only at cutover (CSV row 10), or must the decision precede any code (`open_decisions_and_blockers.md:9`)?
7. Is the single per-callee `X-Internal-Token` with `org_id` taken from the URL an accepted trust boundary for `/internal/v1/billing/*`? yes / no.

D-02:
8. Decide email-worker and notification-svc separately, or one answer for both?
9. emaildb: A, B or C? If B: is a schema change adding an org column to `email_consumed` / `mail_transport` approved, given historical rows have no org to backfill and some key values are not org-scoped ids? If A or C: accept that tenant separation lives in `relay_consumer.py:1281,1318` checks? yes / no.
10. notificationdb: must "recipient sees notifications from every org after an org switch" remain (yes / no)? If yes, an `org_id`-keyed policy cannot be applied to `notifications` as written; which of: recipient-keyed policy (user-id GUC), no RLS (A/C), or other?
11. `device_tokens` token upsert that rewrites `org_id`/`user_id` of an existing row (`store.go:54-61`): preserve as is? yes / no.
12. Should billingdb/emaildb get an org-deletion data policy (none exists today)? (Adjacent to D-01/D-02; not part of either as written.)

---

## 5. Rust work that is independent of the decision vs blocked

Current Rust state (`rust-services/crates`): `bliss-config`, `bliss-crypto`, `bliss-db`, `bliss-error` directories exist; no billing/email/notification crate exists. `docs/migration/rust/MIGRATION_STATUS.md:38-41` still lists `kafka-diff`, `redis-contract-check`, and 9 of 11 shared crates as not started. `bliss-db`'s migration runner already applies email-worker's 5 and billing's 10 migrations with Python-identical checksums (`postgres-suites.txt:28-29`; `crates/bliss-db/README.md:33`).

| Work item | Independent of D-01/D-02? | Basis |
|---|---|---|
| Shared crates `bliss-kafka` (manual commit, seek-back, poison DLQ), `bliss-outbox` (SKIP LOCKED claim, quarantine), `bliss-redis`, `bliss-auth`/`-authz`/`-internal-auth`, `bliss-config` | Yes | no tenant mechanism involved; email-worker and notification-svc are the intended first consumers (`service_migration_blueprints.md:19`) |
| email-worker: config + prod fail-closed validation (`config.py:187-214`), SMTP mailer, templates (~1,100 lines), attachments, provider-mail client, presence read, heartbeat health, log scrubbing, DLQ scrub allow-list, translation of the 28 test files | Yes | none touch emaildb tenant isolation |
| email-worker: `email_consumed` / `mail_transport` data-access (claim, mark-sent, reaper, transport decision) | Yes under A/C (faithful port); **blocked** under B | B adds an org column and context-setting |
| notification-svc: JWT middleware, request/response contracts (cursor pagination, unread counts), FCM client, device validation, Kafka consume/produce, outbox publisher, 21 test files | Yes | |
| notification-svc: SQL for `notifications`, `device_tokens` | Yes under A/C; **blocked** under B until Q10-Q11 answered | recipient-scoped reads vs org-keyed policy |
| billing: Razorpay client and byte-exact HMAC verification, FX and quote decimal math, purchase/donation state machines, idempotency, error envelope, JWT/authz guard behaviour, internal-token check, lazy Kafka producer, outbox poller, renewal date arithmetic (`renewal.py:61-91`), reconciliation logic, DTOs, translation of the 18 test files | Yes | no database-level isolation assumption |
| billing: data-access layer, connection role policy, migration adding policies, per-request org context, bypass for webhook/jobs, staging harness role | **Blocked** | differs by A/B/C (Q2-Q4) |
| billing: rate-limiting middleware | **Blocked** | Q5 |
| Staging-harness run of Rust billing | Blocked as a security verification; runnable as a functional parity run | harness uses a superuser (1.4) |

## 6. Rate limiting

- billing-svc today: no limiter. No `slowapi` or `Limiter` in app code or `requirements.txt`; `app/errors.py:36` only maps status 429 to an error code; `requirements.txt:59` has `redis` for the authz guard only. Only guards on request volume: a 1 MiB body cap (`middleware.py:15,24-35`), `statement_timeout` 30 s (`config.py:113`), pool 5+5 (`db.py:30-31`). Edge: no rate-limit directive in `infra/caddy/Caddyfile*` or `infra/nginx/default.conf` (grep); no rate rule in `infra/caddy/coraza/`. The Phase 4 finding BW4-01 (`docs/audits/phase4/phase4_complete_application_audit.md:70`) is confirmed.
- Other Python services: slowapi `Limiter` with Redis storage and `swallow_errors=True` (fails open), default `600/minute` per client key in task, sticky, telemetry, integrations (`task-svc/app/rate_limit.py:27-44`, `sticky-svc/app/rate_limit.py:25-39`, `telemetry-svc/app/rate_limit.py:31-43`, `integrations-svc/app/rate_limit.py:29-43`); auth-svc default `120/minute` plus a custom middleware and `authrl:` keys (`auth-svc/app/rate_limit.py:56-64`; `docs/THREAT_MODEL.md:105-107`). Key function is the proxy-aware client IP (`services/shared/client_ip`).
- messaging-svc (Go): in-process token buckets plus an optional shared Redis store (`messaging-svc/internal/middleware/ratelimit.go:1-129`, `cmd/server/main.go:464`).
- notification-svc: none (grep; only a 429 error-code mapping at `httpapi.go:799-800` and FCM 429 retry handling in `push/fcm.go`).
- email-worker: no HTTP surface; only bounded concurrency (`RELAY_MAX_CONCURRENCY` default 16, `config.py:141-144`) and a 3-failure poison threshold (`config.py:33-36`).
- Design intent for Rust: a shared `bliss-ratelimit` pattern, but "applying it to billing-svc's Rust port is explicitly gated on D-01" (`redis_architecture.md:43`).

## 7. Not found / not verified

- Live role attributes (`rolsuper`, `rolbypassrls`) and actual table owners for the three roles: not found in the repo; no database was queried.
- Values of `BILLING_DATABASE_URL`, `EMAIL_DATABASE_URL`, `NOTIFICATION_DATABASE_URL` and the dev compose role choice (set in `.env` / `.env.prod`, not read). `services/billing-svc/.env.staging.example` was not read.
- Kafka SASL/ACL configuration for `billing.events.v1`, `auth.events`, `messaging.events.v1`, `task.events.v1`.
- Whether an external proxy rate-limits billing traffic.
- Any production scheduler for billing renewals or reconciliation.
- Any named owner for D-01/D-02.
