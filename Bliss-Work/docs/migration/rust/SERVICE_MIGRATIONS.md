# Rust service migrations: per-service reference

**Purpose.** One place for the per-service facts of the Python/Go to Rust migration: what each Rust service implements, how it deliberately differs from the legacy service, what is blocked, how it was verified, how to deploy and roll back, and which shared-crate requests are still open. Programme-level state (which services are deployed, gates, ladder) is in [MIGRATION_STATUS.md](MIGRATION_STATUS.md); owner decisions (D-xx, D-I1..D-I10, BW2-xx) are in [OWNER_DECISIONS_REGISTER.md](OWNER_DECISIONS_REGISTER.md). This file does not restate either.

**Scope.** Per-service sections for auth-svc, billing-svc, doc-converter, email-worker, integrations-svc, messaging-svc and notification-svc (including the former per-service `REQUESTS.md` files); region-bridge, sticky-relay, sticky-svc, task-svc, telemetry-svc and ws-gateway (including the former per-service `REQUESTS.md` records and the delivery-svc / outbox-redrive audit) follow the first seven. Each of the 13 sections ends with an `Audit findings (2026-11-24)` subsection: the findings of the independent audit that are still Open or Unknown (programme view and counts: MIGRATION_STATUS.md, last section; graph-gw has no section here).

**Last verified:** 2026-12-04 — consolidated from 8 source documents (7 `*-migration.md` files with their already-merged `REQUESTS.md` records, plus `rust-services/messaging-svc/REQUESTS.md`). Cheap tree checks made on 2026-12-04 (file existence, `wc`, `grep` of `Cargo.toml`, `Makefile`, `docker-compose.rust.d/`, partitioner call sites); nothing was compiled, run or deployed for this consolidation. Statements about test counts and parity come from the source documents and carry the date of the source.

Second half (region-bridge, sticky-relay, sticky-svc, task-svc, telemetry-svc, ws-gateway): consolidated from 7 further source documents (6 `*-migration.md` files with their already-merged `REQUESTS.md` records and the delivery-svc audit, plus `rust-services/ws-gateway/REQUESTS.md`). Tree checks 2026-12-04: `ls`/`wc`/`grep` of `rust-services/<svc>` and `services/<svc>`, `rust-services/Cargo.toml` members, `Makefile` `RUST_DEFAULT_SERVICES`/`RUST_DRAIN_SERVICES`, `docker-compose.rust.d/`, `Jenkinsfile`, `bliss-kafka` partitioner/`max.poll.interval`, `bliss-redis` cluster feature; where a source status was older than the tree or MIGRATION_STATUS.md the newer one is stated and labelled. Nothing was compiled, run or deployed.

Audit subsections: finding status checked 2026-12-04 by read/`grep` only (`bliss-kafka`, `bliss-db/src/migrate.rs`, `ws-gateway` `shutdown.rs` and bins, `auth-svc` `password.rs`/`routes/mod.rs`, `email-worker/Cargo.toml`, `messaging-svc` `outbox_poller.rs`/`config.rs`, `task-svc`, `telemetry-svc/src/purge.rs`, `integrations-svc/src/config.rs`, `docker-compose.prod.yml` healthchecks, `scripts/*.sh`); items not re-checked are labelled Unknown.

## Contents

1. [Reading this document](#reading-this-document)
2. [auth-svc](#auth-svc)
3. [billing-svc](#billing-svc)
4. [doc-converter](#doc-converter)
5. [email-worker](#email-worker)
6. [integrations-svc](#integrations-svc)
7. [messaging-svc](#messaging-svc)
8. [notification-svc](#notification-svc)
9. [region-bridge](#region-bridge)
10. [sticky-relay](#sticky-relay)
11. [sticky-svc](#sticky-svc)
12. [task-svc](#task-svc)
13. [telemetry-svc](#telemetry-svc)
14. [ws-gateway](#ws-gateway)

## Reading this document

**Evidence classes** (strongest first). Never read a class as stronger than stated.

| Class | Meaning |
|---|---|
| Differential parity (real legacy) | Rust and the real legacy image ran the same scenarios; differences listed and accepted. Only integrations-svc (mock providers) and doc-converter (isolated) reach this, and for both the evidence predates later source changes. |
| Integration test | Real PostgreSQL/Kafka/Redis or an in-process fake peer. |
| Unit test | Pure logic only (compiled, `cargo test`). |
| Source only / uncompiled | Written against the cited legacy file; "intended to match". |

Compile/clippy/fmt/unit/`cargo deny`/`cargo audit` gates were run once for the whole workspace on 2026-11-25 (1271 unit tests passing then, per the remediation report summarised in MIGRATION_STATUS.md); the per-service migration texts below were mostly written before that and still say "uncompiled". Where a section says "uncompiled" it describes the source at its own date; the workspace now compiles (all seven services are members of `rust-services/Cargo.toml`). Infrastructure-dependent tests, differential parity (except where stated), real TLS/SMTP handshakes and OpenTelemetry export were NOT done for any service listed here.

**Status vocabulary:** Implemented / verified · Implemented / unverified · Deployed · Proposed · Rejected · Deferred · **Blocked** · **Not implemented** · **Unknown**.

**Cross-cutting facts that apply to every service here** (stated once):

* Deployment mechanism: `rust-services/<svc>/deploy/docker-compose.rust.yml` is the per-service overlay (image `${REGISTRY_PREFIX:-task-board}/<svc>-rust:${IMAGE_TAG:-dev}`); copies live in `docker-compose.rust.d/<svc>.yml` for `make prod-deploy`. As of 2026-12-04 the `Makefile` variable `RUST_DEFAULT_SERVICES` is `doc-converter integrations-svc telemetry-svc sticky-svc sticky-relay email-worker`; auth-svc, billing-svc, notification-svc and task-svc are opt-in (`RUST_SERVICES="<default set> <svc>"`, one at a time, only after a clean differential run); messaging-svc and ws-gateway have no default overlay path (messaging-svc has no file in `docker-compose.rust.d/`). `RUST_SERVICES=none` is all-legacy; `make prod-fallback` pins services to legacy. `RUST_DRAIN_SERVICES` (auth-svc task-svc telemetry-svc integrations-svc sticky-svc notification-svc) are drained rather than recreated one by one because the slowapi limiter buckets cannot be shared between legacy and Rust replicas (D-06). One source (the 2026-11-26 status page) says the overlays for auth/billing/task/notification were added to `RUST_DEFAULT_SERVICES` on 2026-11-27; the current `Makefile` does not list them. **The Makefile wins**; see MIGRATION_STATUS.md for the live picture.
* Legacy migrations are reused unchanged: the Rust images copy the legacy migration directory and apply it with `bliss_db::migrate` using the legacy lock key and ledger, so Rust and legacy replicas share one schema; no SQL is ported.
* The shared `bliss-db` crate refuses a superuser/BYPASSRLS database role outside `TB_ENV=development` (legacy never checked). Every service here therefore needs a NOSUPERUSER NOBYPASSRLS role before cutover, or it will not start.
* OpenTelemetry tracing/`traceparent` propagation is not ported workspace-wide (D-I8 pattern); structlog/slog log dialects are reproduced by `bliss-observability` where noted, otherwise `tracing` JSON.
* The shared Kafka producer default partitioner is kafka-go `Hash` (FNV-1a). Services whose legacy producer is Python/aiokafka (auth-svc, billing-svc, integrations-svc, email-worker DLQ, task-svc, sticky-svc) must use `Partitioner::Murmur2` or per-key ordering breaks in a mixed fleet. Tree check 2026-12-04: `Partitioner::Murmur2` is set in `auth-svc/src/events.rs`, `billing-svc/src/main.rs`, `integrations-svc/src/workers.rs`, `email-worker/src/dlq.rs` (and task-svc, sticky-svc). notification-svc and messaging-svc legacy producers are Go (kafka-go Hash), so the default is correct for them.

---

## auth-svc

> **Donation code removed 2026-12-05.** BlissWork no longer has a donation feature. The Rust auth-svc donation modules (`donation.rs`, `billing_svc.rs`), the `/auth/billing/donations/*` routes, the donation reconciliation step, the `DONATION_*` settings and the donation Postgres tests described in this section were deleted; a stored `donation.*` event is now recorded as `stale` and never applied (matching Python). Every donation sentence below is **historical** (retained audit documentation) and describes code that no longer exists. See [../../billing/DONATIONS.md](../../billing/DONATIONS.md) (removal record).

Python/FastAPI to Rust. Legacy: `services/auth-svc` (`app/`, migrations 0001-0038; 0034-0038 are applied by the shared runner from `services/auth-svc/migrations`). Rust: `rust-services/auth-svc/` (library `auth_svc` + binary).

### Status & evidence class

* **Implemented / unverified.** Source written 2026-11 against the cited legacy files; compiled and clippy-clean in the 2026-11-25 workspace gates; ~30,100 lines in 62 `src` files (tree check 2026-12-04); ~194 inline `#[test]` functions counted by grep. The source document (written before the compile gate) states "never compiled or executed" and "no `tests/` directory"; the tree now has `tests/postgres.rs`, `tests/postgres/` and `tests/run-postgres-tests.sh` — whether they were ever run is **Unknown** (not recorded).
* No differential parity against the Python service has been run. Python legacy suites `test_complimentary`, `test_billing_sync_job`, `test_donation_flow`, `test_aeiv_feed_*` are the oracle and have NOT been run against this code.
* Not deployed (legacy runs in production as of 2026-11-26). Not in `RUST_DEFAULT_SERVICES`.
* CAPTCHA image: **Implemented 2026-11-25** (compiled, 21 unit tests, samples reviewed by eye); NOT validated: Redis-backed store, human/OCR legibility, differential vs the Python renderer.

### What is implemented

Cross-service contracts other services depend on:

| Contract | Where | Value |
|---|---|---|
| Access token | `keys.rs` (`security/keys.py`) | EdDSA, header `{"alg","kid","typ":"JWT"}` (keys sorted, as PyJWT); claims in order `sub, org_id, roles, username, plan, jti, iss, iat, exp, [memberships <=24 of {o,u}], [sid], [av]`; compact JSON; TTL 300 s; issuer `JWT_ISSUER` (default `task-board`); NO `aud` (`bliss-auth` refuses any truthy `aud`); `av` an integer (D-07 moot for minting); `super_admin` only with `allow_super_admin` |
| JWKS | `GET /.well-known/jwks.json` | `{"keys":[{kty OKP, crv Ed25519, x, kid, alg EdDSA, use sig}]}`; previous key added during rotation (`JWT_PUBLIC_KEY_PATH_PREVIOUS` + `JWT_KID_PREVIOUS`) when its kid differs |
| Verification (auth-svc's own routes) | `security.rs` | `bliss-auth` JWT/JWKS pieces + `AuthzGuard(allow_admins=true, RearmOnReject)`; legacy details `missing kid`, `incomplete claims`; guard code as `detail` (re-composed instead of `Authenticator`, which answers `unknown signing key` / `missing claims`) |
| Redis authz | `authz_publish.rs` | `authz:v:<user>` (set-if-newer Lua, TTL 2 h), `authz:ready` (TTL 90 s, only after a full pass), `orgsusp:<org>`=`1` (TTL 10 min; SUSPENDED/DELETION_PENDING/DELETED), pub/sub `authz:changed` `<user>:<ver>` and `orgsusp:changed` `<org>:1|0`; flush after every successful mutating request (503 `AUTHZ_PROPAGATION_PENDING`, `Retry-After: 5` on failure); reconcile every 20 s over a 15 min window with 30 s scan overlap |
| Kafka | `events.rs` | topic `auth.events`, key = `userId`; envelope `eventId` (v7) `orgId` `occurredAt` (ms, Z) `type` + non-null payload; outbox lock key `taskboard:auth:outbox-drain`; 7 secret event types stripped of `resetUrl verifyUrl inviteUrl ownerEmail recipientEmail` and given `outboxId` before Kafka; Murmur2 partitioner (as aiokafka) |
| Audit chain | `audit.rs` | `SHA256(prev \|\| "\x1f".join([org, actor, action, target, canonical meta, at.isoformat(), seq]))`, genesis 32 zero bytes, written through `audit_append()` (migration 0031) under `pg_advisory_xact_lock(hashtext('audit:<org>'))`; `at` from PostgreSQL `clock_timestamp()` rendered as Python `isoformat` |
| Column encryption | `state.rs` | `bliss-crypto` `Cryptor<AnyKek, PgDekStore>` (dev Argon2id KEK or Vault Transit), blind index `SHA-256(DATA_BLIND_INDEX_KEY)` HMAC; encrypt/decrypt inside the org (or bypass) `Tx` |

HTTP routes (all written; legend: DONE = written, TODO = not written):

| Legacy | Rust file(s) | Notes |
|---|---|---|
| `GET /.well-known/jwks.json`, `/healthz`, `/readyz`, `/metrics` | `routes/public.rs` | |
| `POST /auth/login`, `/auth/refresh`, `/auth/logout` | `routes/auth.rs` | |
| `POST /auth/orgs` (placement, trial, Owner, verification mail, MFA-pending) | `routes/orgs.rs`, `routing.rs` | ops notification of capacity alerts is log-only |
| `GET /auth/orgs/mine`, `POST /auth/orgs/{id}/switch`, `/leave` | `routes/auth.rs`, `routes/members.rs` | |
| `GET/PATCH /auth/me`, `/auth/directory`, `/auth/users`, `/auth/users/{id}` | `routes/auth.rs`, `theme.rs` | |
| `/auth/sessions*` | `routes/sessions.rs` | |
| `/auth/members*` (list, role, deactivate, reactivate, remove, member sessions), `GET /auth/audit` | `routes/members.rs`, `members.rs`, `rbac.rs` | |
| `/auth/invites` (create/list/revoke), `/verify`, `/accept` | `routes/invites.rs` | cross-site 307 redirect included |
| `/auth/invites/batch`, `/auth/invites/import/parse` | `routes/invites_batch.rs` | per-email transactions, 5 concurrent, `invite_batches` idempotency; hand-written multipart + CSV readers; xlsx/xls via doc-converter over HTTP |
| `GET /auth/org`, `POST /auth/org/delete`, `/delete/cancel`, `GET/POST /auth/org/mfa` | `routes/org.rs` | |
| `POST /auth/org/ownership/transfer` | `routes/ownership.rs` | idempotent by `operationId`, refusals audited |
| `/auth/password/{forgot,reset,reset/verify,change}`, `/auth/email/{verify,verify/peek,resend}` | `routes/account.rs`, `account.rs` | |
| `/auth/mfa/totp/enroll/{start,confirm}`, `/backup-codes/regenerate`, `/auth/mfa/challenge/verify`, `/auth/mfa/disable` | `routes/mfa.rs`, `mfa.rs`, `totp.rs` | pyotp-compatible TOTP, replay counter, step-up, backup codes (`xxxxx-xxxxx`) |
| `GET /auth/captcha` | `routes/captcha.rs`, `captcha_image.rs`, `captcha::generate_challenge` | `ab_glyph` + bundled DejaVu Sans Bold; rate limit `CAPTCHA_RATE_LIMIT_PER_MINUTE` |
| `/auth/super-admin/login`, `/me`; `/auth/support` | `routes/super_admin.rs` | |
| `/auth/billing/{status,handover,refresh}`, `POST /v1/integrations/aeiv/billing/webhook` | `routes/billing.rs`, `aeiv.rs`, `billing.rs` | signing, pull client, inbox, lifecycle, notices, scheduler. 2026-11-25: `status` adds `subscriptionType` (+ `paymentStatus`/`paymentAmountMinor`/`autoRenew` for a complimentary org, admins only); `handover` 503 is `BILLING_NOT_CONFIGURED`, 409 `COMPLIMENTARY_ACTIVE` while a grant is live; webhook counts `aeiv_webhook_rejected_total{reason}` |
| `GET /auth/billing/donations/availability`, `POST /auth/billing/donations/handover` (AEIV-hosted donations, 2026-11-25 snapshot) | `routes/billing.rs`, `donation.rs`, `billing_svc.rs` | any live member; amount/org/donor read from billing-svc's record; 10 tokens/user/minute; `donation.*` events stored then forwarded to billing-svc, never touch the subscription state machine. **The donation design was reworked after this snapshot** (BlissWork-owned USD flow, AEIV relay retained per owner decision); see [DONATIONS](../../billing/DONATIONS.md) for the current design — this table row only records what the Rust port was written against |
| `GET /internal/v1/orgs/{org}/entitlement` (messaging-svc's mail worker) | `routes/internal.rs` | `plan`, `suspended`, `subscriptionType`, `access` |
| `/internal/users/{id}`, `/audit/verify/{org}`, `/keys/rotate/{org}`, `/users/reproject/{org}`, `/v1/orgs/{org}/admins`, `/outbox-events/{id}`, `/audit/file-events`, `/audit/org-setting-events` | `routes/internal.rs` | |
| `POST /internal/v1/admin/exemptions/check` (billing-svc's contract) | `exemptions.rs` | |
| `/admin/v1/me`, `/audit`, `/audit/verify`, `/exemptions` (list, create, check, revoke, per-exemption audit) | `routes/admin.rs` | platform admin audit chain included |
| `/admin/v1/monitoring/{overview,services,timeseries,alerts,links}` | `routes/admin_reads.rs` + `admin_ops.rs` (Prometheus/Alertmanager over `reqwest`) | |
| `/admin/v1/overview` | `routes/admin_reads.rs` | same `available:false` + reason contract as legacy |
| `/admin/v1/users`, `/workspaces`, `/workspaces/{id}`, `/platforms`, `/credits`, `/ledger`, `/modules`, `/geo`, `/visitors`, `/downloads`, `/trials`, `/currency`, `/social` | `routes/admin_reads.rs` | visitors/downloads/social stay explicitly un-instrumented, as legacy |
| `/admin/v1/alerts` (+`/scan`, `/settings`, `/{id}/ack`, `/{id}/resolve`) | `admin_reads.rs` + `admin_ops.rs` (alert engine: expiring exemptions, failed logins, integrations, credit/revenue/trial/activity thresholds) | mutations written to the platform admin audit chain |
| `/admin/v1/integrations` (+PATCH `/{provider}`), `/settings` (GET, PATCH) | `routes/admin_reads.rs` | |
| `/admin/v1/export/{users,workspaces,ledger,audit}.csv` | `routes/admin_reads.rs` | formula guard, `X-Total-Count`, `X-Export-Truncated`, 5000-row cap, each export audited |

The `/admin/v1/*` read models were transcribed from `app/admin/*.py` and never diffed against legacy JSON.

Background work, CLIs, middleware:

| Legacy | Rust | Notes |
|---|---|---|
| Outbox poller (`events/poller.py`) | `events.rs::Poller` | Murmur2 partitioner; own poller because the shared worker lacks per-row transform (see requests) |
| Authz publisher + reconcile loop + request middleware | `authz_publish.rs`, `middleware.rs` | |
| Middleware stack, default + sensitive limiters | `middleware.rs`, `ratelimit.rs` | see rate limits |
| `jobs/prune_refresh_tokens`, `prune_event_tables`, `redact_expired_secrets`, `expire_pending_secrets_once`, `org_delete_notices.warn_expiring` | `jobs.rs`, `routes/org.rs`, CLI subcommands in `main.rs` | |
| Routing directory/placement/policy/decision/redirect/events | `routing.rs` | |
| Routing CONSUMER, capacity REPORTER (boot backfill), ops alerts | `routing_workers.rs` | consumer only with a configured peer; group `auth-routing-<SITE_ID>` |
| `jobs/purge_orgs`, `audit_archive` (+ loop), `jobs/audit_reconcile`, billing scheduler tick | `jobs.rs`, `archive.rs`, `aeiv.rs` | |
| `jobs/billing_sync` (advisory lock, run ledger `billing_sync_runs`, `--check`, Pushgateway metrics) + `billing/reconcile.py` (feed checkpoints 0037, persistent replay 0038, donation reconciliation) | `billing_sync.rs`, `feed.rs` | 2026-11-25; only the pure parts are tested |
| `billing/complimentary.py` + `jobs/grant_complimentary.py` (owner-only; NO HTTP route by design) | `complimentary.rs`, `billing.rs` (`Facts::complimentary`), CLI `grant-complimentary` | 2026-11-25 |
| `routes/rbac_policy.py`, `invites*`, `members_service` | `rbac.rs`, `members.rs`, `routes/invites*.rs` | 2026-11-25: `assert_admin_governance` / `ADMIN_MANAGEMENT_REQUIRES_OWNER` removed; any live admin may invite any role; an `org_admin` invite is honoured at acceptance only while its issuer is still an active admin; admin-to-admin status audits carry `meta.targetRole = "org_admin"` |
| Tracing (`tracing.py`) | none | not ported workspace-wide (D-I8) |

**Operational CLI** (`auth-svc <command> [--dry-run]`) [WRITE for all except `--check`, `show`, dry runs]: `prune-refresh-tokens`, `prune-event-tables`, `redact-expired-secrets`, `expire-pending-secrets-once` (one-time), `warn-expiring-org-deletions`, `purge-orgs`, `billing-sync [--check [--max-age-minutes N]]` (exit 1 when a step failed or, with `--check`, when no completed run is recent; 0 and a log line when another run holds the advisory lock; 2 on bad arguments), `grant-complimentary grant --org-id ID --expect-org-name NAME --seats N [--plan monthly|annual] [--years N] --reason TEXT [--authority TEXT] [--dry-run] | revoke --org-id ID --reason TEXT [--authority TEXT] [--dry-run] | show --org-id ID` (JSON on stdout, `refused: ...` + exit 2 on a refused request), `audit-reconcile [--org <uuid>] [--anchor]` (exit 0/1/2), plus `healthcheck`. The server additionally runs the outbox poller, the authz reconcile loop, the audit-archive exporter, the capacity reporter and (with a configured peer) the routing consumer.

**New config of the 2026-11-25 delta** (names/defaults as legacy; out-of-range values fail startup by NAME): `DONATIONS_ENABLED` (true), `DONATION_RECONCILE_MIN_AGE_MINUTES` (5, >=1), `DONATION_RECONCILE_MAX_AGE_DAYS` (30, >=1), `DONATION_RECONCILE_BATCH` (200, 1..500), `AEIV_FEED_LOOKBACK_MINUTES` (120, 5..10080); `BILLING_INTERNAL_BASE` / `BILLING_INTERNAL_TOKEN` already existed. Other env names cited: `JWT_ISSUER`, `JWT_PUBLIC_KEY_PATH_PREVIOUS`, `JWT_KID_PREVIOUS`, `TRUSTED_PROXY_HOPS`, `AUDIT_ARCHIVE_DATABASE_URL`, `TELEMETRY_DATABASE_URL`, `BILLING_DATABASE_URL`, `DATA_BLIND_INDEX_KEY`, `CAPTCHA_RATE_LIMIT_PER_MINUTE`, `SITE_ID`.

Source layout: `Cargo.toml`, `Dockerfile`, `Dockerfile.dockerignore`, `assets/` (DejaVu font), `src/{lib main config error validate pyjson dbx password tokens keys security state service session_events audit events authz_publish redisx ratelimit middleware billing captcha captcha_image mfa theme account totp rbac members routing routing_workers jobs archive aeiv exemptions adminsrc admin_reads admin_ops donation billing_svc billing_sync feed complimentary clock}.rs`, `src/routes/{mod auth public sessions account mfa members invites invites_batch org orgs ownership internal billing super_admin admin admin_reads captcha}.rs`, `tests/`. `tokens.rs` (opaque secret = 32 random bytes base64url no padding, SHA-256 storage form, backup codes, constant-time compare) is the only file kept from the pre-existing fragment.

### Deliberate and unavoidable differences from legacy

1. Body larger than 1 MiB WITHOUT `Content-Length` is cut by axum's body limit, not by the streaming check (413 either way, body text differs).
2. `HEAD` on a GET route is served (axum); FastAPI answers 405.
3. Org slugs are ASCII-only (non-ASCII letters act as separators; legacy transliterates with `text-unidecode`); names entirely non-ASCII slug to `org`.
4. `EmailStr` rejection text after `value is not a valid email address:` is approximated; acceptance is an approximation of `email-validator` (no IDN/punycode, no deliverability check).
5. 422 bodies carry `type`/`loc`/`msg` only (no `input`/`ctx`); messages follow pydantic v2 for the supported rules (`missing`, `string_type`, `string_too_short/long`, `int_parsing`, `greater_than_equal`, `less_than_equal`, `bool_parsing`, `json_invalid`, theme/avatar rules); rarer pydantic shapes are not reproduced.
6. Timestamps are formatted by PostgreSQL (`dbx::iso_z`, `isoformat`); `now()` is the transaction start where Python read the wall clock at the call.
7. Raw non-UUID ids reaching a `uuid` column answer 400 `invalid request` (legacy `DataError` handler), reproduced for the routes ported.
8. `Set-Cookie` attribute order follows Python's `http.cookies` (`HttpOnly; Max-Age; Path; SameSite; Secure`).
9. CAPTCHA store/validation, JWKS fetch (`bliss-auth` `HttpJwksFetcher`, 3 s, breaker) and DEK cache come from shared crates with their own documented differences.
10. **Rate limits (D-06 open).** `ratelimit.rs::sensitive_rule` reproduces EVERY legacy per-endpoint number and window (`/auth/login` 10/60, `/auth/refresh` 30/60, `/auth/orgs` 5/60, `/auth/invites/batch` 5/300, `/admin/v1/alerts/scan` 10/60, ...). That limiter was hand-written in Python (not slowapi): key `authrl:<METHOD>:<path>:<ip>`, `INCR`/`EXPIRE`/`TTL`, `Retry-After` = remaining TTL, in-process fallback on Redis errors — ported as-is, so bucket-compatible with Python replicas. The slowapi default (120/min per `user:<id>` else `ip:<ip>`, all routes, fail open, `X-RateLimit-*`) is NOT: key text is library-internal, so Rust uses a fixed-window `INCR` (`auth-svc:ratelimit:<key>:<window>`); in a mixed rollout a caller can get up to 2x and `Retry-After` on 2xx is absent (D-I2 pattern). Client IP = rightmost-minus-`TRUSTED_PROXY_HOPS` `X-Forwarded-For` entry.

Admin read-model differences:

* `adminsrc.rs` is the single boundary for the two read-only databases (telemetrydb, billingdb): one lazy service-local `sqlx::PgPool` each, as legacy `admin/db.py` (max 4 = pool 2 + overflow 2, 1800 s recycle, `statement_timeout=30000`, `SET TRANSACTION READ ONLY` per use, 30 s availability cache with `to_regclass` required-table checks). Not a `bliss-db` pool (question 9 below). Telemetry reads also `set_config('app.bypass_rls','on',true)`, as legacy.
* TLS: legacy maps any non-`disable` sslmode to a verifying context; `adminsrc::normalize_sslmode` maps those to `verify-ca` (keeps `verify-full`). Whether sqlx `verify-ca` equals the Python context (hostname check) is unverified.
* `list_users` decrypts email and display name with the service `Cryptor`; legacy appears to misuse the `cryptor` factory there and the Rust code implements the evident intent. Flagged for review, not decided (question 10).
* Cross-database "joins" are two-step id intersections, as legacy. No timestamps are parsed in Rust (D-C1); date ranges are resolved/formatted by PostgreSQL.
* Legacy shutdown disposal of the admin engines is not ported.

Differences of the 2026-11-25 delta: (1) the tick retries any internal (500) failure per org three times (legacy: only dropped-connection errors); (2) a database failure while storing a pulled snapshot is reported to the scheduler as an AEIV failure (500) and holds the suspension back, where legacy would raise; (3) `billing_sync_done` logs the stats as one JSON field; (4) CLI JSON is `serde_json` pretty output (non-ASCII not `\u`-escaped); (5) `str.casefold()` approximated by lower-casing with `ss` for `ß`; (6) the donation-pass `failed` branch (unexpected exception inside reconciliation) does not exist; (7) recorded failure text of an inbox event billing-svc could not be reached for is `ApiErr: billing_svc_<status>_<code>` (legacy `BillingSvcError: ...`); (8) `--check` reads only the database and needs no signing keys or Redis (legacy skips `init_cryptor` for it too).

### Not implemented / 501 paths and why

* Tracing/OTel (workspace-wide, D-I8). `notify_deleted` is written but not called by the purge flow (legacy does not call it from `purge_orgs` either; kept for the billing-deleted flow).
* Slug transliteration (`deunicode`) and exact `email-validator` text: approximated (no crate locked).
* Multipart via `multer`: not used (hand-written parser).
* No 501 routes are listed in the source.

### Owner decisions outstanding

| ID | State for auth-svc |
|---|---|
| D-06 | Open; only the slowapi default 120/min limiter is affected (option A/B/C unconfirmed) |
| D-07 | Moot for minting (`av` is always an integer); verifiers (shared crates) follow Python (reject `2.0`); confirm no consumer needs a float `av` |
| D-04 | Open; nothing in code, `audit_append()` is the only write path; whether `scripts/provision-audit-roles.sql` has run in production decides whether the app role may INSERT into `audit_log` directly (this service never does) |
| BW2-03 | Open; no crypto/auth contract changed, port is exact |
| D-C1 | Open; no date-time crate, PostgreSQL formats/compares all timestamps |
| D-I8 | OTel not ported |

### Verification run

* Unit tests only (inline `#[cfg(test)]`, pure logic): JSON rendering, audit/admin-audit hashing, key/JWT round trip against `bliss_auth::jwt::decode`, TOTP RFC 6238 vectors, AEIV signature round trips, rate-limit table, origin/CORS rules, cookies, state machine, placement/route decisions, theme parsing, CAPTCHA store, multipart/CSV readers, archive chain recomputation. CAPTCHA: 21 unit tests (2026-11-25).
* 2026-11-25 delta tested without a database: resolver for every grant state (live, not started, expired, revoked, grant without period end, none) with exact timestamps, UTC civil arithmetic and `add_years` (29 Feb), grant term validation, CLI parsing/output shapes, donation claims and payable rules, feed page validation and ledger stats, tick counts, metric lines, billing-svc client and AEIV pull client against in-process fake servers (signature over method, path+query, sha256(body)), the entitlement body, RBAC matrix, config bounds.
* NOT verifiable without real PostgreSQL/Kafka/AEIV and NOT run: every SQL statement of `complimentary.rs`, `feed.rs`, `billing_sync.rs`, grant/takeover/conflict branches of `aeiv::apply`, advisory-lock behaviour, RLS interaction of the new tables, Pushgateway push, the `/admin/v1/*` SQL (telemetrydb `activity_daily`/`activity_events`/`user_sessions`; billingdb `credit_ledger`/purchases/trials; authdb `admin_alerts`/`admin_alert_settings`/`admin_integrations`/`admin_settings`; `::bigint`/`::float8` casts, `to_regclass` checks).
* Planned and not done: Postgres/Redis/Kafka tests (`tests/` + `run-postgres-tests.sh` pattern exist in tree), parity tests vs legacy (token claims, refresh reuse matrix, authz publication, audit hash vectors, AEIV signature vectors).

### Deployment and rollback

* Overlay: `docker-compose.rust.d/auth-svc.yml` exists; auth-svc is NOT in `RUST_DEFAULT_SERVICES` and is in `RUST_DRAIN_SERVICES` (stop legacy replicas before starting Rust: short per-service outage).
* Rollback = the Python service image and schema (legacy migrations unchanged; audit chain and token contract are shared).
* Dockerfile ships the CAPTCHA font (`assets/`). Env: see lists above; billing-svc link needs `BILLING_INTERNAL_TOKEN`/`BILLING_INTERNAL_BASE`.

### Open shared-crate requests and blockers

(From the merged `auth-svc/REQUESTS.md`, last modified 2026-11-25; none confirmed applied except item 0.)

* **Applied:** Murmur2 partitioner (`Partitioner::Murmur2`, `Producer::partitioner`).
* `bliss-redis`: add `publish`, a set-if-newer script, non-transactional pipelines of `SET .. EX` / `DEL` / `PUBLISH`, `INCR`, `EXPIRE`, `TTL`, `HSET`/`HGETALL`/`HINCRBY`, `EVAL` returning an integer. Meanwhile `src/redisx.rs` carries its own; it relies on `AuthzGuard::build` -> `Redis::open` having installed the rustls `ring` provider.
* `bliss-outbox-worker`: `Publish::publish` must receive the outbox ROW ID (and ideally the parsed payload) for a per-row transform (`_redact_for_publish`). Until then auth-svc has its own `events::Poller` (same advisory lock/claim/oversize/attempt rules; 60 s backoff cap as legacy auth-svc, shared crate caps at 30 s).
* `bliss-db`: typed `Tx::rescope(Tenant)` (bypass to one org in the same transaction, create-org slug probe); `dbx::rescope_to_org` issues the two `set_config` statements by hand.
* `bliss-auth`/`bliss-authz`: none needed; one flow for all services would need `Authenticator` strict-kid option + configurable claim messages.
* New crates: `axum` `multipart` (`multer`) optional; transliteration crate (`deunicode`) optional; xlsx/xls import needs none (doc-converter over HTTP).
* Questions: 0. second PostgreSQL pool for the audit archive (`AUDIT_ARCHIVE_DATABASE_URL`, INSERT/SELECT-only role) opened with `sqlx::PgPool` directly — acceptable or provide an unscoped `bliss-db` constructor? 1. D-06 option A/B/C. 2. D-07 float `av`. 3. D-04. 4. BW2-03. 5. D-C1. 6. slug transliteration / `EmailStr` text acceptable? 7. keep legacy `Instrumentator` metric names (`bliss_http_metrics::instrument` is the outermost layer)? 9. `adminsrc` pools (unscoped read-only `bliss-db` pool could also carry the audit-archive pool). 10. `list_users` intent vs legacy bug. All **Open** (no answers recorded).
* Lock edit: done in tree (`auth-svc` is a workspace member, `Cargo.lock` regenerated 2026-11-25); dependency list is in `rust-services/auth-svc/Cargo.toml` (notably `redis 1.8` with `script`/`tokio-comp`/`tokio-rustls-comp`, `bliss-crypto` feature `postgres`, `bliss-db` feature `system-scope`, `bliss-error` feature `axum`).

### Known risks

* Largest Rust service (~30 k lines) with the least runtime verification; SQL of the admin read models and billing-sync never run against real schemas.
* Mixed Python+Rust fleet: slowapi default limiter budgets not shared (up to 2x); drain-based rollout.
* Audit-chain exactness depends on `at` rendering and canonical meta JSON matching Python byte for byte (hash vectors not yet checked against legacy).
* `verify-ca` vs Python verifying context unverified (non-prod only matters if sslmode is not `verify-full`).
* Donation routes were written against a design that has since been reworked (see DONATIONS.md).

#### Audit findings (2026-11-24)

Independent read-only audit of the source of 2026-11-23 (13 findings, F-auth-01..13; programme view in MIGRATION_STATUS.md, last section). **Closed 5:** F-auth-01 (captcha route registered, `routes/mod.rs:37`; the Redis-backed store is unexercised), F-auth-02 (lock regenerated 2026-11-25), F-auth-04 (141 real-PG tests, no Redis), F-auth-06 (Argon2 concurrency capped by a semaphore, `password.rs`), F-auth-07 (cached partition count and `spawn_blocking` in `bliss-kafka/producer.rs`). **Open or Unknown 8:**

* **F-auth-03 High, ops. Open.** `scripts/purge-orgs.sh:50`, `billing-sync.sh`, `redact-expired-secrets.sh`, `refresh-token-prune.sh`, `prune-event-tables.sh` and the prod compose auth healthcheck (`python -I -S -c ...`) still use `python -m app.jobs.*`; the Rust CLI is `/app/auth-svc <cmd>`. The overlay `docker-compose.rust.d/auth-svc.yml` exists now, the scripts are unchanged (checked 2026-12-04): an image swap would stop the GDPR purge and mark the container unhealthy.
* **F-auth-05 Medium. Open.** `bliss-db/src/migrate.rs` does not prepend `app.bypass_rls`; migrations 0018, 0029, 0031 run DML on RLS tables. Only a restore-then-migrate or a fresh DB with data is exposed.
* **F-auth-08 Low. Unknown.** A chunked body of 1-2 MiB without `Content-Length` may be accepted (axum default limit) where legacy answers 413; `middleware.rs` checks the declared length only.
* **F-auth-09 Low. Open (owner).** Default 120/min limiter is not bucket-compatible with slowapi (D-06).
* **F-auth-10 Low. Open.** Admin permission model collapsed to the `SuperAdmin` extractor (`routes/admin.rs`); the legacy ADMIN-002 narrower-role hook is gone.
* **F-auth-11 Low. Unknown.** Unused deps and stale module headers (`routes/internal.rs:15`, `jobs.rs:13`).
* **F-auth-12 Info. Open (preserved).** Legacy weaknesses kept: CSRF origin guard allows absent/`null`/localhost Origin; super-admin login has no MFA (5/min per IP); unauthenticated `/metrics`; hard-coded support recipient; super-admin tokens not revocable before 3600 s; `/internal/*` protected by one shared secret.
* **F-auth-13 Info. Open.** No `traceparent` on Kafka records (OTel export not implemented).

Audit facts still true: 107 of 108 legacy routes were present (the missing one was the captcha route); D-04, D-06, D-07, BW2-03 and the JWT `aud` decision are open.

---

## billing-svc

> **Donation code removed 2026-12-05.** The Rust billing-svc donation modules (`donation_sync.rs`, `donation_metrics.rs`, `routes/donations*.rs`, `store/donations.rs`), the `/api/v1/billing/donations*` and `/internal/v1/billing/donations*` routes, the `DONATION*` settings, the donation DTOs/validators and the donation Postgres tests described in this section were deleted. The Razorpay webhook now answers `ignored / unknown order` for any order that is not a credit purchase. Credit purchases, the ledger, renewals and reconciliation are unchanged. Every donation sentence below is **historical** (retained audit documentation). See [../../billing/DONATIONS.md](../../billing/DONATIONS.md) (removal record).

Python/FastAPI to Rust. Legacy: `services/billing-svc` (FastAPI, SQLAlchemy/asyncpg, aiokafka, httpx, structlog), 24 routes, 10 migrations (+ 0011 `donations_via_aeiv`), one in-process worker (outbox poller), two CLI jobs. Rust: `rust-services/billing-svc/`.

### Status & evidence class

* **Implemented / unverified.** Source written 2026-11-23/25; a workspace member since the 2026-11-25 remediation (the source text's "not a workspace member, no `Cargo.lock` entry" is stale); ~11,100 lines in 45 `src` files (2026-12-04). Compile/clippy/unit gates green 2026-11-25 (workspace-level). The 8 `#[ignore]` PostgreSQL donation tests and the rest of `tests/postgres.rs` have NOT been run (no PostgreSQL on the writing host; later runs **Unknown**). No differential test against the Python service. Razorpay never contacted (test or live). Real FX provider never called.
* Not deployed (legacy Python runs). Overlay exists; not in `RUST_DEFAULT_SERVICES`.

### What is implemented

HTTP:

| Legacy | Rust | Notes |
|---|---|---|
| `GET /healthz` `{"status":"ok"}` | `routes/health.rs` | no version key |
| `GET /readyz` | `routes/health.rs` | DB `SELECT 1` (failure = unhandled 500 as legacy), then 503 `not_ready` + missing Razorpay setting NAMES |
| `GET /metrics` | `routes/health.rs` | `bliss_http_metrics` recorder + shared-crate metrics |
| `GET /api/v1/billing/balance`, `/ledger` (`limit` 1..200 default 50, `before` cursor), `/balance/reconcile` (org_admin) | `routes/balance.rs` | |
| `GET|POST /packages`, `GET|PATCH /packages/{id}`, `GET /pricing`, `PUT /pricing/{key}` | `routes/catalog.rs` | writes need a `platform_operators` row; pricing change emits `billing.pricing_changed.v1` |
| `POST /purchases/quote`, `POST /purchases` (201, `Idempotency-Key`), `GET /purchases/{id}` (all org_admin) | `routes/purchases.rs` | quote in `pricing.rs`, FX in `fx.rs` |
| `POST /purchases/{id}/retry`, `/confirm` (org_admin) | `routes/resolution.rs` | |
| `GET /donations/limits`, `POST /donations` (201), `GET /donations` (`limit` 1..50 default 20, `before`), `GET /donations/{id}` (any member; no `confirm` route) | `routes/donations.rs` | AEIV-based donation record (see below) |
| `GET /internal/v1/billing/donations/pending`, `GET .../donations/{id}`, `POST .../donations/apply` | `routes/donations_internal.rs` | `X-Internal-Token`; state applied by `donation_sync.rs` |
| `POST /webhooks/razorpay` | `routes/webhook.rs` | HMAC over raw bytes |
| `PUT /internal/v1/billing/orgs/{org_id}/init`, `POST|DELETE .../memberships/{user_id}` | `routes/internal.rs` | `X-Internal-Token` = `BILLING_INTERNAL_TOKEN`, 401 on mismatch/unset |
| unknown path / wrong method | `routes/mod.rs` | `{"detail":"Not Found"}` / `{"detail":"Method Not Allowed"}` (Starlette bodies) |
| `RequestIDMiddleware`, `BodySizeLimitMiddleware` (1 MiB, Content-Length only, plain text 413/400), `CORSMiddleware(WEB_ORIGIN, credentials, *)` | `middleware.rs` | Starlette CORS reproduced (preflight 200/400, `Vary: Origin`, credentials header on every Origin request) |
| error envelope `{"error":{code,message,requestId[,details]}}`, pydantic 422 shapes | `bliss-error`, `error.rs`, `validate.rs`, `dto.rs` | FastAPI order: JSON decode, auth dependencies, all field errors in declaration order |

Domain, workers, jobs:

| Legacy | Rust | Notes |
|---|---|---|
| `ledger.py` | `ledger.rs`, `exemptions.rs` | alert event `membership.low_balance`, once per org per UTC day, re-armed on top-up |
| `purchase_settlement.py` | `settlement.rs` | `validate_paid_amount` exact decimals; grant key `purchase:{id}` |
| `purchase_order_orchestration.py`, `purchase_attempts.py` | `orders.rs` | 3-phase durable-receipt order creation |
| `razorpay.py` | `razorpay.rs` | create/find-by-receipt/get/list; checkout + webhook HMAC (hex, constant time, fail closed) |
| `fx.py`, `pricing_quote.py` | `fx.rs`, `pricing.rs`, `dec.rs` | no fallback rate; Decimal ROUND_HALF_UP |
| `renewal.py`, `membership_commitment.py` | `renewal.rs`, `commitment.rs`, `timeutil.rs` | trial/grace/suspend/recover, no back-charge |
| `reconciliation.py` | `reconciliation.rs` | ambiguous-order recovery + stale-purchase reconciliation |
| `outbox_helpers.py`, `outbox_poller.py` | `store/outbox.rs`, `bliss_outbox_worker` | topics `billing.events.v1` (key `orgId` or `orgId:userId`), `billing.pricing_changed.v1` (key = pricing key); lock key `taskboard:billing:outbox-drain`; 500 ms poll, batch 100, 1 MiB limit, 600 attempts, ack before mark; Murmur2 partitioner set in `main.rs` |
| `jobs/run_renewals.py`, `jobs/run_reconciliation.py` | `jobs.rs` + `main.rs` | `billing-svc run-renewals [--dry-run]`, `billing-svc run-reconciliation [--dry-run] [--max-age-minutes N] [--limit N]` (legacy had no production unit for either; none added) |
| `db.py` migrations (lock `billing-svc:migrations`, checksum ledger) | `bliss_db::migrate::run_with_lock_key` | reuses `services/billing-svc/migrations` |
| `config.py` | `config.rs` | prod safety, Razorpay readiness |
| `auth.py`, `platform_authz.py` | `auth.rs` + `bliss-auth` + `bliss-authz` | EdDSA/JWKS/issuer, `RearmOnReject` guard, org_admin role, `platform_operators` |

**Donations via AEIV (port of the 2026-11-25 legacy change, migration `0011_donations_via_aeiv.sql`).** Files: `src/donation_sync.rs`, `donation_metrics.rs`, `routes/{donations,donations_internal}.rs`, `store/donations.rs`, `dto.rs`, `config.rs`, `routes/webhook.rs`. billing-svc creates only a `pending` USD record (`payment_provider='aeiv'`); it never contacts AEIV or Razorpay for a donation and never settles one from a browser (no `confirm` route; router answers plain 404). A donation changes state only when auth-svc forwards a verified AEIV event/pull snapshot to `POST /internal/v1/billing/donations/apply` (versioned, idempotent, refund totals only grow, mismatch refused and counted, audit row in `support_donation_transitions`). No outbox rows/Kafka messages from donations. The Razorpay webhook resolves only `payment_provider='razorpay'` donations. Settings (names, defaults, bounds as legacy `app/config.py`; unparseable/out-of-range fails startup): `DONATIONS_ENABLED` (default **true**; gates NEW donations only, 503; history, status, retry with a known `Idempotency-Key`, snapshots and webhooks keep working), `DONATION_MAX_PER_HOUR` (10, >=1), `DONATION_OPEN_MINUTES` (30, >=1), `DONATION_MAX_USD` (5000, 1..=1,000,000; OWNER DECISION in legacy: set to the limit AEIV confirms). No AEIV enable flag or AEIV secret in billing-svc. **Scope note:** this describes the Rust port of the 2026-11-25 AEIV-hosted design; the later BlissWork-owned USD donation flow and the retained AEIV relay are described in [DONATIONS](../../billing/DONATIONS.md) and may supersede these routes.

Other cross-service contracts:

* Kafka: only producer; topics above; no `eventId` in payloads (legacy has none); `kind` values `membership.low_balance`, `membership.suspended`, `membership.grace_started`; timestamps `isoformat()` with `+00:00`. Consumer: notification-svc.
* auth-svc -> billing: `/internal/v1/billing/*` with `X-Internal-Token` = `BILLING_INTERNAL_TOKEN`. billing -> auth-svc: `POST /internal/v1/admin/exemptions/check` with `AUTH_INTERNAL_TOKEN` (2 s, fail-open).
* Redis: only through `bliss-authz` (`authz:v:*`, `orgsusp:*`, `authz:ready`); `AUTHZ_REDIS_URL`/`REDIS_URL` required in production.
* Idempotency keys that must stay byte-identical across a Python-to-Rust cutover: `purchase:{purchase_id}`, `membership_renewal:{org}:{user}:{period_start.isoformat()}` (microseconds kept when non-zero), `credit-debit:{org}:{key}` (advisory lock), `purchase_order:{id}` / `donation_order:{id}`.
* Metrics emitted: `http_*` (instrumentator names), `authz_check_total`, `db_pool_*`, `outbox_dead_lettered_total`, `billing_donation_snapshot_mismatch_total`, `billing_donation_snapshots_total{outcome,trigger}`, `billing_donation_rate_limited_total`, `billing_donation_in_progress_refused_total`.

Files: `Cargo.toml`, `Dockerfile`, `Dockerfile.dockerignore`, `deploy/docker-compose.rust.yml`, `tests/{postgres.rs,run-postgres-tests.sh}`, `src/{lib main app auth commitment config dec donation_metrics donation_sync dto error exemptions fx jobs ledger logx middleware orders pricing pyval razorpay reconciliation renewal settlement state timeutil validate}.rs`, `routes/{mod balance catalog donations donations_internal health internal purchases resolution webhook}.rs`, `store/{mod attempts catalog donations ledger membership outbox purchases}.rs`. All SQL lives in `src/store/`; handlers and domain modules never touch SQL.

### Deliberate and unavoidable differences from legacy

1. **Order-creation lock**: legacy holds a session-scoped `pg_try_advisory_lock(hashtext(key))` on a dedicated pooled connection across the Razorpay call. `bliss-db` offers only `Tx`; a session lock inside a `Tx` would leak onto the pooled connection, so `store::OrderLock` holds the transaction-scoped `pg_try_advisory_xact_lock` on an open, otherwise empty `Tx`. Same key (`purchase_order:{id}` / `donation_order:{id}`), same key space (interlocks with a running Python replica), still non-blocking, released by rollback even on cancellation or a dead connection.
2. A non-UUID `org_id` in a JWT is a 500 on every JWT route (legacy only failed org-scoped queries); auth-svc mints only UUIDs.
3. `json_invalid` 422: decoder message always `Expecting value`, position is serde's column.
4. `createdAt` datetime errors: only speedate's wording for the common failures.
5. 405 responses carry a sorted `Allow` (legacy: Python set order). `/docs`, `/redoc`, `/openapi.json` (non-production) and the Starlette trailing-slash redirect are not reproduced.
6. Service logs use the structlog dialect (`bliss-observability`); shared-crate lines use `tracing` JSON.
7. HTTP RED metrics are added (legacy had none; additive).
8. `Db::connect` refuses a superuser/BYPASSRLS role outside development; the billing STAGING compose stack connects as the Postgres bootstrap superuser, so the Rust candidate would refuse to start there (needs a non-superuser staging role or a named development override).
9. Razorpay timeouts: connect 10 s + read 10 s, redirects not followed.
10. Timestamps cross the database as `to_char` text and numerics/jsonb as text (no chrono/json/decimal in sqlx).
11. Donations: integers beyond `i64` in a snapshot are `invalid` (Python: `mismatch` or 500); `paid_at` parsed in extensible ISO 8601 forms only and a zoneless `paid_at` read as UTC; `donation_id` must be a JSON string; `prometheus_client` `*_created` series not emitted; non-ASCII `Idempotency-Key` header bytes treated as absent. All refuse; none accepts what Python refuses.

Legacy quirks reproduced on purpose (do not "fix"): `FxUnavailableError`, `RazorpayDisabledError` and transport errors escape as 500 wherever legacy has no `except` (quote/initiate on FX failure; `retry` on any Razorpay failure; `confirm` on anything but an HTTP >= 400 answer; `POST /donations` with the gateway disabled leaves a pending row and answers 500 — superseded for donations by the AEIV design, which no longer calls Razorpay); internal routes: body 422 precedes token 401, malformed uuid is a 500 after the token check; Python `or` semantics (`requested_credits or credits`, `total_payable_inr_cents or amount_cents` for the order amount but `is None` for settlement), `bool` counted as number in `billing_pricing` values, `int(float)` truncation, `str(int(paise) / 100)` float repr for settlement amount; reconciliation lists `pending` attempts with NULL order id as `None` (Razorpay rejects: `api_error`).

### Not implemented / 501 paths and why

**Blocked on D-01 (not implemented by design):** database-enforced tenant isolation (RLS policies, forced-RLS startup check — `require_forced_rls` is NOT called, `org_id` on `credit_purchase_attempts`/`outbox`, runtime role split), system-scope policy for webhook/scans, rate limiting (legacy has none; D-06 / D-01 question 4), signed internal assertion (internal routes still take `org_id` from the URL path under the single per-callee `X-Internal-Token`, D-01 question 7).

**The D-01 boundary** (what changes when D-01 is answered, confined to `Store::begin`, the I/S-class statements, a new migration, startup): every unit of work starts with `Store::begin(Scope)`: `Scope::Org(org)` -> `bliss_db::Db::begin(Tenant)` (sets `app.org_id`, unread today); `Scope::System(Purpose)` -> `begin_system(CrossOrgWorker)` (sets `app.bypass_rls`, unread today); the `system-scope` feature is enabled only for this. By-id (class I) and cross-org scan (class S) statements are filtered only at application level as in legacy ("~30 by-id statements"):

* purchases: `fetch_by_id`, `lock_by_id` (FOR UPDATE), `set_gateway_order_id`, `backfill_gateway_order_id`, `mark_completed`, `set_failed_reason`, `mark_order_failure`, `set_gateway_last_event`, `stale_pending_ids` (S).
* attempts (no `org_id` column): `insert_pending`, `find_ambiguous`, `resolve_order_id`, `resolve_purchase_id`, `mark_captured`, `mark_failed`, `captured_order_id`, `latest`, `supersede`, `non_final`, `ambiguous_before` (S).
* donations (migration 0011): `existing_by_key`, `insert_pending`, `fetch`, `list` (O); `recent_creations`, `has_open_aeiv_donation` (O, abuse guards); `lock_razorpay_by_gateway_order_id` (S, webhook, direct-flow rows only); `mark_completed`, `mark_failed` (I, legacy webhook branch); `list_pending`, `fetch_by_id`, `lock_for_apply`, `remember_order`, `apply_update`, `insert_transition` (S, auth-svc/AEIV apply).
* memberships: `due_memberships` (S, renewal scan).
* ledger: the `before` cursor subselect `SELECT created_at FROM credit_ledger WHERE id = $` has no org predicate (outer query does), preserved. outbox: no org column; cross-org by design.

Not done: differential test vs the Python service (API, events, money paths); Razorpay test-mode run (capture hedge, `receipt` filter); real FX provider; scheduling of `run-renewals`/`run-reconciliation`.

### Owner decisions outstanding

* **D-01 (OPEN, not decided):** all questions in the packet; until answered billing keeps legacy behaviour and `store/` is the only place that changes. No RLS policy, rate limiter, new auth scheme or schema change was added.
* D-06 (no limiter in legacy; no bucket to reproduce) and D-C1 (chrono-free: `timeutil.rs`, `dec.rs`) untouched.
* Review with the owner: differences 1 and 8 above, and `pyval`/`dec` edge cases (28-digit Decimal context vs i128 coefficients).
* `DONATION_MAX_USD`: set to the limit AEIV confirms (owner decision in legacy).

### Verification run

* Unit tests (pure logic) in each module: snapshot validator/decision table, config bounds, DTOs, response mapper, metrics. Workspace gates 2026-11-25 (see top).
* `tests/postgres.rs` (`#[ignore]`) + `tests/run-postgres-tests.sh`: 8 donation tests translated from legacy `test_donation_events.py` / `test_donations.py` at store level (apply flow, refunds, disputes, mismatch/orphan/legacy/invalid, pull, concurrency, idempotent creation, paging and isolation, abuse-guard queries, pending list, webhook filter, DB constraints). **Never run** as of the source document.
* Not tested at all: HTTP status codes/headers of the new donation routes (401 vs 422 order, 429 `Retry-After`, 503, 404 for malformed ids) — need a running service with a JWT.
* Next steps listed by the source (still open): run postgres tests on a dev host; differential harness (quote rounding, settlement, webhook replay/double-capture, retry, reconciliation with a mock Razorpay, idempotent replay, renewal state machine, 422/401/403/404/405 shapes, CORS/body-size, outbox events byte for byte); real Razorpay test-mode run; D-01 answer.

### Deployment and rollback

* Overlay `rust-services/billing-svc/deploy/docker-compose.rust.yml` (image `${REGISTRY_PREFIX:-task-board}/billing-svc-rust:${IMAGE_TAG:-dev}`; copy `docker-compose.rust.d/billing-svc.yml`). Not in the default Rust set.
* Env names: `BILLING_INTERNAL_TOKEN`, `AUTH_INTERNAL_TOKEN`, `AUTHZ_REDIS_URL`/`REDIS_URL`, `WEB_ORIGIN`, `DONATIONS_ENABLED`, `DONATION_MAX_PER_HOUR`, `DONATION_OPEN_MINUTES`, `DONATION_MAX_USD`, Razorpay settings (names only reported by `/readyz`).
* Rollback = the Python service and its migrations (shared schema, same advisory-lock key `billing-svc:migrations`).
* Order-creation lock key space interlocks with running Python replicas, so a mixed fleet is safe on that point; the Python per-route slowapi limiter does not exist for billing (no limiter).

### Open shared-crate requests and blockers

(From the merged `billing-svc/REQUESTS.md`, 2026-11-25.)

1. `bliss-db`: session-scoped advisory lock on a dedicated connection not part of a `Tx` (a native "dedicated lock connection" would match legacy 1:1; no change required, workaround in place).
2. `bliss-outbox-worker`/`bliss-outbox`: `OutboxTx::insert`/`claim` bind `serde_json::Value`/decode jsonb, needing sqlx's `json` feature which the workspace builds without; billing's own insert casts text to jsonb, but the shared worker's `claim` depends on it — confirm the sqlx feature set compiles `bliss-outbox` (workspace now compiles, so presumably resolved; not documented).
3. NEW crates: none (chrono-free).
4. Questions: D-01; `PrivilegedRolePolicy` (non-superuser staging role vs named development override); keep additive HTTP RED metrics (`bliss_http_metrics::instrument`); scheduling of `run-renewals`/`run-reconciliation` (none added).
5. Dependencies (lock edit done in the tree): path crates `bliss-auth bliss-authz bliss-config bliss-db(system-scope) bliss-error(axum) bliss-http-metrics bliss-internal-auth bliss-kafka bliss-observability bliss-outbox-worker bliss-redis`; external `axum 0.8, form_urlencoded 1, hmac, metrics, metrics-exporter-prometheus 0.16, reqwest, serde, serde_json, sha2, sqlx, thiserror, tokio(signal), tracing, tracing-subscriber 0.3, uuid 1`.

### Known risks

* Money paths (settlement, FX rounding, webhook replay) have no differential test; Decimal vs i128 edge cases unreviewed.
* D-01: tenant isolation is application-level only, as legacy.
* Staging stack refuses to start with the bootstrap superuser role.
* AEIV donation design reworked after this port; routes may need re-alignment.

#### Audit findings (2026-11-24)

10 findings (F-billing-01..10). **Closed 1:** F-billing-08 (stale "not a workspace member" text). **Already in Known risks (by ID):** F-billing-01 (no RLS, D-01), F-billing-02 (superuser refusal vs the staging compose, which still defaults to the bootstrap user `billing_staging`), F-billing-04 (13/13 real-PG tests exist since; still no HTTP-level, webhook-HMAC or differential test). **Open or Unknown, not in Known risks:**

* **F-billing-03 Medium, ops. Open.** The prod compose billing healthcheck is a `python -I -S -c` socket probe and `scripts/run-billing-reconciliation.sh` runs `python -m app.jobs.run_reconciliation` (and still says billing is not in the prod compose); the Rust image has no Python (`/app/billing-svc healthcheck`, `billing-svc run-reconciliation`). Renewals and reconciliation have no production scheduler in either implementation.
* **F-billing-05 Low. Unknown.** The order lock moved from a session lock on a dedicated connection to a transaction lock on a long-lived `Tx` (`store/mod.rs`), idle in transaction across the Razorpay call (10 s, up to two calls); an `idle_in_transaction_session_timeout` on the role was not checked. Same key space as Python, so replicas interlock.
* **F-billing-06 Low. Open.** `Dec` is an i128 coefficient, not Python's 28-digit context; results differ only above 28 significant digits (`dec.rs`).
* **F-billing-07 Low. Open (preserved).** No JWT `aud`, unauthenticated `/metrics`, no webhook event-id replay record (idempotent only by purchase/donation state), service-wide `/internal/*` token with `org_id` from the URL, no rate limiting.
* **F-billing-09 Low. Open.** Outbox publish is sequential with no `traceparent`; a NULL `kafka_key` would publish with an empty key (theoretical: billing always sets one).
* **F-billing-10 Info. Unknown.** Outside production sqlx `require` does not verify certificates (production demands `verify-full`).

Unverified audit note: `GET /purchases/quote` is 405 in Rust where Starlette falls through to `GET /purchases/{id}`.

---

## doc-converter

Python (stdlib `http.server`, 580 production lines) to Rust. The Office Document Sandbox: the only place that opens DOC/DOCX/XLS/XLSX/PPT/PPTX. Shells out to LibreOffice headless (`soffice`, pinned import filter, hardened per-job profile, `prlimit`, process-group kill) and returns a PDF, a JSON of sheet cell text, or a closed error code. No database, Kafka, Redis, JWT, outbox, consumers or jobs. Callers: messaging-svc (Go legacy; attachment previews) and auth-svc (bulk-invite spreadsheets), over the internal-only `converter` network. Rust: `rust-services/doc-converter/` (one binary, 1.4 MB, hyper 1.x + tokio, 9 direct dependencies).

### Status & evidence class

* **Parity-validated in an isolated environment (2026-11-17, build host, throwaway containers on an `internal: true` network; production not contacted); per-service gate OPEN** (Security and Performance partial). Completion state reached: implemented, unit tested, integration tested, parity validated. Not reached: shadow validated, deployed, production verified (as of that report).
* **Conflict, kept as labelled:** the 2026-11-26 status page states that the Rust image runs in production as `task-board/doc-converter-rust:3d28c0ce` (`docker ps`, 2026-11-26; default Rust set in `Makefile` — confirmed in `RUST_DEFAULT_SERVICES` on 2026-12-04) and that **no service is parity validated** per the 2026-11-25 remediation report. The parity evidence was produced against the pre-remediation source; the later source changes were not re-diffed. Treat parity as "evidenced for the 2026-11-17 build", deployment as "configured and (per 2026-11-26 `docker ps`) running", production verification as **Unknown**.
* Evidence files: `docs/migration/rust/evidence/doc-converter/` (golden vs production image, live Rust on legacy LibreOffice, control run, security check, benchmarks, `bench-run{1,2}.json`, `security-check.txt`).

### What is implemented

Surface (3 handled routes + fall-through): `POST /convert?kind=<doc|docx|xls|xlsx|ppt|pptx>`, `GET /healthz`, `GET /metrics`; any other method gets `http.server`'s 501 page. Port 9000, network `converter`, same sandbox flags, env-var names/defaults (`CONVERT_*`, `PORT`), closed error-code set, headers, log line format and Prometheus metric names/format as the Python service. `doc-converter healthcheck` replaces the Python `urllib` healthcheck (image has no Python). Image: Debian trixie + the same three LibreOffice `*-nogui` packages and font set; uid 10001, read-only rootfs, all capabilities dropped, no `env_file`, no CA mount.

| Python (`app/`) | Rust (`src/`) | Notes |
|---|---|---|
| `server.py` | `server.rs`, `main.rs` | hand dispatch (method then path); 60 s read timeouts; job runs in its own task so cleanup survives client disconnects; graceful drain (<= 8 s) on SIGTERM |
| `convert.py` | `convert.rs` | `prlimit ... -- soffice ...` argv identical; env scrubbed to `PATH/HOME/LANG`; own process group killed on timeout and afterwards |
| `config.py` | `config.rs` | invalid values fail at startup naming the variable |
| `spec.py` | `spec.rs` | six kinds, magic bytes, pinned import filters, `CSV_FILTER` |
| `validate.py` | `validate.rs` | magic check; zip-bomb pre-check from the central directory (entries, total size, ratio, encrypted flag) |
| `sheets.py` | `sheets.rs` + `pycsv.rs` | `pycsv.rs` ports CPython's `csv` reader state machine and QUOTE_MINIMAL writer; byte-identical to `json.dumps(ensure_ascii=False)` |
| `errors.py` | `errors.rs` | |
| `metrics.py` | `metrics.rs` | hand-rolled text format; `repr(float)` in `pyquirks.rs` |
| — | `pyquirks.rs` | `int()`, `repr(float)`, `urlparse().path`, `parse_qs`, `json.dumps` escaping, tested against vectors from the real interpreter |

Shared crates: **none, deliberately** (the `bliss-*` crates target services with DB/Kafka/JWT/outbox; log line and metrics text are exact hand-rolled contracts). Dependencies: `hyper`, `hyper-util`, `http-body-util`, `bytes`, `tokio`, `nix`, `zip` (9.6.1), `form_urlencoded`, `uuid`. No database/Kafka/Redis/auth (internal network only). 62 parity scenarios (`tests/parity/scenarios/`): routing (trailing slash, query, `;params`, HEAD/PUT/DELETE), kind selection, request framing, magic-byte confusion for all six kinds, six happy paths, truncated/garbage/zip-bomb/encrypted inputs, macro ODT as DOCX, linked/`INCLUDETEXT` DOCX, formula XLSX, output cap, timeout, `busy` (503) on a one-slot instance, `/metrics`.

### Deliberate and unavoidable differences from legacy

| # | Difference | Detail |
|---|---|---|
| 1 | Malformed `Content-Length` (`abc`, `-5`, `+12`) | hyper rejects framing errors with **400** before routing; Python answered 415 (or accepted `+12` as 12 and ran a job, 422). Pinned in scenarios 032, 035, 991. No well-formed caller (httpx, Go `net/http`) can trigger it; `+12` no longer counts as `docx/unconvertible` in metrics |
| 2 | Error responses carry `Connection: close` (Python closed silently); `Server` banner differs | reason phrases not compared |
| 3 | A client that resets mid-upload is accounted `unconvertible` | Python: `internal` for reset, `unconvertible` for early EOF; unobservable |
| 4 | `int()` accepts ASCII digits only | CPython accepts non-ASCII decimal digits; cannot arrive over HTTP |
| 5 | Zip pre-check uses the `zip` crate, not CPython `zipfile` | both read the central directory; tolerance for malformed archives may differ at the edges; LibreOffice remains final authority |
| 6 | Shutdown drains in-flight conversions (<= 8 s); workspace dirs 0700 throughout | Python's intermediate dir was 0755 |
| 7 | HTTP stack is hyper directly, not axum (ADR default) | one hand-dispatched handler, exact framing/timeout control; recorded for the ADR owner |
| 8 | Two additive log events `spawn_failed`, `wait_failed` (OS error text) | Python swallowed into an unexplained `internal` |
| 9 | Compose healthcheck must change (Python one calls `python`) | overlay provided |

Pinned parity relaxations (each justified in `tests/parity/rules/*.json`): `Server`/`Date`/`Connection` headers; `X-Preview-Duration-Ms` (must exist, integer); three PDF trailer fields stamped with export time (`/CreationDate`, `/ID`, `/DocChecksum`); metrics timing values and uptime; the status differences above. Everything else exact.

### Not implemented / 501 paths and why

* Any method other than the three routes answers the `http.server` 501 page (legacy parity, not a gap).
* Not ported 1:1: `tests/test_inimage.py` (canary tests with positive controls: macro/link/formula must not fire, and fire under a permissive profile), `tests/e2e/` (Node/JWKS harness), `tests/measure.py`. Mitigation: profile template is the same single file copied into the image, pinned byte-identical by a unit test; scenarios 066-068 show identical outputs for macro/link/formula documents.

### Owner decisions outstanding

* Service owner: **sheet order is a heuristic, inherited unchanged** — workbook order is recovered from the order LibreOffice wrote the per-sheet CSVs (mtime, then inode, which only increases on tmpfs); production `/tmp` is tmpfs and real-LibreOffice parity matched, but two sheets written within one timestamp tick on a non-tmpfs filesystem could come out in the wrong order. Not changed (would silently change behaviour); flagged.
* ADR owner: hyper vs axum (difference 7).
* No D-/R- IDs are attached. Legacy deletion is a final activity and has not been proposed.

### Verification run (2026-11-17 unless stated)

| Suite | Result |
|---|---|
| `cargo test -p doc-converter --lib` | **45 pass** (109 across workspace incl. tools); differential tests against **1,100+ vectors computed by CPython 3.13.14 in the legacy image**: 322 `repr(float)`, 443+8 CSV pack cases, 7 whole artifacts, `int()`/`urlparse`/`parse_qs`/`json.dumps` |
| `tests/http_integration.rs` | **10 pass** (real server + real job pipeline + stand-in for LibreOffice: contract, busy, output cap, timeout + group kill, aborted upload, shutdown drain, workspace wiped before reply) |
| Original Python suite `services/doc-converter/tests/test_server.py` run against the Rust containers | **15/15** on legacy-LibreOffice image and production-style image |
| `tests/security_check.sh` (port of legacy container checks + positive control) | **18/18** |
| Parity: control (Python vs second Python) | 62/62 (harness noise floor) |
| Parity: live (Rust on exact legacy LibreOffice 25.2.3-2+deb13u8 vs Python) | **62/62**: 59 identical + 3 pinned accepted differences |
| Parity: golden (production-style Rust image, LibreOffice 25.2.3-2+deb13u9, vs committed Python goldens captured from `task-board/doc-converter:63ecf26b`) | **62/62**: 59 identical + 3 pinned |

The first parity run (before fixes) reported 45 failures, so the harness detects divergence. Test hygiene: a 90-run concurrent stress loop found three test-only defects (Linux `ETXTBSY` race at three sites; a stand-in writing two sheets in one timestamp tick), fixed; 0 failures in 90 full-package runs under 3-way concurrency.

Gates run locally: `cargo fmt --check` clean; `clippy --workspace --all-targets -D warnings` clean; `cargo test --workspace` 109 pass; `cargo deny check` ok; `cargo audit` clean (106 crates). The gates caught `zip` 4.6.1 with four RustSec advisories (one rated 9.1, in `extract()`, never called); upgraded to 9.6.1. Toolchain image `rust-services/docker/toolchain.Dockerfile` (rustc 1.100.0, clippy, rustfmt, cargo-deny 0.21.0, cargo-audit 0.23.0). `.github/workflows/rust-services.yml` written (actions pinned by the SHAs `ci.yml` uses), **not run on GitHub**.

Performance (`tests/parity/bench.sh`, same limits 2 CPU / 1280 MB, one implementation at a time, release-build load generator, 2 runs):

| | Python | Rust |
|---|---|---|
| `GET /healthz`, 32 connections | 1.56-1.64 k rps, p50 3.8-3.9 ms, p99 ~209 ms | 18.3-18.7 k rps, p50 1.0 ms, p99 ~34 ms |
| Overload (32 conns vs 2 slots, mostly `503 busy`) | 1.12-1.14 k rps, 15-22 connection errors | 12.2-12.4 k rps, 0 errors |
| docx / xlsx conversion, 2 conns | p50 2.03 s / 1.88-1.94 s | p50 1.88-1.97 s / 1.80-1.91 s |
| Memory, idle | 19-20 MiB | 1-2 MiB |
| Memory, peak under conversion load (cgroup) | 348-357 MiB | 304-319 MiB |

Conversion latency is statistically the same (LibreOffice dominates). **Not measured:** the legacy README's large-file table (200-page DOCX, 50 MB XLSX, 96 MB XLS); a `--large` corpus is wired up (`gen_parity_assets.py --large`, `run-parity.sh --scenarios-dir scenarios-large`) but was deliberately not run on the production-host build machine (1.4 GB available memory then); the 65k x 250 workbook (394 MB in the legacy table) was never generated (>4 GB to build). `docker stats` "after" figures were noisy and are not claimed.

Gate table (2026-11-17): Source analysis PASS; Architecture PASS; Build PASS; Unit PASS (45); Integration PASS (10 + real-LibreOffice parity); HTTP contracts PASS (3 pinned differences, 62 scenarios, 15 original tests); Event/Redis/Database N/A; **Security PARTIAL** (sandbox 18/18, deny/audit clean, hostile corpus pass; canary tests and zip fuzzing not done); Observability PASS for log/metrics formats (dashboards/Prometheus not checked, audit BW-06); **Performance PARTIAL**; Deployment PASS (image + overlay, never deployed at that date); Rollback PASS (documented, not exercised); Documentation PASS. **Gate: OPEN.**

### Deployment and rollback

Cutover is a one-service image swap with no state to migrate; both implementations claim the single `doc-converter` service name, so only one runs at a time. Image `rust-services/doc-converter/Dockerfile`: multi-stage, pinned base digests, `cargo build --release --locked`, uid 10001, `HEALTHCHECK`; production-style image 762 MB (legacy 816 MB); `RUNTIME_BASE` build-arg exists only for the parity experiment on legacy LibreOffice. Overlay `rust-services/doc-converter/deploy/docker-compose.rust.yml` (also `docker-compose.rust.d/doc-converter.yml`): changes only the doc-converter service; healthcheck `/app/doc-converter healthcheck` (10 s interval, 5 s timeout, 10 retries, 5 s start period).

```bash
# [WRITE] forward (overlay changes only the doc-converter service)
docker compose -f docker-compose.prod.yml -f rust-services/doc-converter/deploy/docker-compose.rust.yml up -d --build doc-converter
# [WRITE] rollback = the same without the overlay; the Python image is never removed
docker compose -f docker-compose.prod.yml up -d doc-converter
```

Retain `task-board/doc-converter:<tag>` until the rollback window ends. In practice use `make prod-deploy` / `make prod-fallback` (see cross-cutting facts); on the 2026-11-26 status the production container was `doc-converter-rust:3d28c0ce`.

### Open shared-crate requests and blockers

None (no shared crates; no Kafka, so the shared `bliss-kafka` change does not affect doc-converter). CI workflow unexecuted.

### Known risks

Behavioural gap audit (read-only, 2026-11-23; found no gap needing a code change today, verification items only):

1. **Zip parser acceptance (medium, unproven).** Legacy `zipfile.ZipFile(path)` (any `BadZipFile` => `unconvertible`, then declared sizes) vs Rust `zip` 9 (`ZipArchive::new`, `by_index_raw`) may disagree on leading garbage/self-extracting stubs, duplicate entry names, EOCD comments, zip64 records, entries with data descriptors, entry-count mismatch. Python-accepts/`zip`-rejects turns a convertible document into `unconvertible`; the reverse admits a file legacy rejected (LibreOffice then runs under the same cgroup/rlimit sandbox). Parity corpus covers truncated, garbage, bomb (ratio, entry count) and encrypted inputs, not these. Suggested: a differential corpus (a few dozen archives from `zipfile`, `zip -A`, zip64, appended data) comparing accept/reject.
2. Ratio check arithmetic (low): Python float `file_size / compress_size > ratio` vs Rust integer `size > ratio * packed`; differs only above 2^53, unreachable under the 1 GiB uncompressed cap.
3. Sheet display names from non-UTF-8 file names (low): Python surrogateescape makes `json.dumps(...).encode("utf-8")` raise (`internal`, 500); Rust `to_string_lossy` gives replacement char, 200. LibreOffice writes UTF-8 names.
4. Thread model (info): legacy thread-per-connection + 60 s socket timeout + bounded semaphore; Rust async + 60 s read timeouts + slot counter; `busy` test passes on a one-slot instance; no old-vs-new run under a burst of slow uploads.
5. Not covered by evidence: full-size LibreOffice run on the real Rust image with the hardened compose overlay (live run used the legacy LibreOffice layer); shadow traffic from messaging-svc and auth-svc callers.

Other risks: large-file performance not re-measured; canary tests and zip fuzzing missing; host observation (not caused by this work): the build host reported 28 GB RAM at session start and 7.4 GB later — heavy jobs belong on a CI runner, not the production machine.

Sticky-relay gap audit items B1-B7 (same read-only audit, 2026-11-23) are recorded in the sticky-relay section.

#### Audit findings (2026-11-24)

5 findings (F-DC-01..05). **Closed 1:** F-DC-01 (the `PARITY_VALIDATED` label was stale; downgraded 2026-11-25, status Implemented / unverified, the 2026-11-17 evidence carries no revision hash). **Open 4**, three already in Known risks: F-DC-02 Medium (zip-pre-check parser swap not differential-tested; every non-IO `ZipError` maps to `unconvertible` 422 where Python lets non-`BadZipFile` errors end as 500; `src/validate.rs` vs `app/validate.py`) = item 1 there; F-DC-03 Low (in-image canary tests with positive controls not ported) and F-DC-05 Low (large-file table never re-measured) = "Other risks". Not in Known risks:

* **F-DC-04 Low. Open.** Sheet order is a heuristic (mtime, inode, name) inherited unchanged (`src/convert.rs` `sheet_files` vs `app/convert.py` `_sheet_files`); wrong order is possible on a non-tmpfs filesystem.

---

## email-worker

Python to Rust. Legacy `services/email-worker` is a pure Kafka consumer: no HTTP server, no port, no `/metrics`; one process, two consumers (`app/__main__.py`), one database (`emaildb`: `email_consumed`, `mail_transport`, `schema_migrations`), calls to auth-svc, messaging-svc and integrations-svc internal APIs (each with its own `X-Internal-Token`), Redis (presence read only), SMTP. Rust: `rust-services/email-worker/` (~8,000 lines, 24 `src` files, 2026-12-04).

### Status & evidence class

* **Implemented / unverified.** Source written 2026-11; SMTP transport (`lettre_transport.rs`, feature `smtp-lettre`, default) **implemented 2026-11-25**: lettre 0.11.24, compiled, clippy-clean, 8 loopback SMTP tests. Not exercised: real STARTTLS/implicit-TLS handshakes, AUTH over TLS, the 20 s timeout, Mailpit, Jinja template goldens. No test of the consume loop on a real broker (rebalance, seek-back, reaper races). No differential run against the Python worker. `tests/postgres.rs` (ignored) never run (**Unknown**).
* Configured as a Rust-default service (`RUST_DEFAULT_SERVICES`, 2026-12-04) and, per the 2026-11-26 status page, running in production as `task-board/email-worker-rust:3d28c0ce`; not parity validated; production behaviour beyond health checks **Unknown**.

### What is implemented

| Legacy | Role | Rust | Status |
|---|---|---|---|
| `app/__main__.py` | two consumers, single signal handler, heartbeat reset | `runtime.rs`, `main.rs`, `stop.rs` | written |
| `app/config.py` | env settings, prod fail-closed validator | `config.rs` | written (aliases, defaults, prod fail-closed messages `config.py:187-214`) |
| `app/worker.py` `EmailWorker` | `auth.events`: invite, reset, verify, support, org-delete x3, billing notice; claim/fetch-secret/send/mark-sent; poison DLQ | `worker.rs` | written |
| `app/relay_consumer.py` `RelayConsumer` | `messaging.events.v1` + `task.events.v1`: message.created (presence-gated), task.assigned, mail.outbound; reaper; transport decision; attachments | `relay.rs` | written |
| `app/mailer.py` | aiosmtplib send, 5 attempts, 5xx permanent, header/filename sanitising, address validation | `mail.rs` (+ `logsafe.rs`) | decision logic written; wire = `MailTransport` trait |
| aiosmtplib / `email.message` | SMTP + MIME | `lettre_transport.rs` | implemented 2026-11-25 |
| `app/templates.py`, `templates_billing.py` | Jinja2 mail bodies | `templates.rs`, `templates_billing.rs` | written; byte-equality with Jinja reasoned, not diffed |
| `templates_invite.py`, `templates_relay.py`, `templates_user_mail.py`, `templates_env.py` | dead duplicates (imported by nothing) | not ported | n/a |
| `app/provider_mail.py` | integrations-svc `/internal/mail/send`, non-idempotent retry, breaker, 409 handling | `clients.rs` `HttpProviderMail`, `resilience.rs` | written |
| `app/attachments.py` | budget + streamed fetch from messaging-svc | `attachments.rs`, `clients.rs` `HttpAttachments` | written |
| `app/presence.py` | Redis `presence:u:<id>` ZCOUNT, 70 s staleness, fail-open | `presence.rs` | ZRANGEBYSCORE emulation |
| `app/internal_ids.py` | UUID path-segment validation | `clients.rs` `uuid_path_segment` | written |
| `app/log_safety.py` | recipient hash, address redaction | `logsafe.rs` | written |
| `app/healthcheck.py` | file heartbeats, `HEALTHCHECK` | `health.rs`, `main.rs healthcheck` | written |
| `app/migrations.py` + `migrations/0001..0005` | locked ledger runner (`taskboard:email-worker:migrations`) | `runtime.rs` -> `bliss_db::migrate::run_with_lock_key`; SQL not copied (Dockerfile copies the legacy directory) | written |
| tracing, `kafka_security`, `kafka_stuck_metrics`, `resilience` | OTel, Kafka TLS/SASL, gauges, retry/breaker | not ported (OTel) / `bliss-kafka` `SecurityConfig` / `bliss-kafka::stuck` / `resilience.rs` | see differences |
| 28 legacy test files | behaviour specs | inline unit tests + `src/testkit.rs` fakes + `tests/postgres.rs` (ignored) | written |

Consumers (contract copied from legacy):

| | Invite worker | Relay |
|---|---|---|
| Topics | `auth.events` | `messaging.events.v1`, `task.events.v1` |
| Group | `email-worker` | `email-worker-relay` |
| `auto.offset.reset` | earliest | latest |
| Commit | manual, after the whole batch; seek-back to batch start on any transient failure, 2 s backoff | same; partitions of a batch concurrently (`RELAY_MAX_CONCURRENCY`, 16), one partition strictly in order |
| Dedup | `email_consumed (event_id, recipient_id)` claim BEFORE send; 3-state claim (claimed/duplicate/error) | same table, owner `relay`; a pending row is left for the reaper |
| DLQ | `email-worker-dlq`, after 3 consecutive failures per event id (1 for a permanent SMTP 5xx) | same topic; allow-listed envelope |
| Heartbeat file | `invite.heartbeat` | `relay.heartbeat` |
| Stuck-consumer gauges | added (`kafka_consumer_*`, service `email-worker`) | added |

Outbound producer: only the DLQ (Murmur2 partitioner in `dlq.rs`). No Redis writes. SMTP: envelope sender = `SMTP_FROM` always; one envelope recipient per copy. aiosmtplib specifics kept: implicit TLS on 465, STARTTLS required on 587 or `SMTP_STARTTLS`, otherwise opportunistic, AUTH only with a username, 20 s timeout, explicit envelope sender/recipient, per-recipient 5xx classification.

Behaviour reproduced (each intended to match the cited legacy):

* Claim key `inviteId or userId or ownerUserId or recipientUserId`, else event id (`worker.py:243-251`); claim uses the slim event, each handler's mark-sent key comes from the fetched payload.
* Secrets: `outboxId` -> `GET /internal/outbox-events/{id}`; 404 = permanent (mark handled); other = transient (`worker.py:274-289`, `313-333`). No decryption in email-worker (the secret is fetched in clear from auth-svc).
* Permanent SMTP rejection -> dead-letter on first failure (`max_failures=1`); notices record `attempts`, address-scrubbed `last_error` (200 chars) and `state='failed'` (`worker.py:584-641`, migration 0005); `failed` rows are re-claimable.
* Relay: self-send guard before claim; presence gate for `message.created` only, grace window from `occurredAt` (`min(threshold, threshold-age)`, >= 0), second presence check, shutdown mid-wait releases the claim and returns false; recipient must be verified, active, same `orgId`; sender reply-to only if verified + same org; circuit-open auth-svc -> skip a chat notice, retry a task; `mail.outbound`: no presence, no lookup, `(eventId, mailId)` key, attachments budget + named skipped files, provider-mailbox transport decided by `providerCopy`, recorded first-wins with `covered_envelopes`, local-member copy still relayed, 409 never relayed over SMTP, bounded retries (cap 3 for 409, max(3, 30) otherwise).
* Every failure path after a claim settles the claim (`retry_or_dlq`): release on retry, terminal `sent` after the DLQ.
* Reaper: every 30 s, `pending AND owner='relay'` older than `max(OFFLINE_THRESHOLD_SECONDS, 180)` s and not in-flight in this process -> DELETE (never flips to sent).

Files: `Cargo.toml`, `Dockerfile`, `Dockerfile.dockerignore`, `deploy/docker-compose.rust.yml`, `tests/{postgres.rs,run-postgres-tests.sh}`, `src/{lib main runtime config ports worker relay mail lettre_transport templates templates_billing clients attachments presence dlq health kafka_loop logsafe pyval resilience stop metrics pg_store testkit}.rs`.

### Deliberate and unavoidable differences from legacy

* **SMTP**: lettre reference adapter behind the `MailTransport` trait; without the `smtp-lettre` feature the binary REFUSES to start (`mail::build_transport`) rather than drop mail. **Intentional security deviation:** configured SMTP credentials force STARTTLS (legacy would send them in cleartext to a server that did not offer it).
* **Logging**: `tracing` JSON instead of structlog; event names and redaction (address -> hash/`<email>`) kept. OpenTelemetry (spans, Kafka `traceparent`) not ported.
* **Kafka security** uses `bliss-kafka` `SecurityConfig` (Go `kafkaauth` contract): same variables/accepted values as Python `kafka_security`; error TEXT differs (`kafkaauth: ...` vs `KAFKA_SECURITY_PROTOCOL='X'; want ...`). Clients are rdkafka (ADR deviation D-10 applies; per the 2026-11-26 note the item is resolved).
* **Batching**: `recv_batch(100, 250 ms)` instead of aiokafka `getmany`; a lone message may wait up to 250 ms.
* **DLQ**: serde compact JSON (no `", "` separators, UTF-8 not `\u` escapes); message key = event id (legacy: none); no `traceparent` header.
* **Time**: parsing/formatting through PostgreSQL (`::timestamptz`, `to_char`); a timestamp without an offset is UTC; an unparseable one yields the legacy fallback (raw string / "" / 0 wait); a DB failure while formatting is a transient event failure.
* **Presence**: `ZRANGEBYSCORE` emptiness instead of `ZCOUNT`; 2 s Redis timeouts (redis-py: none).
* **HTTP timeouts**: reqwest per-request totals (httpx: per phase); attachments use per-read timeouts.
* **Pools**: one `bliss-db` pool of `4 + max(4, relay_max_concurrency // 2)` for both consumers (legacy two pools); 30 s `statement_timeout` (legacy none); privileged-role refusal outside `TB_ENV=development`.
* **Migrations** run once at startup before both consumers (legacy: from the relay consumer only).
* `RELAY_MAX_CONCURRENCY` < 1 clamped to 1 (legacy `Semaphore(0)` would deadlock).
* Python `str()` of non-string event fields approximated for containers (JSON text instead of repr).
* Health: PID-1 check is "argv[0] is `email-worker`" (legacy matched `-m app`).
* Metrics: no listener by default (parity); stuck gauges recorded always, served only if `METRICS_PORT` is set (legacy has no `/metrics`; `infra/observability/prometheus.yml` says "NOT SCRAPED").

Legacy observations kept as-is (flagged for the owner):

* Invite-worker DLQ is a deny-list (5 secret fields): invitee/user `email` and the unredacted error text reach Kafka (legacy tests assert the `email` survives).
* A non-UUID `eventId` wedges the partition (claim error retried forever, uncounted).
* DLQ publish failure is swallowed and the offset still advances (event lost; the `email-worker-dlq` alert cannot fire).
* `mark_sent` failure after a successful send is logged only (a redelivery can send twice: the documented unavoidable window).

### Not implemented / 501 paths and why

No HTTP surface. Blocked on D-02 (below): `org_id` column/RLS/`FORCE RLS`/tenant scope for `email_consumed` and `mail_transport`; retention/expiry of `mail_transport` (holds recipient addresses in `covered_envelopes`) and `email_consumed` (no pruning job exists in legacy, none added); org-deletion behaviour (no `org.deleted` consumer in legacy; billing/email keep rows); validating the event's org BEFORE the claim (D-02 recommendation; would change claim/retry semantics); `require_forced_rls` deliberately NOT called (no policy to require). Not written: differential harness (Kafka + Mailpit + fake auth/messaging/integrations, comparing sent messages and `email_consumed` rows); Jinja goldens.

### Owner decisions outstanding

* **D-02 (OPEN; D-02a email part):** implemented exactly as legacy behind `ports::EmailStore` / `pg_store::PgStore`: five migrations unchanged (no RLS policy, no org column, no schema change, no backfill); every statement is a global coordination-key query ported from `worker.py`/`relay_consumer.py` (claim, mark_sent, notice status, relay claim/is_sent/mark_sent/release/touch, reaper select+delete, transport read/record). `bliss-db` has no unscoped transaction, so each statement runs in `begin_system(SystemPurpose::CrossOrgWorker)`, which on these tables sets a GUC no policy reads. Tenant separation remains the application checks `event.orgId == recipient.orgId` (and sender's), verified/active recipient, in `relay.rs::send_for_event` (legacy `relay_consumer.py:1281,1318`); the claim precedes the org check, as legacy. Replacing `PgStore` is the only code change an option-B answer implies. Needs answers to D-02 questions 8-12.
* DLQ content: apply the relay's allow-list to the invite worker too (behaviour change)? Non-UUID event ids: skip/DLQ after N (behaviour change)? Metrics scrape job and compose port exposure when the Rust worker replaces legacy?
* `docs/operations/OWNER_GOVERNANCE.md` was named in the original assignment and in `authorization.yml` but was absent from the working copy at the time (`email_consumed.state='failed'` semantics were taken from migration 0005 and `worker.py`); the file is part of the planned final layout (`docs/operations/OWNER_GOVERNANCE.md`).

### Verification run

* Inline unit tests with `src/testkit.rs` fakes (workspace gates 2026-11-25 green); lettre adapter: 8 in-process loopback SMTP tests (2026-11-25).
* Never run: `tests/run-postgres-tests.sh`, real-broker consume loop, template byte-equality, any differential.

### Deployment and rollback

* Overlay `rust-services/email-worker/deploy/docker-compose.rust.yml` (+ `docker-compose.rust.d/email-worker.yml`), image `.../email-worker-rust:${IMAGE_TAG:-dev}`; in `RUST_DEFAULT_SERVICES`. Dockerfile passes `smtp-lettre` explicitly.
* Env names cited: `SMTP_FROM`, `SMTP_STARTTLS`, `RELAY_MAX_CONCURRENCY`, `OFFLINE_THRESHOLD_SECONDS`, `METRICS_PORT` (opt-in `/metrics`), `TB_ENV`, per-peer `X-Internal-Token` values, sslmode (production requires `verify-full`, enforced).
* Rollback = Python worker image; same `emaildb` and group ids (`email-worker`, `email-worker-relay`). Before cutover confirm `email_user` is NOSUPERUSER NOBYPASSRLS (live attributes unknown).
* Python `sslmode`: legacy turned any non-`disable` sslmode into a verifying context (`require` behaved as verify-ca); sqlx `require` does not verify; production requires `verify-full`, so only non-prod differs.

### Open shared-crate requests and blockers

(From the merged `email-worker/REQUESTS.md`, 2026-11-25. Statuses: none confirmed applied except lettre.)

1. `bliss-redis`: add `zcount(key, min, max)` (presence gate `ZCOUNT presence:u:<id> <now-70s> +inf > 0`; currently emulated). Low priority. **Open.**
2. `bliss-redis`: a `RedisConfig` constructor for non-guard callers (`RedisConfig::with_timeouts(url, connect, response)`); email-worker builds the struct literal with 2 s timeouts (the 250 ms guard default would turn a slow Redis reply into a skipped email). **Open.**
3. `bliss-kafka`: `Producer::publish` without a key or a documented empty-key behaviour (DLQ uses event id as key; legacy none). **Open.**
4. `bliss-kafka` `Consumer`: a `commit` that reports asynchronous commit failures (with `CommitMode::Async` a failed commit looks like success; same limitation as sticky-svc/telemetry-svc). **Open.**
5. `bliss-db`: an explicit "no tenant" scope for non-tenant tables (D-02 "worker-only operational state"). **Open.**
6. `bliss-resilience` (new shared crate, optional): `retry_async` with the Python `idempotent=False` mode exists in `email-worker/src/resilience.rs` and not in `bliss-auth`'s copy. **Open, optional.**
7. **lettre: RESOLVED 2026-11-25** (owner approval Q-LETTRE): `lettre = { version = "0.11", optional = true, default-features = false, features = ["builder","smtp-transport","tokio1","tokio1-rustls","ring","rustls-native-certs"] }`; `smtp-lettre = ["dep:lettre"]` default. Lock delta +6 packages (async-trait, email-encoding, email_address, lettre 0.11.24, nom 8.0.0, quoted_printable).
8. Lock edit done; dependency list is in `rust-services/email-worker/Cargo.toml` (`bliss-db` with `system-scope`; `futures-util` with `alloc`). Deliberately not used: `chrono`/`time` (D-C1), `regex`, `async-trait`, `rand`.

### Known risks

* Partition wedge on non-UUID event ids; DLQ publish loss; possible double send in the `mark_sent` failure window (all legacy behaviours).
* DLQ envelope of the invite worker carries recipient emails.
* Privileged DB role refusal could prevent start after cutover.
* Template output unverified against Jinja; first real-TLS SMTP handshake untested.

#### Audit findings (2026-11-24)

11 findings (F-email-01..11). **Closed 3:** F-email-01 (`lettre` added; `smtp-lettre` is a default feature, Q-LETTRE approved 2026-11-25), F-email-02 (the `--all-features` build breakage disappears with it), F-email-04 (the Rust image runs in production with its `healthcheck` subcommand). **Already in Known risks (by ID):** F-email-03 (real STARTTLS/implicit-TLS handshakes never run; 8 loopback SMTP tests pass), F-email-05 (templates vs Jinja, goldens never generated), F-email-06 (b) non-UUID `eventId` wedges a partition (`pg_store.rs` binds `$1::text::uuid`) and (c) a failed DLQ publish still advances the offset (`worker.rs`), F-email-08 (privileged-role refusal); F-email-06 (a), the DLQ PII leak, was fixed by SEC-1 (`"schema": 2`). **Open or Unknown, not in Known risks:**

* **F-email-06 (d)/(e) Medium. Unknown (Q-LEGACY-FLAWS).** A hard-coded personal address is the support-request fallback recipient (`worker.rs:65`, legacy copy) and `dev-internal-token` defaults are refused only in production (`config.rs`).
* **F-email-07 Low. Open (accepted difference).** DLQ records are keyed by event id with Murmur2 (`dlq.rs`); legacy was keyless.
* **F-email-09 Low. Open.** Claim, reaper and DLQ logic is exercised only against fakes plus the PG runner and loopback SMTP; no real Kafka/Redis suite.
* **F-email-10 Low. Open.** Presence uses `ZRANGEBYSCORE` + emptiness instead of `ZCOUNT` (extra bytes only) with a 70 s window vs the gateway's 120 s.
* **F-email-11 Info. Open.** Migrations now run once at startup under the legacy lock key (safe for mixed replicas); no action planned.

---

## integrations-svc

Python to Rust. Legacy under test: `services/integrations-svc` at commit `63ecf26b` (image `task-board/integrations-svc:63ecf26b`, the production image at the time). Rust: `rust-services/integrations-svc/` (~7,200 lines, 25 `src` files, 2026-12-04).

### Status & evidence class

* **IMPLEMENTED_IN_PROGRESS** (kept deliberately: parity not fully demonstrated). **Differential parity against the real legacy image with MOCK providers only (2026-11-20)**: 16 scenarios, 215 steps: 210 identical, 26 differences accepted with written reasons (D-I1..D-I5), **0 unexpected**. Integration tests on real PostgreSQL 17 (FORCE RLS, non-BYPASSRLS role, real `bliss-crypto`). The 2026-11-23 re-audit and source-gap closure were source-only and the 40/33/215 evidence "predates this pass and was not rerun".
* **No real provider sandbox was ever used** (see below). Docker build of the real Dockerfile was not run in the evidence session.
* Configured as a Rust-default service (`RUST_DEFAULT_SERVICES`) and, per the 2026-11-26 status page, running as `task-board/integrations-svc-rust:3d28c0ce`; the source document's "nothing was deployed or switched" dates from 2026-11-20. Not parity validated per the 2026-11-25 remediation report. Evidence directory `docs/migration/rust/evidence/integrations-svc/differential/` (transcripts, `report.json`, `summary.txt`, service logs).

### What is implemented

Legacy scope: providers **`slack`** (token-paste: bot token + signing secret), **`gmail`** (OAuth2 code + PKCE), **`teams`** (Microsoft identity platform, OAuth2 code + PKCE); nothing else. **There is no inbound webhook receiver**: `routes/webhooks.py` was deleted with Hub Mentions (commit `7add122b`), `receives_webhooks` is False for every provider so `webhookUrl` is always `null`; WhatsApp was removed in `645535ed`. Webhook signature/timestamp/replay/duplicate handling therefore has no legacy contract to port and none was invented; tested instead: every `/ext/*/webhook*` path answers `404 {"detail":"Not Found"}` in both implementations, and the Rust registry rejects `whatsapp`.

HTTP: `GET/PUT/DELETE /api/v1/integrations/app-credentials[/{vendor}]`, `GET /api/v1/integrations`, `POST /api/v1/integrations/{provider}/connect/start`, `DELETE /api/v1/integrations/{id}`, `GET /ext/{provider}/oauth/callback` (public; state/PKCE/browser-session authenticated), `POST /internal/messages/send` (shared secret), `/healthz`, `/readyz`, `/metrics`. Background: OAuth refresh worker (60 s sweep), transactional-outbox publisher (`integration.events.v1`, key = recipient id), `org.deleted` consumer (`auth.events`, group `integrations-svc`), retention job.

| Workflow | File | Notes |
|---|---|---|
| OAuth start: state, PKCE S256, browser-session cookie, credential snapshot, 10 min TTL | `app.rs` (`connect_start_oauth`), `provider/oauth.rs` | enterprise-plan gate (`bliss-auth` `verify_bearer_with_claims`); `returnTo` is a mode, never a URL |
| OAuth callback: state/cookie/provider validation, single-use consume, expiry, code exchange, identity, token + identity storage, teammate-takeover refusal, cancellation, error redirects | `oauth_routes.rs`, `finish.rs` | system scope only for the state lookup; everything after in a tenant-scoped transaction for the state's org (stricter than legacy, which stayed in bypass-RLS) |
| Provider calls: token exchange/refresh/revoke/identity, Slack `auth.test`/`auth.revoke`/`chat.postMessage`, Gmail send + MIME, Graph chat send | `provider/{oauth,slack,gmail,microsoft,http}.rs` | retry/breaker semantics of `services/shared/resilience` (3 attempts, jitter, 5-failure/30 s breaker, non-idempotent calls retried only when provably unsent); 429/Retry-After and Gmail quota-403 classification |
| Token lifecycle: refresh worker, expiry window, claim-based concurrent-refresh protection, backoff, terminal vs transient failure, no resurrection after disconnect/reconnect | `refresh.rs` | claim = short committed transaction before the network call; result applied only if the ciphertext generation is unchanged; backoff `min(3600, 30*2^min(n,7))` |
| Connections: list, token-paste connect (Slack), disconnect with best-effort revocation and guarded purge | `app.rs` | |
| App credentials: list/put/delete with legacy validation order, server-env fallback (`source: "server"`), read-back | `creds.rs`, `app.rs`, `validate.rs` | pydantic-shaped 422s |
| Outbound send: claim/resolve idempotency (`message_send_attempts`), ambiguous-outcome handling, activity mirror, `integration.activity.created` outbox event | `internal.rs`, `outbound.rs`, `events.rs` | |
| Outbox publisher on `bliss-outbox` + `bliss-kafka` (Murmur2 partitioner, `workers.rs`); `org.deleted` consumer + purge; retention CLI `prune-event-tables [--dry-run]` | `workers.rs`, `maintenance.rs`, `main.rs` | no Kafka headers (legacy sends none while tracing is disabled) |
| Middleware: request id, security headers, body cap, CORS, rate limit (600/min global per key), JSON 404/405 | `middleware.rs`, `app.rs` | |
| Shared crate change | `crates/bliss-auth/src/authenticate.rs` | additive `verify_bearer_with_claims`; `verify_bearer` unchanged |

Closed in source 2026-11-23 (never compiled/executed at that date; workspace gates since 2026-11-25): `DATA_KEK_VERSION` / `DATA_DEK_CACHE_TTL_SECONDS` now read with pydantic semantics (unparsable fails startup; previously KEK version hard-coded 1, TTL 300 s) in `config.rs`/`main.rs`; `db.spawn_pool_gauges(15 s)` publishes `db_pool_checked_out/idle/max_capacity`; structlog JSON log layer (`src/structlog_layer.rs`, service-local); env-gated `traceparent` Kafka header (legacy adds it only when `OTEL_EXPORTER_OTLP_ENDPOINT` is set; `src/trace.rs`); trailing-slash 307 (`redirect_slashes`, `app.rs::method_or_not_found`); limiter skips requests matching no route (`MatchedPath`); refresh persist treats non-numeric string `expires_in` as an error (legacy `int()` raises); D-I1/D-I2/D-I7/D-I9 exact-legacy alternatives as compile-time switches, all `false` (`src/legacy_exact.rs`, `workers.rs::ORG_CONSUMER_LEGACY_OFFSET_RESET`). Prometheus HTTP metrics (source 2026-11-23): `bliss_http_metrics::instrument` outermost (401/429/413 counted) publishing `http_requests_total{handler,method,status}`, `http_request_duration_seconds`, `http_request_duration_highr_seconds`, `http_requests_inprogress`; `org.deleted` consumer publishes `kafka_consumer_oldest_inflight_event_age_seconds` / `kafka_consumer_last_commit_timestamp_seconds`; `bliss-authz` publishes `authz_check_total`; `http_request_size_bytes`/`http_response_size_bytes` not ported (no alert reads them). Series-level parity not run.

Files: `Cargo.toml`, `src/{lib main config app creds events finish internal maintenance middleware oauth_routes outbound pyjson refresh validate workers legacy_exact trace structlog_layer}.rs`, `src/provider/{mod http oauth slack gmail microsoft}.rs`, `tests/{common/mod,common/fake,oauth_flow,lifecycle,delivery,postgres}.rs`, `tests/run-postgres-tests.sh`, `tests/differential/{run-differential.sh,driver.py,fake_provider.py,compare.py,migrate.py}`.

### Deliberate and unavoidable differences from legacy

Differential-accepted differences are recorded as decision records D-I1..D-I10 in [OWNER_DECISIONS_REGISTER.md](OWNER_DECISIONS_REGISTER.md) (merged record of the former `decisions/D-I-integrations.md`); **none decided**. Known, code-level:

* Redis outage: authenticated calls keep working (guard fails open in development); Rust keeps `/healthz` 200, legacy answers 500 (D-I4).
* Log format: structlog-style JSON service-local layer; no OTel spans (D-I8); uvicorn access-log lines and Python tracebacks absent.
* Send idempotency key follows the Python behaviour (non-UUID ids -> 500); non-object provider `error` bodies treated as unknown-outcome; `webhookUrl` always null; `webhook_token` still generated and stored (legacy quirks kept).
* `/docs`, `/redoc`, `/openapi.json` outside production (legacy serves them) answer 404 here.
* The legacy uvicorn runs `--proxy-headers --forwarded-allow-ips <private ranges>`; Rust reads `X-Forwarded-For` itself with the legacy hop rule and uses `http` in redirect `Location`s (no `X-Forwarded-Proto` rewriting); only the trailing-slash 307 URL is affected.
* Callback after the state lookup runs tenant-scoped (stricter than legacy bypass-RLS).
* Rate limit: only the 600/min global per-key limit exists in both; slowapi bucket compatibility (D-06) and per-route limits not reproduced.
* Per-key ordering: partitioner now Murmur2 (earlier FNV-1a mismatch resolved in tree); the differential's two keys coincided at 3 partitions so it never exercised this.

### Not implemented / 501 paths and why

* KMS KEK provider: Rust refuses `DATA_KEK_PROVIDER=kms` (D-I6, D-03).
* OpenTelemetry spans/`traceparent` (D-I8); `http_request_size_bytes`/`http_response_size_bytes`; `/docs` etc.
* No inbound webhooks (no legacy contract).
* Multi-replica differential (two replicas of one implementation racing a refresh) not run; covered in-process (three workers, one database).
* TLS/SASL Kafka and `rediss://` not exercised (shared-crate gap).

### Owner decisions outstanding

D-I1..D-I10 (all open; exact-legacy switches are constants in `src/legacy_exact.rs` and `src/workers.rs::ORG_CONSUMER_LEGACY_OFFSET_RESET`, all `false`); D-I6/D-03 (KMS KEK) is the one that gates cutover if production uses `DATA_KEK_PROVIDER=kms`; D-06 (rate-limit buckets); D-I8 (OTel). Questions: serve `/docs`/`/redoc`/`/openapi.json` for a non-production-only feature (a faithful OpenAPI needs the models of `app_creds.py`, `oauth.py`, `internal.py`; sticky-svc `src/docs.rs` is a template)? Is the `X-Forwarded-Proto` scheme behaviour acceptable? Provider sandboxes needed from the owner: a Google OAuth client + test user, an Azure app registration + test tenant user, a Slack app with a bot token (test workspaces).

### Verification run

Executed 2026-11-20, local, isolated throwaway containers (this evidence predates the 2026-11-23 pass):

| Suite | Command | Result |
|---|---|---|
| Unit (config, OAuth URL/PKCE/cookie, retry/breaker, provider classification, MIME, outbox classify, CORS `Allow`, pyjson) | `tools/dev/cargo.sh test -p integrations-svc --lib` | **40 passed** |
| Real PostgreSQL 17, FORCE RLS, non-BYPASSRLS role, real `bliss-crypto`, in-process provider double | `integrations-svc/tests/run-postgres-tests.sh` | **33 passed** (`delivery` 11, `lifecycle` 12, `oauth_flow` 9, `postgres` cross-tenant isolation 1) |
| Live differential: legacy image vs Rust binary, same scenarios, real PostgreSQL + Redis + Kafka, TLS mock provider on the real provider hostnames, DB rows decrypted with the real legacy `Cryptor` | `integrations-svc/tests/differential/run-differential.sh` | 16 scenarios, 215 steps: 210 identical, 26 differences accepted (D-I1..D-I5), **0 unexpected**; Kafka `integration.events.v1` records (key, partition, headers, payload) identical; every decrypted DB table identical |
| Infra failures (`infra_phases`) | same script | Kafka outage: 3 sends return 200, service stays healthy/ready, outbox buffers, publishes exactly 3 distinct events after recovery (legacy identical). Redis outage: see D-I4. Graceful shutdown: SIGTERM with a slow send in flight — request completes `sent`, claim `sent`, exit 0 within 10 s (legacy identical) |

Coverage mapped: OAuth state mismatch/replay/expiry/cross-browser (unknown state, wrong/missing cookie, wrong provider, replay, expired state consumed, cancellation right/wrong browser, hostile `error=` text, desktop vs web return, `returnTo` URL never honoured); PKCE (provider double verifies S256; wrong challenge -> `?error=oauth_failed`, state consumed, nothing stored); expired/forged/reused code, wrong client secret, invalid provider token (userinfo 401), 5xx and 429 on the token endpoint (same redirect and side effects; code exchange never retried after the request left); credential rotation mid-consent (snapshot), teammate takeover refused, same-owner reconnect updates in place; concurrent refresh (three workers, one rotating connection, provider delays: exactly one provider call, stays `connected`; disconnect/reconnect during refresh never overwritten); token expiry (window, backoff 30 s * 2^n cap 1 h, 429/5xx/timeout transient, `invalid_grant` terminal, removed app credentials -> `error` with actionable message); credential encryption interoperability (every Rust-written row decrypted by the real Python `Cryptor` and equal, including blind-index bytes); cross-organisation denial (list/disconnect/send/app-credentials/purge, other org's admin, same user id under another org); provider timeout/rate limiting (read timeouts, 429 with/without Retry-After, Gmail quota-403, Graph 503/504 ambiguity, breaker after five failures); duplicate delivery/idempotency (replay returns the recorded outcome without a second provider call; eight racing requests -> one provider call; ambiguous outcomes stay claimed 409); Kafka (outbox ordering, per-key order on failure, only the refused row charged, dead-letter at 600, oversize quarantine, single drainer, outage buffering, `org.deleted` purge incl. noise and redelivery).

Mutation checks (four safety properties broken one at a time, each killed by a test; a spot check, not full mutation testing): browser-session binding disabled (`state_mismatch_unknown_state_and_browser_binding_are_rejected_without_consuming_the_state`); state not consumed (`state_is_single_use_and_expiry_is_enforced_after_consuming_it`); refresh persist unguarded (`a_disconnect_or_reconnect_during_a_refresh_is_never_overwritten`); send claim ignoring prior success (`a_message_is_sent_once_mirrored_and_announced_and_every_repeat_replays`).

Provider sandbox coverage: **none is real.** Every provider interaction (in-process double and TLS mock on real hostnames) is a mock implementing OAuth rules. Real-provider parity NOT demonstrated for Google consent/token/userinfo/revoke and Gmail send; Microsoft token/Graph `me`/chat send (incl. `common` tenant path, refresh-token rotation); Slack `auth.test`/`auth.revoke`/`chat.postMessage` payload shapes. 2026-11-23 re-audit (source read of `app/main.py`, `middleware.py`, `rate_limit.py`, `config.py`, `db.py`, `errors.py`, `events.py`, `org_consumer.py`, `outbox.py`/`outbox_drain.py`/`shared/outbox_dlq`, `refresh_worker.py`, `routes/integrations*.py`, `jobs/prune_event_tables.py`, shared `org_purge_tables`, `prune_events`, `kafka_lazy_producer`): routes, refresh phases A/B/C, outbox drain (advisory lock key, batch 100, oversize quarantine on the same transaction, one charged attempt, 600 attempts), `org.deleted` purge order and DEK-cache purge, retention targets found equivalent.

GitHub CI has never run (`.github/workflows/rust-services.yml`); nothing is CI_VALIDATED.

### Deployment and rollback

* Overlay `rust-services/integrations-svc/deploy/docker-compose.rust.yml` (+ `docker-compose.rust.d/integrations-svc.yml`); in `RUST_DEFAULT_SERVICES` and `RUST_DRAIN_SERVICES`. The Rust service runs the legacy migrations unchanged; the Python service and its schema are the rollback path.
* Prerequisites the source lists before any shadow/cutover step: real-provider sandbox runs, Docker image build + compose overlay check (not run in the evidence session; the differential used the debug binary in an equivalent runtime image), owner answers on D-I1..D-I10 (especially D-I6/D-03), a Prometheus-series decision.
* Env names: `DATA_KEK_PROVIDER`, `DATA_KEK_VERSION`, `DATA_DEK_CACHE_TTL_SECONDS`, `OTEL_EXPORTER_OTLP_ENDPOINT` (gates `traceparent`), `DATA_KMS_BACKEND`/`DATA_KMS_KEY_ID`/`VAULT_ADDR`/`VAULT_TOKEN` (only if KMS is ever implemented).
* Build hygiene: set `CARGO_INCREMENTAL=0` (see risks).

### Open shared-crate requests and blockers

(From the merged `integrations-svc/REQUESTS.md`, 2026-11-25.)

1. `bliss-kafka` partitioner (cross-service, high): spec and vectors in the sticky-svc request set; applies to `integration.events.v1`. **Resolved in tree** (`Partitioner::Murmur2` in `workers.rs`, 2026-12-04 check); the differential's two keys coincide at 3 partitions so no differential evidence for it.
2. `bliss-observability` tracing layer: service-local copy `src/structlog_layer.rs`; shared home requested (same as sticky-svc request 2). **Open.**
3. `bliss-crypto` KMS KEK provider (only if D-I6/D-03 says production uses `DATA_KEK_PROVIDER=kms`): `KmsKekProvider` = Vault Transit `wrap`/`unwrap` of the per-org DEK with legacy key-version semantics (`services/shared/crypto/crypto.py` `KMSKEKProvider`, `build_cryptor`), https only, token auth; needs Vault-dev-server tests. **Open, conditional.**
4. `bliss-http-metrics` size summaries: not ported (no alert reads them). **Open, low.**
5. New crates: OpenTelemetry (`opentelemetry`, `opentelemetry_sdk`, `opentelemetry-otlp`, `tracing-opentelemetry`) for D-I8; not locked.
6. Lock edit: package `integrations-svc` gained `bliss-observability`.

### Known risks

* Parity proven only against mocks; real Google/Microsoft/Slack payloads unverified.
* Evidence predates the 2026-11-23 source changes (not rerun).
* **Incident caused by the 2026-11-20 test work:** root disk reached 100% because `rust-services/target` had grown to 37 GB; production Kafka crashed with "No space left on device" and restarted; most consumers recovered, but production Python `integrations-svc-1` and `email-worker-1` kept logging broker name-resolution errors afterwards. 9 GB were freed by deleting only `target/debug/incremental`; production containers were not touched; the owner should verify those two consumers. Builds set `CARGO_INCREMENTAL=0`. (Later Kafka persistence hardening is covered in the operations documents.)
* Per-key ordering in a mixed Python/Rust fleet depended on the partitioner (resolved in tree).
* D-06: bucket incompatibility if Python and Rust replicas share traffic (drain-based rollout).

#### Audit findings (2026-11-24)

9 findings (F-IS-01..09). **Closed 2:** F-IS-06 (Info: Microsoft chat id `""`/`.`/`..` rejection is an intentional hardening), F-IS-08 (stale `REQUESTS.md` items). **Already in Known risks:** F-IS-02 High (parity against mock providers only; the differential was rerun 2026-11-27: 215 steps, 0 unexpected; real-provider parity is impossible without credentials). **Open or Unknown:**

* **F-IS-01 High. Open.** `DATA_KEK_PROVIDER` other than `dev` is refused at startup (`integrations-svc/src/config.rs:119`; `main.rs` hard-wires `DevKekProvider`; `DATA_KMS_*`/`VAULT_*` are not read). `VaultTransitKekProvider` already exists in `bliss-crypto` and is wired in auth-svc and messaging-svc, the D-I6 reason text was stale; shared `AnyKek` (queue R2) is not done. Production leaves the variable unset.
* **F-IS-03 Medium. Open.** Outbox payload bytes are compact `serde_json` (`bliss-outbox`) vs Python `json.dumps` defaults; same value, different bytes; matters only to a byte-level consumer.
* **F-IS-04 Low. Open.** Org consumer reconnect backoff is exponential 1-30 s (legacy fixed 5 s); offset reset `earliest` (D-I9).
* **F-IS-05 Low. Open.** The OAuth callback commits the state deletion before the token exchange (`oauth_routes.rs`); a later error leaves the single-use state consumed.
* **F-IS-07 Low. Open.** `http_request_size_bytes`/`http_response_size_bytes` not ported; no OTel export.
* **F-IS-09 Info. Open.** `/docs`, `/redoc`, `/openapi.json` answer 404 (Q-OPENAPI, non-production tooling only).

---

## messaging-svc

Go to Rust (inventory entry 7). Legacy: `services/messaging-svc` (Go, ~390 files, 50 migrations, 0001-0048 incl. the 2026-11-25 delta). Rust: `rust-services/messaging-svc/` (~35,600 lines, 61 `src` files, 4 binaries under `src/bin/`, 2026-12-04). Per the owner instruction the legacy authentication and cryptography contract is ported EXACTLY (nothing redesigned, weakened or added); dependent pieces sit behind the named modules `auth` and `crypto_boundary`.

### Status & evidence class

* **PARTIAL; Implemented / unverified** (source written in seven passes, "intended to match the cited legacy file"). Compiled and clippy-clean in the 2026-11-25 workspace gates; `cargo test -p messaging-svc` unit level only (no PostgreSQL/Kafka/auth-svc). The source text says no PostgreSQL-backed `#[ignore]` tests were written; the tree now has `tests/meeting_pg.rs` (3 `ignore` mentions), `tests/contract.rs`, `tests/fixtures/` and `tests/run-pg-tests.sh` (2026-12-04 check) — whether they were run is **Unknown**. No legacy-vs-Rust differential, no Go<->Rust<->Python crypto corpus, no BW2-03 captured-401 work.
* **Not deployed and deliberately not configured**: no overlay in `docker-compose.rust.d/`, not in `RUST_DEFAULT_SERVICES`; the Rust build refuses `EXTMAIL_ENABLED=true` (set in `.env.prod`), `MEDIA_BACKEND=s3` and `RECORDINGS_ENABLED`. Legacy Go runs in production.
* Decision packet: BW2-03 (OPEN) in [OWNER_DECISIONS_REGISTER.md](OWNER_DECISIONS_REGISTER.md).

### What is implemented

**Public routes** (`internal/api/api.go`; JWT + per-IP then per-user limiter; 1 MiB body cap except upload; envelope `{"error":{code,message,requestId}}`):

| Group | Routes | Rust |
|---|---|---|
| Infra | `GET /healthz`, `/readyz`, `/metrics` | `app.rs` |
| DM core | `POST /conversations/messages`, `POST /conversations`, `GET /conversations`, `POST /conversations/{id}/reply`, `/ignore`, `/clear`, `GET /conversations/{id}/messages`, `POST /conversations/{id}/read`, `GET /conversations/{id}/reactions`, `GET /conversations/{id}/stars`, `POST /conversations/{id}/messages/delete` (bulk delete-for-everyone), `POST /conversations/self`, `/self/share-task`, `GET /unread-counts` | implemented; none remaining |
| Blocks | `POST/DELETE /users/{id}/block` | `store/dm_reads.rs` |
| Task chat | `POST /tasks/{taskId}/discussion`, `GET /tasks/discussions`, `POST /tasks/{taskId}/discussion/messages`, `POST /conversations/self/share-task` | `store/threads.rs` |
| Reactions / stars / hides | `PUT/DELETE /messages/{id}/reactions/{emoji}`, `/star`, `POST /messages/{id}/dismiss|hide`, `DELETE /messages/{id}` (+ `/channel-messages/...` twins incl. pin); `GET /stars` (cursor-compatible with Go), `GET /channels/{id}/starred` | `store/message_actions.rs`, `channel_actions.rs`, `star_history.rs`, `channel_receipts.rs`; dismiss/hide/delete behind the Idempotency middleware |
| Channels | `POST/GET /channels`, `GET /channels/open`, `/mine`, `PATCH/DELETE /channels/{id}`, `GET/POST /channels/{id}/messages`, `GET/POST /channels/{id}/members`, `/join`, `/leave`, `/clear`, `/read`, `/receipts[/summary]`, `/messages/{messageId}/seen-by`, `/members/roster`, `DELETE/PATCH /members/{userId}`, `POST/DELETE /blocks/{userId}`, `/reactions`, `/stars`, `/starred`, bulk `POST /channels/{id}/messages/delete`, `/channel-messages/{id}/...` | `store/channel_*.rs`; none remaining |
| Inbox / threads | `GET /inbox`, `/inbox/peers` (graph-gateway contract), `POST /inbox/items/{kind}/{refId}/ignore|restore|read`, `GET /threads/{id}`, `/threads/{id}/messages`, `POST /threads/{id}/reply|ignore|read` | `store/threads.rs`, `store/inbox.rs` (ignore/restore/read behind Idempotency); `POST /inbox/items/MAIL/{id}/read` implemented once mail read state landed |
| Mail | `GET/POST /mail/drafts`, `PATCH|DELETE /mail/drafts/{id}`, `POST /mail/drafts/{id}/send` (Idempotency-gated), `DELETE /mail/drafts/{id}/attachments/{attachmentId}`, `GET /mail/{id}`, `POST /mail/{id}/read` (gated), `POST /mail/{id}/attachments/{attachmentId}/downloaded` | `store/mail_ops.rs`, `store/mail.rs` |
| Forwards | `POST /messages/{id}/forward`, `/forward-link`, `POST /forwards` | `store/forwards.rs` (outside Idempotency group; idempotent on `clientMsgId`/derived ids) |
| Maps | `GET /maps/static`, `/maps/reverse`, `/maps/whereami` | `maps.rs`; `204` when `MAPS_STATIC_API_KEY` unset |
| Calls: reads | `GET /calls`, `/calls/{id}`, `/calls/ringing`, `/calls/history`, `/calls/range`, `/calls/on-call`, `GET /channels/{id}/calls` | `store/calls.rs`, `api.rs` |
| Calls: signalling | `POST /channels/{id}/calls`, `POST /calls/direct` (1:1), `POST /calls/{id}/participants|start|share|share/stop|leave|decline|end` | `store/calls_write.rs`, `calls_api.rs`; **`POST /calls/direct` with `peerIds` (ad-hoc conference) answered 501 in the early pass; implemented later in `store/calls_invites.rs`** (see invites row) |
| Calls: SFU | `POST /calls/{id}/token`, `POST /calls/{id}/telemetry`, `POST /livekit/webhook` | `livekit.rs`, `calls_api.rs`: HS256 room token, Twirp `DeleteRoom`, webhook JWT + body hash; 503 "calling is not configured" without `LIVEKIT_*`; webhook without LiveKit answers 401 as Go's unconfigured recorder |
| Calls: chat / notes | `POST|GET /calls/{id}/chat`, `/calls/{id}/notes` | `store/call_transcript.rs`; encrypted under the HOST org |
| Meetings / series | `POST /meetings`, `GET|DELETE|PATCH /meeting-series/{id}` | `store/calls_meetings.rs`: one-off meetings, roster resolver, series get/cancel/edit (re-plan, keep/drop/add occurrences, seat reconcile). **Zone-dependent branches answer `501 not_implemented`** until D-T1 (below) |
| Invites / join-by-link / conference | `POST /calls/{id}/invites`, `DELETE .../invites/{inviteId}`, `POST /calls/join`, `POST /calls/direct` with `peerIds` | `store/calls_invites.rs` |
| Meeting limits (2026-11-25 delta) | `GET /meetings/limits`; cap in `POST /channels/{id}/calls`, `POST /meetings`, and `POST /calls/direct` when scheduled or given `durationMinutes` | `meeting_limits.rs`: free 60 / paid 180 minutes from auth-svc `GET /internal/v1/orgs/{id}/entitlement`; `400 meeting_duration_exceeds_plan` with `details{maxMinutes,requestedMinutes}` |
| External mail (delta) | `GET /mail/unified`, `/mail/ext/*`, `GET /ext-mail/oauth/callback/{provider}` | NOT PORTED, never registered (identical to Go with the feature off); `EXTMAIL_ENABLED=true` fails boot |
| Recordings | `/calls/{id}/recording[/start|/stop]`, `GET /recordings/{id}` | REFUSED (`RECORDINGS_ENABLED` fails boot; no route) |
| Attachments / media | `POST /attachments`, `/attachments/{id}/commit`, `/attachments/links`, signed `GET /media/{id}`, `GET /media/{id}/preview` | `media.rs`, `media_api.rs`, `preview.rs`, `store/attachments.rs`; filesystem backend, hand-written multipart reader, HMAC links compatible with Go's; previews: doc-converter client, singleflight, in-flight semaphore, remembered deterministic failures, `202 {"status":"pending"}` |

**Internal routes** (`X-Internal-Token` = `MESSAGING_INTERNAL_TOKEN`, constant-time, fail closed; per-IP budget 6000/min; 1 MiB cap): `POST /internal/messages/delivered` (ws-gateway batch ack, cap 256; `store/delivery.rs`), `POST /internal/messages/hydrate` (ws-gateway replay), `GET /internal/calls/blocked` (ws-gateway call.invite), `GET /internal/channels/{id}/members`, `POST /internal/channels`, `POST /internal/channels/{id}/members` (task-svc), `POST /internal/keys/rotate/{orgId}` (ops, BW2-03 boundary), `GET /internal/calls/stints` (telemetry-svc; keyset on `(updated_at, id)`, cross-org read under system scope; `store/call_stints.rs`), `POST /internal/mail/inbound`, `PATCH /internal/mail/{mailId}/external-ref`, `POST .../hide-for-owner`, `POST .../read-for-owner` (email-worker, integrations-svc), `GET /internal/mail/{mailId}/attachments/{id}` (file bytes for email-worker; `media_api.rs`).

**Kafka.** Producer: outbox -> `messaging.events.v1`, key = conversationId/channelId/callId. `src/events.rs` holds every event of `events.go` (`MessageCreated`, `ConversationIgnored`, `...Blocked/Unblocked`, `MessageRead`, `MessageDelivered`, `MessageDismissed`, `MessageDeleted`, `MessageReaction`, `MessageForwarded`, `Channel*`, `CallLifecycle`, `Mail*`, plus `call.ending_soon`) with legacy JSON key names, field ORDER and omit rules (Go `omitempty`: empty string, zero number, false, nil pointer/empty slice omitted; `Members` has no `omitempty`); DM events carry `members` = `[low, high]` (ignored/blocked) or a single `recipientId`; channel events carry server-resolved `members` (cap 20,000); unit tests pin the key sets. `endsAt` on every `CallLifecycle` built from a full call (`CallForNotify`-based events omit it, as Go). Consumer 1: `auth.events`, group `messaging-svc`: `user.created` (user_projection upsert, dedup `consumed_events`), `user.deactivated|reactivated|removed` (`active` flag), `org.deleted` (purge + DEK cache + blob removal; lists the twelve `ext_mail_*` tables children first) — `consumer.rs`, `store/purge.rs`. Consumer 2: `task.events.v1`, group `messaging-svc-inbox-tasks` (task projector -> `inbox_items` TASK rows, task-assignment mail, dedup `consumed_events_inbox_tasks`, `consumer_dead_letters` quarantine after 8 event failures; all eight `task.*` events; assignment mail = `mail_messages`/`mail_recipients`/`mail_deliveries`, two `inbox_items` rows, `mail.delivered` with `members=[sender,assignee]`) — `task_projector.rs`. The `messaging_consumer_lag` gauge is NOT implemented.

**Workers and jobs:**

| Legacy | Rust |
|---|---|
| outbox poller (LISTEN `outbox_wake` + 500 ms poll, batch 500, quarantine >1 MiB-16 KiB, retry forever) | `outbox_poller.rs` |
| `RunCallSweeper` (30 s), `RunRingSweeper` (2 s) | `calls_sweeper.rs` + `store/calls_sweep.rs` (every replica, `FOR UPDATE SKIP LOCKED`, stop at shutdown after the sweep in flight); series top-up step written but runs only with a time-zone resolver |
| `call.ending_soon` sweep step | `calls_sweeper.rs::warn_ending_soon` + `claim_ending_soon_calls`/`release_ending_warning` (after overdue step, before hostless; claim via `calls.ending_warned_for`, migration 0048) |
| `cmd/prune-event-tables` | `src/bin/prune-event-tables.rs` |
| `cmd/gc-attachments` | `src/bin/gc-attachments.rs` (reaps expired uploads, unlinks unreferenced blobs, `GC_DRY_RUN`, `GC_BATCH_SIZE`) |
| `cmd/redrive-dead-letters` | `src/bin/redrive-dead-letters.rs` (dry run by default, `-apply`, `-consumer` must be `task_projector`, `-limit`; re-applies through `task_projector::reapply`, resolves with `redriven`) |
| `cmd/backfill-threads` | `src/bin/backfill-threads.rs` + `store/backfill.rs` (three stages, `LOOKBACK_DAYS`, `BATCH_SIZE`) |
| backlog / dead-letter / pool gauges | `metrics.rs` |
| external-mail workers (`extmail.Build(...).Run`, `EXTMAIL_WORKERS`) | none; process refuses to start with `EXTMAIL_ENABLED` on |

The four extra binaries need the same environment as the server (`Config::from_env`), including `MESSAGING_DATABASE_URL`; the Dockerfile ships all five binaries.

**Tables** (migrations 0001-0045 + delta 0046-0048): conversations, conversation_members, messages, message_delivery, message_reactions, message_hides, message_stars, message_forwards, threads, thread_members, inbox_items (64 hash partitions), channels, channel_members, channel_messages, channel_member_history, channel_blocks, task_discussions, attachments, mail_messages/recipients/deliveries, calls, call_participants, call_participant_stints, call_invites, call_screenshares, call_recordings, call_series, call_chat_messages, call_notes; plumbing outbox, consumed_events, consumed_events_inbox_tasks, consumer_dead_letters, idempotency_keys, user_projection, org_keys, schema_migrations; 0046/0047 `ext_mail_*` (empty/unused here, listed in the org purge) and 0048 `calls.ending_warned_for`. Legacy migrations reused unchanged (`/migrations` + `bliss_db::migrate`, same lock key and ledger as Go).

**Rate limits, metrics, middleware.** Token-bucket limiter (not slowapi; D-06 does not apply): per-IP 300/min, user reads 600/min, user writes 120/min, internal 6000/min, livekit 3000/min; key by the LAST `X-Forwarded-For` entry counted from the right with `TRUSTED_PROXY_HOPS`; 429 + `Retry-After: 60`; per pod until the fleet-wide Redis limiter lands. Idempotency-Key middleware (Postgres `idempotency_keys`, stale claim 2 min, 64 KiB stored response) on the gated mutators. Metrics: Go `http_requests_total{method,path,status}`, `messaging_outbox_*`, `messaging_consumer_*`, `messaging_delivery_ack_latency_seconds`, `messaging_db_pool_*`, `dek_cache_*`, `messaging_call_*` (call metrics pre-registered like the Go `init`).

**Meeting-length governance (2026-11-25).** `meeting_limits.rs`: `MeetingLimiter` (60 s cache, failures cached for a quarter of the TTL, cleared past 10,000 orgs), `minutes_for`, `cap_minutes`, `limit_schedule`, `apply_meeting_limit`, `GET /meetings/limits` -> `{"maxMinutes","message","paid"}` (Go sorted-key order), `AuthClient` for auth-svc (3 s timeout, 64 KiB body, `X-Internal-Token`). Go test tables (`meeting_limits_test.go`) translated one for one. Error envelope `details` via `ApiError::with_details` (key order `code, message, requestId, details`, sorted detail keys). Config chain `MEETING_AUTH_URL` / `MEETING_AUTH_INTERNAL_TOKEN` / `MEETING_PLAN_CACHE_SECONDS` -> `EXTMAIL_AUTH_*` -> `AUTH_INTERNAL_TOKEN`, default `http://auth-svc:8001`, TTL 60 s floor 5 s. External-mail part B (`internal/extmail/**`, `api/extmail*.go`, `store/extmail_*.go`, 0046/0047) is NOT ported and is OFF in production; `load_ext_mail`/`validate_ext_mail` reproduce Go's defaults, floors, messages and order, and a valid `EXTMAIL_ENABLED` (`1/true/yes/on`) fails `Config::from_env` with `EXTMAIL_ENABLED is not implemented by the Rust messaging-svc ...`; `GET /mail/unified` is read by `GET /mail/{id}` as a mail id exactly as Go does with the feature off.

Other config names: `LIVEKIT_*` (all-or-none, secret 32+ chars, redacted), `MEDIA_ROOT`, `MEDIA_MAX_BYTES`, `MEDIA_BACKEND`, `PREVIEW_MAX_INPUT_BYTES` / `PREVIEW_MAX_OUTPUT_BYTES` (default 100 MiB each), `PREVIEW_USER_PER_MINUTE`, `MAPS_STATIC_API_KEY`, `RECORDINGS_ENABLED`, `EXTMAIL_ENABLED`, `MESSAGING_DATABASE_REPLICA_URL` (accepted and ignored), `MESSAGING_INTERNAL_TOKEN`, `TRUSTED_PROXY_HOPS`.

Files: `Cargo.toml`, `Dockerfile`, `Dockerfile.dockerignore`, `deploy/docker-compose.rust.yml`, `REQUESTS.md`, `src/{lib main config gojson apierror reqctx slog http events outbox outbox_poller metrics crypto_boundary auth middleware app api internal consumer task_projector media media_api preview maps livekit calls_api calls_sweeper recurrence meeting_limits}.rs`, `src/bin/{gc-attachments,redrive-dead-letters,backfill-threads,prune-event-tables}.rs`, `src/store/*.rs` (attachments backfill call_stints call_transcript calls calls_invites calls_meetings calls_sweep calls_write channel_actions channel_moderation channel_reads channel_receipts channels delivery dm dm_reads forwards inbox keys mail mail_ops message_actions mod purge star_history threads users), `tests/{contract.rs,meeting_pg.rs,run-pg-tests.sh,fixtures/}`.

### Deliberate and unavoidable differences from legacy

* Meeting limits: Go rewrites `schedule.EndsAt`; the Rust schedule carries `minutes` and PostgreSQL derives the end, so the cap rewrites `minutes`; a repeating meeting's series duration is that capped value.
* `EXTMAIL_ENABLED=true`, `MEDIA_BACKEND=s3`, `RECORDINGS_ENABLED` refused at boot (Rust-only; no S3 client crate/egress port).
* **Outbox:** row-level broker rejection (`row_rejections`, `next_attempt_at`) cannot be attributed because `bliss_kafka::Producer::publish` reports only batch success; whole-batch failure accounting. Retry-forever and the 1 MiB-16 KiB quarantine kept; the shared worker's 600-attempt quarantine is NOT used (legacy messaging never quarantines on attempts, migration 0040).
* Shared rate-limit buckets in Redis (Lua token bucket) need a `bliss-redis` EVAL helper: limiter per pod until then (legacy degrades to the same when Redis is down).
* DB statement timeout 30 s (Go none). `MESSAGING_DATABASE_REPLICA_URL` ignored; `GET /channels/open` reads the primary.
* Task projector `occurredAt` validated syntactically (no date-time crate, D-C1) and cast by PostgreSQL; a calendar-impossible date that passes syntax is a handler failure where Go falls back to now.
* Uploads buffered in memory (Go streams): up to `MEDIA_MAX_BYTES` + 64 KiB per concurrent upload; stored MIME from a reduced `http.DetectContentType` port (types only Go's full table knows stored as `application/octet-stream`, served as octet-stream either way); `Last-Modified`/`If-Modified-Since` not emitted (ETag and single `Range` are).
* `GET /mail/{id}` not cached in Redis (Go caches non-draft reads 10 min, key `mc:mail:{org}:{mail}:{reader}`).
* `mail.outbound` serialises empty `to`/`cc` as `null` like Go nil slices.
* A bad `GET /inbox` cursor is a 500 (Go does not map to 400); `POST /channels/{id}/blocks/{userId}` truncates the reason to 280 bytes on a character boundary (Go can split a rune).
* Channel delete unlinks fs blobs after commit through `store::purge::remove_blob` (blob key validated: org UUID + 64 hex sha; derived `vN.pdf|json` variants removed).
* List reads and hydrate decrypt inside the read transaction (Go releases the connection first).
* No panic recoverer (workspace denies `panic`); unknown path answers `404 page not found`, wrong method an empty `405`, plain, as chi (not JSON).
* UUIDs normalised to canonical lowercase text in events/DB.
* Logs use the Go slog dialect via `bliss-observability`; no OpenTelemetry.
* **First-key DEK creation:** Go commits it on a separate connection with advisory key `hashtextextended`; `PgDekStore` creates it in the caller's tx with `hashtext`. Safe for a Rust-only fleet; a mixed Go+Rust fleet does not serialise first-key creation.
* Forwards: ids parsed to `Uuid` but caller's spelling kept for derived batch client id, de-duplication and echoed `targetId`/`channelId`; re-scoped envelope re-marshalled with sorted keys and HTML escaping like Go `json.Marshal(map[string]any)`, but numbers keep their JSON spelling (Go round-trips through `float64`: `5.0` becomes `5`, integers above 2^53 lose precision there); attachment re-scoping through the `U+001F` media envelope; depth cap 20; derived UUIDv5 client ids; `channel_forward_notice` notices in LOCKED root channels.
* Previews: source blob and artifact buffered in memory (`reqwest` locked without `stream`; Go streams), bounded by `PREVIEW_MAX_INPUT_BYTES`/`PREVIEW_MAX_OUTPUT_BYTES`; per-user preview budget is the per-pod limiter; conversion keeps running when every waiter disconnects (as Go's `context.Background()`).
* **`backfill-threads`:** Go predates column encryption (migration 0006): scans plaintext `messages.body`/`threads.subject_preview` and writes plaintext previews. Rust decrypts `body_enc`/`subject_preview_enc` (plaintext only as fallback for a legacy row), always writes `*_enc`, seeds `thread_members` for the thread that actually holds the root, reads `MESSAGING_DATABASE_URL` (not Go's `DATABASE_URL`). OWNER QUESTION: is the one-shot tool still needed (every deployed conversation has had threads since the thread rollout)? If not, retire it.
* `redrive-dead-letters`: payload decrypted inside the listing transaction; flag parser reproduces Go `flag` spellings for the three flags only.
* `GET /internal/calls/stints`: non-UTC `afterUpdatedAt` echoed back normalised to UTC when no row follows; a calendar-impossible date that passes syntax is 500 (Go: 400).
* Maps: `singleflight` leader runs in its own task; `lat`/`lng` use Rust `f64::from_str` (Go `ParseFloat` also takes hex floats); cache hits served without `Last-Modified`; disk cache under `{MEDIA_ROOT}/maps`, key never logged.
* **Calls:** Go widens ONE transaction to `app.bypass_rls` inside `rostersTx`, `endCallTx`, `clearLobbyTx` (participants of other organizations). `bliss_db::Tx` has no mid-transaction widening, so those statements run in a SECOND system-scope transaction: rosters read after the caller-scoped read (two snapshots, only for ids the caller already saw); `EndCall`/`LeaveCall`/`DeclineCall`/`StartCall` commit the caller-scoped part first and end the call/clear the lobby separately. A crash between the two leaves a LIVE call that the hostless/abandoned sweepers end; DTOs from writes are read after commit. `parseSchedule` is evaluated with PostgreSQL (`schedule_is_current`, `make_interval`) instead of Go `time`; `StuckTracker` not used for the sweepers; `startRecordingAndReflect`/`stopRecording` are no-ops; call chat/notes timestamps use `to_timestamp(ms / 1000.0)` (microsecond precision) vs Go `time.UnixMilli`.
* **Recurrence:** Go's engine is NOT UTC-only (an occurrence is the anchor's wall-clock hour:minute on the matching local date of an IANA zone), unlike task-svc's schedule maths, so `calendar.rs` cannot be reused. `recurrence.rs` ports the engine (validation messages, `After`, `Allows`, `planOccurrences`) against a `TimeZoneResolver` trait (`is_known_zone`, `to_local`, `to_utc` with `fold = 0`, same contract as task-svc's); only `UnconfiguredResolver` exists. Unit tests use a fixed-offset resolver in the test module only. Whether Go's `time.Date` resolves an ambiguous (fall-back) wall time to its first occurrence like `fold = 0` must be confirmed by a differential run.
* Meetings: `CancelSeries`, `UpdateSeries` and the top-up run under system scope with explicit `org_id`/`created_by` checks instead of RLS; invite tokens use two v4 UUIDs for 32 random bytes (no `rand`); `ScheduleMeeting` reads its DTO after commit; an MD5 implementation is hand-written in `store::md5` (version-3 UUIDs of server notices; the `uuid` `v3` feature would replace it if `md-5` is locked).

### Not implemented / 501 paths and why

| Path / feature | Behaviour | Why |
|---|---|---|
| Creating a recurring meeting (`POST /meetings` with recurrence), EVERY series edit reaching the store (`PATCH /meeting-series/{id}`; Go runs `recurrence.New` on each edit, even title-only), the series top-up | `501 not_implemented` (top-up skipped) | needs a `TimeZoneResolver` implementation: **D-T1 (time-zone library) / D-C1 (date-time crate)**; one `impl` plus `Store::with_time_zones(..)` in `main.rs` enables it. Request validation before the store call (nothing to change, ids, counts) answers normally |
| Recordings (`/calls/{id}/recording*`, `GET /recordings/{id}`, Egress) | refused at boot / no route | no egress port; S3 output needs the S3 crate |
| `MEDIA_BACKEND=s3` | refused at boot | no S3 client (SigV4) crate |
| External mail (`/mail/unified`, `/mail/ext/*`, `/ext-mail/oauth/callback/*`, workers) | not registered; `EXTMAIL_ENABLED=true` fails boot | part B of the 2026-11-25 delta not ported; OFF in production |
| Earlier-pass 501s for `attachment_opened|downloaded` activity kinds and `origin=mail` | removed in later passes ("No `501 not_implemented` answer remains" apart from the rows above) | |
| `messaging_consumer_lag` gauge | not published | needs a `bliss-kafka` watermark/lag query |
| Fleet-wide Redis limiter, tracing | not implemented | `bliss-redis` EVAL helper; OTel |

### Owner decisions outstanding

* **BW2-03 (OPEN).** Authentication (decision form item 4, hold the auth part): `auth.rs` reproduces the Go verifier contract (case-sensitive `Bearer `, 401 `{"error":"missing bearer token"|"invalid token"}` via `http.Error`, guard errors with the authzver status and text, `go-http` metric label, `ProbeAfterWindow` policy, the temporary `authdiag` log lines, no token logging) on top of `bliss-auth`. Not changed: refresh rotation, reuse detection, token TTL. Blocked until a 401 is classified (or risk accepted): promoting this to production auth. Known unproven equivalences between `bliss-auth` (PyJWT semantics) and Go `jwx`: `kid`-less tokens, algorithm set, `exp:0`, `iat`/`sub` handling; the shim maps every verification failure to `invalid token` like Go. Crypto (items 1-3 unblock porting): `crypto_boundary.rs` uses `bliss-crypto` unchanged (envelope `0x01|ver|nonce|ct`, AAD = org id, per-org DEK, Vault Transit); acceptance still needs the Go<->Rust<->Python corpus and the `org_keys` concurrency checks listed in BW2-03; none run.
* **D-T1 / D-C1** (time-zone library, date-time crate): enables recurring meetings and series edits.
* D-06 does not apply (token-bucket limiter, not slowapi).
* Questions to the owner: still needed `backfill-threads`? Should the 501 `not_implemented` answers be replaced by a gateway-level fallback to the Go service? Do Go and Rust replicas ever run together against one `messagingdb` (changes the priority of requests 2 and 3)? Is a Redis cluster (comma-separated `REDIS_URL`) used anywhere (Rust read cache uses the first URL only)?

### Verification run

* `cargo test -p messaging-svc` (unit level, 2026-11-25): meeting-limit table tests, event key-set pins, recurrence engine with a fixed-offset resolver, call SQL fragments, media signer/MIME/filename rules, forwards, etc. (unit tests live inline in each module plus `tests/contract.rs`).
* Not run: PostgreSQL tests for delivered/hydrate/send/channels (none written at the source date); `tests/meeting_pg.rs`/`run-pg-tests.sh` (present, run status unknown); legacy-vs-Rust differential; Go<->Rust<->Python crypto corpus; BW2-03 captured-401 work; real LiveKit; real doc-converter previews.

### Deployment and rollback

* Not deployable by the default path. Overlay file `rust-services/messaging-svc/deploy/docker-compose.rust.yml` exists but there is no `docker-compose.rust.d/messaging-svc.yml` and messaging-svc is not in `RUST_DEFAULT_SERVICES` (the prod env sets `EXTMAIL_ENABLED=true`, which the Rust build refuses).
* Rollback = the Go service (same migrations, same lock key and ledger). A mixed Go+Rust fleet is NOT recommended before request 3 below (first-key DEK serialisation) and request 2 (row-level rejection) are resolved.
* New env (delta): `MEETING_AUTH_URL`, `MEETING_AUTH_INTERNAL_TOKEN`, `MEETING_PLAN_CACHE_SECONDS`.

### Open shared-crate requests and blockers

From `rust-services/messaging-svc/REQUESTS.md` (preserved in full; last status per source: nothing compiled at writing, all items for the lead to apply; none recorded as applied).

**LOCK-EDITS.** New workspace member `messaging-svc`: **done in tree** (listed in `rust-services/Cargo.toml`); dependencies are in `rust-services/messaging-svc/Cargo.toml` (all already locked by sibling services; notably `hmac` for the media link signer, `sha1 0.10` for UUIDv5 forward ids, `sha2` for the dead-letter payload hash, `reqwest` for doc-converter + map providers, `bliss-crypto` feature `postgres`, `bliss-db` feature `system-scope`; `bliss-observability` gains a reverse edge from a service).

**SHARED-CRATE-REQUESTS** (all **Open** unless noted):

| # | Crate | Request | Why / current workaround |
|---|---|---|---|
| 1 | `bliss-redis` | `EVAL`/script helper (or `token_bucket(key, rate, burst, ttl)`) for the fleet-wide Lua token bucket (key `rl:<bucket>`, 100 ms timeout, TIME from Redis) of `internal/middleware/ratelimit_shared.go` | limiter is per pod until then |
| 2 | `bliss-kafka` `Producer` | publish variant returning per-message results (`Vec<Result<(), String>>`) | reproduce Go row-level rejection handling (`row_rejections`, `next_attempt_at` exponential backoff, migrations 0042/0043); whole-batch accounting meanwhile |
| 3 | `bliss-crypto` `PgDekStore` | option for Go's advisory-lock hash (`hashtextextended(key, 0)`) and, ideally, first-key creation on its own connection (Go `KeyCommitter`) | serialises first-key creation/rotation in a mixed Go+Rust fleet (BW2-03 acceptance item) |
| 4 | `bliss-db` | optional per-service `statement_timeout = 0` | exact parity with Go pool (default 30 s kept) |
| 5 | `bliss-kafka` `Consumer` | watermark/lag query | publish `messaging_consumer_lag{consumer="task_projector"}` (kafka-go `Stats().Lag`) |
| 6 | `bliss-http-metrics` `go::builder` | extra bucket registration without rebuilding the builder | currently chained in `metrics::install_recorder` |
| 7 | `bliss-db` `Tx` | purpose-labelled, scoped mid-transaction widening to system scope (e.g. `tx.with_system_scope(SystemPurpose::..., \|tx\| ...)` restoring the previous GUC; equivalent of Go `beginBypassGUC`/`restoreBypassGUC`) | needed in `rostersTx`, `endCallTx`, `clearLobbyTx`; second-transaction workaround in place |

**NEW-CRATES-NEEDED.** S3 client (SigV4) for `MEDIA_BACKEND=s3` (attachments, org-purge blob removal, recordings); refused at boot today. LiveKit: room tokens (HS256 JWT on `hmac`+`sha2`+`base64`), webhook HMAC check and Twirp `DeleteRoom` over locked `reqwest` are DONE in `livekit.rs` without a new crate, so calls were blocked by size, not by a missing dependency; only S3 recording output needs the S3 crate. No longer needed: multipart (hand-written in `media.rs`), signed downloads, MIME sniffing, commit/links, forwards, previews, maps. MD5 hand-written (see above).

**QUESTIONS.** 1. BW2-03 item 4: may `auth.rs` be promoted before a captured 401 is classified? **Open.** 2. Go and Rust replicas together against one `messagingdb`? **Open.** 3. Redis cluster (comma-separated `REDIS_URL`) in any environment? **Open.** 4. Replace 501 `not_implemented` by a gateway-level fallback to Go? **Open.** Seventh pass: `reqwest` is locked WITHOUT `stream`, so previews buffer in memory (`PREVIEW_MAX_INPUT_BYTES`/`PREVIEW_MAX_OUTPUT_BYTES`, default 100 MiB each) — add `stream` (+ `futures-util`/`tokio-util`) if streaming is wanted. **Open.** `backfill-threads` still required? **Open.** Per-user preview budget (`PREVIEW_USER_PER_MINUTE`) and other limiter keys stay per pod until request 1. Calls/meetings: D-T1/D-C1 `TimeZoneResolver` contract shared with task-svc; `PATCH /meeting-series/{id}` answers 501 until D-T1 is decided (Go runs `recurrence.New` on every edit; a UTC-only reuse would be wrong). **Open.**

### Known risks

* Largest Rust codebase (~35,600 lines) with unit-level verification only; crypto and auth equivalence with Go unproven (BW2-03).
* Calls two-transaction workaround leaves a window where a call stays LIVE until sweepers end it.
* Mixed Go+Rust fleet: DEK first-key creation not serialised; limiter per pod; outbox row-level rejections not attributed.
* Memory: uploads and previews buffered in memory.
* Recurring meetings and series edits unavailable on Rust (501) until D-T1.

#### Audit findings (2026-11-24)

18 findings (F-MSG-01..18). **Closed 1:** F-MSG-18 (no SSRF surface: fixed HTTPS map providers, no link-preview feature; the external-mail `netguard` is not live). **Already in Known risks (by ID):** F-MSG-01 (series/recurrence 501: `store/mod.rs:110` installs `UnconfiguredResolver`; one-off meetings, series GET and DELETE work; even a title-only PATCH is 501), F-MSG-03, F-MSG-04 (the poller now commits a lease through `next_attempt_at`, but per-row broker-rejection handling is still unreachable through `bliss_kafka::Producer`), F-MSG-05, F-MSG-06 (BW2-03), F-MSG-07 (`bliss-crypto` `hashtext` vs Go `hashtextextended`), F-MSG-09. **Open, not in Known risks:**

* **F-MSG-02 High.** `RECORDINGS_ENABLED=true` and `MEDIA_BACKEND=s3` are boot refusals (`config.rs`); the 4 recording routes are absent and egress webhook events are dropped, so Go-recorded calls become undownloadable. External mail (`EXTMAIL_ENABLED`) is the larger refusal: MIGRATION_STATUS.md section 6 W1.
* **F-MSG-08 Medium.** No `messaging_consumer_lag` gauge (`task_projector.rs:19`).
* **F-MSG-10 Medium.** Alerts `messaging_db_pool_*` in `infra/observability/prometheus/rules/saturation.yml` go blind: Rust exports `db_pool_*` (`metrics.rs`).
* **F-MSG-11 Medium.** The prod compose healthcheck is `wget` (`docker-compose.prod.yml`, messaging block); the Rust image has none and no overlay exists.
* **F-MSG-12 Medium.** The shared runner re-runs a changed applied migration with a warning (`bliss-db/src/migrate.rs`); Go refuses to start.
* **F-MSG-13..16 Low.** Reduced MIME table (HTML/SVG stored as `text/plain`, nosniff and CSP sandbox in place; hand-written multipart parser); `mc:mail:*` never read or invalidated by Rust (stale up to 5 min in a mixed fleet); in-place consumer retry vs `max.poll.interval.ms` 300 s (no override in `bliss-kafka`) and `CommitMode::Async`; small differences (bad `GET /inbox` cursor 500, 30 s statement timeout, lowercase UUIDs, no `Last-Modified`).
* **F-MSG-17 Info.** Several module headers still say "not ported" or "never compiled" (`outbox_poller.rs`, `app.rs`, `main.rs`); the source wins.

---

## notification-svc

Go to Rust. Legacy `services/notification-svc` (Go, chi, pgx, kafka-go, shared `jwtauth`/`authzver`/`kafkaauth`); migrations in `services/notification-svc/internal/db/migrations` (7 files; no `services/notification-svc/migrations` directory — the Rust image copies them to `/migrations` and `bliss-db`'s runner applies them with the same `taskboard:migrations` lock and `schema_migrations` ledger). Rust: `rust-services/notification-svc/` (~6,300 lines, 15 `src` files, 2026-12-04). Port FIXED 8003; `MIGRATIONS_DIR` (default `/migrations`) is new.

### Status & evidence class

* **Implemented / unverified.** Source written 2026-11-23/25; compiled in the 2026-11-25 workspace gates; unit tests in the `#[cfg(test)]` modules of `gojson`, `rfc3339`, `config`, `events`, `text`, `repo`, `push`, `orgadmins`, `consumer`, `api`, `prune`, `topics`. `tests/postgres.rs` (`#[ignore]`) never run (**Unknown**). No differential against the Go service; real FCM, Kafka (DLQ, seek-back, `latest` start) and the auth-svc admins lookup unverified.
* Not deployed (legacy Go runs as of 2026-11-26); overlay exists; not in `RUST_DEFAULT_SERVICES`; in `RUST_DRAIN_SERVICES`.

### What is implemented

| Legacy | Rust | Status |
|---|---|---|
| `cmd/server/main.go` (startup, 10 s drain, config validation, Kafka security check, FCM optional/fail-loud, migrations, workers) | `src/main.rs`, `src/config.rs` | implemented (empty env value = unset; same defaults and error order) |
| `internal/db` (pool 10, ledger + advisory lock) | `bliss-db` + `main.rs` | MinConns 2 and idle timeout have no equivalent |
| `internal/httpapi/httpapi.go`, `devices.go` | `src/api.rs` | implemented |
| `internal/httpapi/metrics.go` | `bliss_http_metrics::go` (`http_requests_total{method,path,status}`, `http_request_duration_seconds{method,path}`, default buckets, `/metrics` excluded) | via shared crate |
| `shared/jwtauth` | `api_auth_layer` over `bliss_auth::Authenticator` | implemented |
| `shared/authzver` with `AllowAdmins()` | `bliss_authz::AuthzGuard`, `GuardOptions{allow_admins: true}` (label `go-http`, policy `ProbeAfterWindow`) | implemented |
| `internal/events` | `src/events.rs` | topics, types, kinds, consumed shapes, two produced events |
| `internal/consumer/*` (+ `billing.go`, `billingnotice.go`, `orgdelete.go`, `poison.go`, `topics.go`) | `src/consumer.rs`, `src/text.rs`, `src/topics.rs` | implemented |
| `internal/orgadmins` | `src/orgadmins.rs` | implemented |
| `internal/outbox` | `bliss-outbox-worker` + `Repository::enqueue_outbox` (stores `org_id`) | via shared worker |
| `internal/push/{fcm,dispatcher,message,store}.go` | `src/push.rs`, `src/repo.rs` | FCM behind trait `Sender`; `reqwest` + `ring` suffice |
| `cmd/prune-event-tables` | `src/prune.rs`; `notification-svc prune-event-tables [--dry-run]` (also by program name `prune-event-tables`, a second binary copy in the image) | implemented |
| `internal/tracing` (OTel) | none | NOT ported |

Scope boundary: all SQL in `src/repo.rs`; scope boundary `src/access.rs`. HTTP routes run in `Access::User` (tenant transaction binding `app.org_id` AND `app.user_id`); consumer, purge, outbox, readiness, retention and the push dispatcher's token lookup/cleanup run in `Access::System` (`CrossOrgWorker`). With no policy today the scope changes nothing about visible rows.

**Routes** (legacy `httpapi.go`):

| Route | Contract kept |
|---|---|
| `GET /healthz` | `{"status":"ok","version":IMAGE_TAG or "dev"}\n` |
| `GET /readyz` | 200 `ready` (text/plain), or 503 error envelope `database unreachable` after a 3 s bound |
| `GET /metrics` | open, not counted |
| `GET /api/v1/notifications` | no `limit`/`cursor` -> bare array, LIMIT 200; otherwise `{"items","nextCursor"}` page (default 10, max 50; 400 `invalid notification page size` / `invalid read filter` (only `true`/`false`) / `invalid notification cursor`); keyset on `(created_at,id) DESC`; cursor = unpadded base64url of `{"createdAt":RFC3339Nano UTC,"id":uuid}`; item keys `id,kind,text,taskId,channelId,conversationId,messageId,callId,read,createdAt` with `null` for absent ids; `createdAt` = `2006-01-02T15:04:05.000Z` (PostgreSQL truncates to ms) |
| `GET /api/v1/notifications/unread-count` | `{"unreadCount","tasksUnreadCount"}` (`kind LIKE 'TASK\_%'`) |
| `POST /api/v1/notifications/read-all` | 204; one id-less `notification.read` event only if a row changed |
| `POST /api/v1/notifications/read-by-tasks` | body `{"taskIds":[...]}` (64 KiB, max 200, each a UUID) -> `{"updated":n}`; one event per flipped row |
| `POST /api/v1/notifications/read-by-target` | exactly one of `conversationId`/`channelId`/`callId` (4 KiB) -> `{"updated":n}` |
| `POST /api/v1/notifications/{id}/read` | 204; 404 `notification not found`; 400 `invalid notification id`; event only on a real change |
| `POST /api/v1/devices` | validation as `parseRegisterDevice` (deviceId 8-128, token 20-4096 without whitespace, platform `android`, appVersion <= 64); 200 `{"pushEnabled":bool}` |
| `DELETE /api/v1/devices` | `deviceId` or `token` required; 204, idempotent |

There are no internal (`X-Internal-Token`) routes and no rate limiter in the legacy service, so none was written (D-06 does not apply). `AUTH_INTERNAL_TOKEN` is only the outbound credential for the admins lookup. Error shapes are Go's: handlers answer `{"error":{"code","message","requestId"}}` (not `{"detail":...}`); the bearer middleware answers Go `http.Error` bodies (`text/plain`, `{"error":"missing bearer token"|"invalid token"|"<authz code>"}\n`). Unknown path is chi's `404 page not found\n`; wrong method is axum's 405 (empty body, `Allow`). Security headers, CORS (credentialed echo, desktop origins always, loopback while `WEB_ORIGIN` is not https, preflight 204 with `Max-Age: 600`) and `X-Request-Id` (kept up to 128 bytes, else a hyphenated UUIDv4) reproduced.

**Kafka:**

| What | Value (from legacy) |
|---|---|
| Consumer group | `notification-svc` |
| Topics consumed | `task.events.v1`, `auth.events` (org.deleted, org.delete_*, billing.notice), `messaging.events.v1`, `billing.events.v1` |
| Start offset for a partition with no commit | `latest` (kafka-go `LastOffset`) |
| Produced | `notification.events.v1` through the outbox (key = recipient id): `notification.created` (type, eventId, orgId, occurredAt, notificationId, recipientId, kind, text, optional taskId/channelId/conversationId/messageId/callId) and `notification.read` (type, eventId, orgId, occurredAt, recipientId, optional notificationId) |
| Dead letter | `notification.events.v1.dlq`: raw bytes and key of an unparseable/invalid-id message, produced after the batch transaction committed |
| Batching | up to 200 messages, 25 ms linger, one transaction, offsets committed after it; permanent PG error (class 22, 23502/23503/23514) -> re-project one message per SAVEPOINT and dead-letter only the offender; anything else transient -> nothing committed |
| Dedup | `consumed_events(event_id)`; per-recipient ids are UUIDv5(NameSpaceURL, `eventId:recipient`); billing-svc events (no `eventId`) hash `rawBytes:recipient` |
| Event -> kind | task.assigned/acknowledged/completed/ignored/left/withdrawn -> `TASK_*`; channel.member.joined -> `CHANNEL_ADDED`; channel.renamed -> push only (`CHANNEL_RENAMED`, never stored); message.created -> `DM_MESSAGE`; channel.message.created -> `CHANNEL_MESSAGE`/`CHANNEL_CREATED`; call.scheduled/ring/started/ended/missed -> `MEETING_*`, `CALL_ADDED`, `CALL_MISSED`; billing.notice -> `SUBSCRIPTION_NOTICE`; org.delete_* -> `ORG_DELETE_*`; billing `membership.*` -> `MEMBERSHIP_*` (admins via auth-svc `GET /internal/v1/orgs/{org}/admins`; lookup failure is transient) |
| Org deletion | `org.deleted` deletes the org's notifications, its unpublished outbox rows and its device tokens (idempotent, not dedup-guarded) |
| Outbox | claim 100, advisory-lock single drainer (`taskboard:notification:outbox-drain`), `FOR UPDATE SKIP LOCKED`, 1 MiB oversize quarantine, 600 attempts quarantine, broker ack before `published_at` |

**Subscription guard (2026-11-25, legacy `consumer/topics.go`).** At every (re)connect the loop asks the broker which topics exist (`bliss_kafka::topics::list_topics`, librdkafka metadata over the same TLS/SASL config; 5 attempts x 2 s apart, 5 s per probe) and subscribes only to those (`topics::split_subscribable`; when none exists the full list is kept; when the broker cannot be asked it subscribes to all after logging `could not verify kafka topics; subscribing to all`). Dropped topics are logged at ERROR with the legacy message; a watcher polls every 30 s. Deviation: legacy called `stop()` (process exit, supervisor restart); here the watcher wakes the consume loop, which drops its client and re-resolves in-process (log text `a missing kafka topic now exists; restarting to subscribe to it` kept). Tests: `topics.rs` unit tests (the three Go `topics_test.go` cases plus fake-lister tests of retry/fallback/shutdown/watcher); the Go `topics_kafka_test.go` equivalent (needs `KAFKA_TEST_BROKERS`) is not ported.

Files: `Cargo.toml`, `Dockerfile`, `Dockerfile.dockerignore`, `deploy/docker-compose.rust.yml`, `src/{lib main config access repo api consumer events gojson rfc3339 text push orgadmins prune topics}.rs`, `tests/{common/mod.rs,postgres.rs,run-postgres-tests.sh}`.

### Deliberate and unavoidable differences from legacy

1. **Consumer abandon**: legacy stopped the whole process (`c.stop()`) so the restart redelivered; this port seeks every partition back and retries in-process.
2. **Single outbox drainer** (shared worker's advisory lock) instead of concurrent `SKIP LOCKED` drainers; extra replicas no longer add publish parallelism. Outbox payload is read back as `jsonb` text, as legacy (PostgreSQL-normalised, not byte-identical to Go `json.Marshal`; semantically same).
3. **Metrics**: `instrument` is outermost, so handler 500s and CORS preflights are counted (legacy: not); unmatched routes labelled `unmatched` (legacy `other`; only dashboards selecting `path="other"` would notice); `method` label bounded (legacy raw); Go runtime/process collectors of `promhttp` not exposed. New: `kafka_consumer_oldest_inflight_event_age_seconds` / `kafka_consumer_last_commit_timestamp_seconds{service="notification-svc"}`, `outbox_dead_lettered_total`.
4. **Auth**: `bliss-auth` requires `iat` and `sub` (PyJWT semantics; auth-svc mints both) where Go `jwx` required only `exp`; missing `org_id` is `invalid token` in both; an unreachable JWKS is 401 `invalid token` (as Go) although `bliss-auth` reports 503 internally; a scheme other than exactly `Bearer ` (case-sensitive) is `missing bearer token`, as Go.
5. **Not ported**: OpenTelemetry (spans, W3C propagation on Kafka headers), the legacy per-request `authdiag` log lines (TEMPORARY), the panic recoverer (no `tower-http`), the 10 s `ReadHeaderTimeout`, Go `slog` line format (JSON via `tracing-subscriber`).
6. **Go `json` leniency** reproduced by hand (`src/gojson.rs`): case-insensitive keys, `null` = zero value, wrong-typed field = malformed, trailing data after the first value ignored for request bodies. Differences: invalid UTF-8 inside a JSON string is an error (Go substitutes U+FFFD); a request body over its limit is a 400 (devices: Go truncated silently at 8 KiB).
7. **Postgres role**: `bliss-db` refuses `BYPASSRLS`/superuser outside `TB_ENV=development`.
8. `GET` also answers `HEAD` in axum; chi answers 405.
9. Retention job is a subcommand of the one binary.

### Not implemented / 501 paths and why

* OpenTelemetry (no OTel crate in the workspace); `authdiag` lines; panic recoverer; `ReadHeaderTimeout`.
* Blocked on D-02 (notification part, rows 4-6 of the decision form): (a) any RLS policy on `notifications` / `device_tokens` / `outbox` / `consumed_events` (and so startup `require_forced_rls`); (b) whether device-token reassignment across users may stay; (c) org-deletion/retention scope per table; (d) whether notifications become org-keyed. Nothing else is blocked: every route, consumer and worker is implemented.

### Owner decisions outstanding

**D-02 (notification part) OPEN, legacy behaviour ported behind a boundary** (`src/repo.rs`, `src/access.rs`): no RLS policy, no `FORCE ROW LEVEL SECURITY`, no `require_forced_rls`, no policy migration; a recipient lists, counts and marks read the notifications addressed to them from EVERY organisation (`recipient_id` predicate only; the token's org is never a filter; the org is used only for the `notification.read` event and its outbox `org_id`); `device_tokens` registration upserts on the globally unique `token` and rewrites `org_id`/`user_id`/`device_id` (cross-user reassignment kept), after deleting the caller's other token for the same `(user_id, device_id)`; unregister is scoped to the caller; invalid-token cleanup by token; org purge deletes by `org_id`. If (b) is "yes", reassignment should move to a narrowly authorised operation instead of `Access::User`; if "no", `register_device` changes. Today purge deletes notifications, UNPUBLISHED outbox rows and device tokens; `consumed_events` is not purged by org (no org column); published outbox rows and `consumed_events` age out through the retention job. D-06 does not apply. Authz metric label: keep `go-http` (shared series with messaging-svc, `authz_check_total{service="go-http"}`) or rename to `notification-svc`? **Open.**

### Verification run

* Unit tests (pure logic) in the modules listed; workspace gates 2026-11-25 green.
* Not run: `tests/postgres.rs` on a throwaway database; differential against the Go service (list pagination/cursors, JSON escaping, error bodies, CORS, the full consumer event matrix, dedup ids against Go `uuid.NewSHA1`); real FCM against a test Firebase project (RS256 signing via `ring` needs a PKCS#8 RSA key, as legacy); Kafka and auth-svc admins lookup integration; real-broker topic guard; dashboards/alerts selecting `http_requests_total{path="other"}` or Go runtime metrics.

### Deployment and rollback

* Overlay `rust-services/notification-svc/deploy/docker-compose.rust.yml` (+ `docker-compose.rust.d/notification-svc.yml`); image `.../notification-svc-rust:${IMAGE_TAG:-dev}`; opt-in only; drained rather than recreated one by one.
* Env names: `AUTH_INTERNAL_TOKEN`, `WEB_ORIGIN`, `IMAGE_TAG`, `MIGRATIONS_DIR`, `TB_ENV`, FCM settings (optional/fail-loud as legacy), Kafka security variables.
* Rollback = Go image (same migrations/ledger/lock key; consumer group `notification-svc`). Before cutover confirm the production `notification` DB role is not SUPERUSER/BYPASSRLS (or set the policy to `Warn` in `db_config`).

### Open shared-crate requests and blockers

From the merged `notification-svc/REQUESTS.md` (2026-11-25; none recorded as applied):

1. `bliss-outbox`: `OutboxTx::insert` has no `org_id`; notification-svc's `outbox` has an `org_id` column (migration 003) that the org purge depends on, so it inserts through its own SQL (`Repository::enqueue_outbox`); an `insert_with_org` would let it use the shared crate. **Open.**
2. `bliss-http-metrics::go`: legacy unmatched-route label `other` and raw method vs `unmatched` and bounded method; optional parameter. **Open, low.**
3. `bliss-auth` Go flavour (optional): legacy `jwtauth` accepts a token without `iat` and answers every token failure as 401 `invalid token`; `bliss-auth` still requires `iat` and `sub`. **Open, optional.**
4. `bliss-observability`: switch to `Logger::slog` if Go `slog` lines are wanted (not done). **Open.**
5. New crates: none (`chrono`/`time` unused, D-C1 open; no `serde` derive, JSON by hand; no `rsa` (ring signs); no `regex`, `tower-http`).
6. Questions: authz metric label (above); privileged DB role (above); metrics outermost vs legacy order; single outbox drainer (advisory lock `taskboard:notification:outbox-drain`); consumer failure handling (in-process seek-back vs process stop) — confirm; `GET` implies `HEAD`.
7. Lock edit done; dependency list is in `rust-services/notification-svc/Cargo.toml` (`ring 0.17` signs the FCM RS256 JWT and provides SHA-1 for legacy v5 dedup ids; dev `http-body-util`, `tower`).

### Known risks

* Dedup-id compatibility with Go (`uuid.NewSHA1`, v5 derivation) unverified; wrong ids would re-notify on redelivery.
* Cross-organisation recipient reads and token reassignment are legacy behaviour pending D-02.
* Single outbox drainer lowers publish parallelism; dashboards keyed on `path="other"` break.
* FCM RS256 service-account signing untested against a real project.

#### Audit findings (2026-11-24)

10 findings (F-notif-01..10). **Closed 2:** F-notif-08 (`ring` RSA signing compiled in the 2026-11-25 gates; a real FCM project is still untested), F-notif-09 (single outbox drainer by advisory lock: informational). **Already in Known risks (by ID):** F-notif-01 Medium (cross-org recipient reads, device-token reassignment, no RLS: D-02b), F-notif-07 Low (UUIDv5 dedup id: the test in `consumer.rs` asserts shape only, no Go reference vector). **Open or Unknown:**

* **F-notif-02 Medium. Open.** In-process seek-back replaces the legacy process restart and offsets commit with `CommitMode::Async` (`consumer.rs`, `bliss-kafka/consumer.rs`); a lost commit is invisible and seek-back is untested against a broker.
* **F-notif-03 Medium. Open.** No `ReadHeaderTimeout`, no panic recoverer, no OTel spans (`api.rs` header).
* **F-notif-04 Medium. Open (cutover).** The prod compose healthcheck uses `wget` (notification block); the Rust image has none (`/app/notification-svc healthcheck`).
* **F-notif-05 Low. Open.** The shared runner re-runs a changed applied migration (same as F-MSG-12).
* **F-notif-06 Low. Open.** `bliss-auth` also requires `iat` and `sub` and rejects any `aud`, which Go `jwtauth` did not (BW2-03, JWT `aud`); real tokens carry `iat` and no `aud`.
* **F-notif-10 Info. Open (preserved).** CORS allows `Origin: null`, `app://*`, `file://*` with credentials (bearer auth, no cookies).

---

## region-bridge

Go; **no Rust implementation exists**. Legacy `services/region-bridge/` (Go, 2,767 lines, two `_test.go` files, tree check 2026-12-04): a per-region sidecar that replicates an explicit list of Kafka topics between regions over NATS JetStream instead of MirrorMaker2. This section is the analysis (2026-11-23, nothing built or run) plus the migrate-versus-retire disposition packet (2026-11-19).

```
local Kafka --(export, group "region-bridge")--> JetStream EVENTS_OUT_<REGION> (subjects evt.<region>.<topic>)
local Kafka <--(import, durable "bridge-import-<region>")-- EVENTS_IN_<REGION> (no subjects; sources = peers' EVENTS_OUT_*)
```

Kafka stays the in-region bus; no other service knows the bridge exists. The only topic bridged by default is `routing.events.v1` (cross-site routing directory: `routing.upserted`, `routing.revoked`, `site.capacity.reported`; produced/consumed by auth-svc). Business topics (`messaging.events.v1`, `task.events.v1`, `notification.events.v1`, `auth.events`) are refused by `internal/config/config.go`.

### Status & evidence class

* **Not implemented.** `rust-services/region-bridge/` does not exist and is not a workspace member (tree check 2026-12-04). Analysis only; no tests written or run.
* **Retirement status: NOT retired; no retirement approval exists.** The disposition packet (2026-11-19) and the OWNER_DECISIONS_REGISTER row "Region-bridge: migrate or retire" are `_open_`. MIGRATION_STATUS.md (section 10) records the owner decision of 2026-11-28: **do not retire; investigate**. Tree check 2026-12-04 confirms the Go code is still fully present: `services/region-bridge/` (`cmd/bridge`, `internal/{bridge,config,health,loop,metrics,streams}`), `Jenkinsfile` still builds the image (entry at line ~167, `go vet`/`go test`), compose profile `crossregion` in `docker-compose.yml`, overlay `docker-compose.crossregion.yml`; `docker-compose.prod.yml` has no `region-bridge`/`nats` service. Retirement checklist and the read-only checker `scripts/ops/region-bridge-dependency-check.sh` are in MIGRATION_STATUS.md section 10 (checker found nothing on this VM; the other host, `communication.rnrtechs.com`, is unverified). Status: **Blocked** (neither migrated nor retired); only region-bridge is blocked by this decision.
* **Production use: not evidenced.** Every repository artefact says opt-in and undeployed (table below); the repo cannot prove the negative for any host other than the audited one.

### What is implemented

Nothing in Rust. Legacy behaviour a port must preserve (all from reading the Go source, cited by the 2026-11-23 analysis):

| Area | Behaviour |
|---|---|
| Layout | `cmd/bridge/main.go` (wiring; NATS unlimited reconnect 2 s wait + 500 ms-2 s jitter; `streams.Provision` 30 s, fatal; 20 s graceful stop), `internal/config` (350 lines, fail-fast), `internal/loop/guard.go` (pure cycle guard), `internal/streams/provision.go`, `internal/bridge/{export,import,headers}.go`, `internal/health`, `internal/metrics` (8 collectors). Deps: nats.go v1.53.1, segmentio/kafka-go v0.4.48, shared `backoff`, shared `kafkaauth`. |
| Export (Kafka to JetStream) | One goroutine + one `kafka.Reader` per topic (group `BRIDGE_KAFKA_GROUP`, explicit commits, `MinBytes 1`, `MaxBytes 10 MiB`); batch fill up to `BatchSize` with 25 ms linger. `ExportDecision`: no `X-Origin-Region` -> forward; origin == local -> Reject (`rejected_total{export,returned}`, dead-letter; with DLQ disabled the topic parks forever, log "topic blocked"); foreign origin -> skip. Forward: subject `evt.<region>.<topic>`, payload byte for byte, headers `X-Origin-Region`, `X-Bridge-Hops=1`, `X-Kafka-Topic`, `X-Kafka-Key`, `Nats-Msg-Id=<topic>-<partition>-<offset>`, verbatim `traceparent`/`tracestate`/`baggage`. `PublishMsgAsync` with bounded window, 30 s ack deadline, retry in place with `backoff.Default` (250 ms base, 30 s cap, full jitter) up to 60 attempts (~20 min), only unacked resent. Commit only after the whole batch is published/skipped/dead-lettered (commit failure = warning; dedupe window absorbs a re-bridge). DLQ record = original headers + `X-Bridge-Reject-Reason`, `X-Bridge-Source-Topic`, `X-Bridge-Region`; 10 s write; failure logs "event is lost". |
| Import (JetStream to Kafka) | Runs only if `BRIDGE_PEER_REGIONS` non-empty. Pull consumer `Fetch(BatchSize, 5 s)`; replicas share one durable. `classify`: no origin -> reject; origin == local -> `returned`; hops > 1 -> `hop-limit`; empty `X-Kafka-Topic` -> `no-topic` (never guessed from subject); topic not in `BRIDGE_TOPICS` -> `unknown-topic`; `NumDelivered > redeliveryLimit` (8 with DLQ, 63 without) -> dead-letter `redelivery-exhausted`. Rejects are `Term`-ed. Accepted: same topic name, key = `X-Kafka-Key`, headers `X-Origin-Region`, `X-Bridge-Hops`, `X-Event-Id` (= `Nats-Msg-Id`, i.e. origin Kafka coordinates, not the payload `eventId`), trace headers. One `WriteMessages` per batch (30 s; `acks=all`, kafka-go `Hash` balancer, no auto topic creation, batch timeout 10 ms, 1 MiB); failure NAKs the batch with `backoff.Default.Delay(1)`; `pending_messages` gauge refreshed every 15 s. |
| Loop prevention (3 layers) | (1) Structural: outbound stream captures only `evt.<region>.>`; inbound stream has no subjects and sources only peers' outbound streams (`FilterSubject evt.<peer>.>`); `streams.AssertCannotLoop` re-reads the stream and refuses to start if it has subjects, sources itself, or sources any `EVENTS_IN_*`. (2) `X-Origin-Region` stamp. (3) `X-Bridge-Hops` with `MaxHops = 1`; malformed/negative read as `MaxHops+1`; import consumer `FilterSubjects` exclude local subjects. Config also refuses a region in its own peer list and a DLQ topic that is also in `BRIDGE_TOPICS`. |
| JetStream contract | `EVENTS_OUT_<UPPER(region)>` (hyphen -> underscore): subjects `evt.<region>.>`, Limits retention, file storage, R=`BRIDGE_STREAM_REPLICAS`, `Duplicates=BRIDGE_DEDUPE_WINDOW`, max age/bytes, S2 compression, `Placement{Cluster: region}` (so `BRIDGE_REGION` must equal the NATS cluster name, `infra/nats/region-a.conf:89`), `DiscardOld`. `EVENTS_IN_<UPPER(region)>`: no subjects; one `StreamSource{Name: EVENTS_OUT_<PEER>, FilterSubject: evt.<peer>.>, optional External.APIPrefix}` per peer. Streams are updated in place (`CreateOrUpdateStream`), so a port must produce an identical config. Durable consumer `bridge-import-<region>`: `AckExplicit`, `DeliverAll`, `ReplayInstant`, `MaxDeliver=64`, `AckWait=2m`, server `BackOff [1s,5s,15s,1m]`. |
| Health / metrics | `/healthz` always 200; `/readyz` 503 on NATS disconnected, Kafka unreachable (no report yet = unreachable), import stall (`ImportEnabled && (pending>0 \|\| faulting) && sinceProgress > StallAfter`) or export stall (per topic); `/status` JSON (`natsConnected`, `kafkaReachable`, `enabled`, `lastSuccess`, `lastError`, `pendingImport`, `uptimeSeconds`); `/metrics`. Series: `region_bridge_{bridged,skipped,rejected,failures,dlq}_total`, `_last_success_timestamp_seconds{direction}`, `_pending_messages`, `_enabled{direction}`. No `region_bridge_*` alert rules or dashboards exist in `infra/observability`. |

Environment variables (name = default): `BRIDGE_REGION` (required; `^[a-z0-9-]{1,32}$`, must equal auth-svc `SITE_ID`), `BRIDGE_PEER_REGIONS` (empty = export only), `KAFKA_BROKERS` (`kafka:9092`), `BRIDGE_TOPICS` (`routing.events.v1`), `BRIDGE_DLQ_TOPIC` (`region-bridge-dlq`; set-but-empty disables dead-lettering), `BRIDGE_KAFKA_GROUP` (`region-bridge`), `NATS_URL` (`nats://nats:4222`), `NATS_CREDENTIALS`, `NATS_TLS_CA`/`NATS_TLS_CERT`/`NATS_TLS_KEY` (cert and key together), `BRIDGE_PEER_API_PREFIXES` (`peer=prefix,...`; malformed entries silently skipped), `BRIDGE_EXPORT_ENABLED`/`BRIDGE_IMPORT_ENABLED` (true), `BRIDGE_BATCH_SIZE` (256; 1..10000), `BRIDGE_MAX_ACK_PENDING` (2048; >= batch size), `BRIDGE_PUBLISH_WINDOW` (512), `BRIDGE_STREAM_MAX_AGE` (24h), `BRIDGE_STREAM_MAX_GB` (32; >= 1), `BRIDGE_STREAM_REPLICAS` (3; 1..5), `BRIDGE_DEDUPE_WINDOW` (2h), `BRIDGE_STALL_AFTER` (2m), `BRIDGE_HTTP_ADDR` (`:8080`), `LOG_LEVEL` (only `debug` recognised), plus the shared kafkaauth set (`KAFKA_SECURITY_PROTOCOL`, `KAFKA_SASL_USERNAME`/`PASSWORD`/`MECHANISM`, `KAFKA_SSL_CA_LOCATION`; already reproduced by `bliss-kafka::security`). Hard-coded: `MaxHops=1`, `maxPublishAttempts=60`, `batchLinger=25ms`, `ackTimeout=30s`, `maxRedeliveries=8`, fetch wait 5 s, pending refresh 15 s, HTTP server timeouts 5/15/15/60 s.

**Deployment evidence (read-only, 2026-11-23; the repository is the only evidence):** `docker-compose.prod.yml` has no `region-bridge`, `nats`, `BRIDGE_*`, `SITE_ID` or `SITE_ENDPOINT*` and never did (git history); `docker-compose.yml` has `nats` + `region-bridge` under profile `crossregion` (loopback ports only, `REGION_BRIDGE_PORT` 8009); `docker-compose.crossregion.yml` is an opt-in overlay (3-node TLS+auth JetStream cluster + bridge; header: "deliberately not part of the running production stack"; `BRIDGE_PEER_REGIONS` default empty); `docker-compose.crossregion-gateway.yml` (publishes gateway port 7222) and the `-b` twin are referenced by docs but **absent** (re-checked 2026-12-04), so peers cannot reach a gateway from this repo's config; `infra/nats/*.conf`, `scripts/render-nats-conf.sh`, `infra/host/nats-gateway-allowlist.sh` exist with no evidence of use; `.env.prod.example` cross-region block is commented out; `infra/kafka/create-topics.sh` creates `routing.events.v1` (compacted) and `region-bridge-dlq` unconditionally (prod `kafka-init`): the only production touch, topics with no bridge; auth-svc's routing consumer is not started in prod (needs `SITE_ENDPOINT_MAP`) while its capacity reporter produces ~2.9k `site.capacity.reported` events/day (found 2026-11-05) and alert `KafkaConsumerLagHigh` excludes `auth-routing-*` as dormant; the 2026-11 audit (`docs/PERFORMANCE_REMEDIATION_STATUS.md`) found no container per `docker ps`; CI only: `Jenkinsfile` build + `go vet/test`, `ci.yml` govulncheck, dependabot; no Caddy route, scrape job, dashboard or alert; `docs/CROSS-REGION.md` records a 2026-08-24 test of two simulated 3-node regions on one host and treats "activating a real second region" (provision host 2) as not yet done.

### Deliberate and unavoidable differences from legacy

None (no Rust code). Contract discrepancies to carry into any port: (a) `docs/CROSS-REGION.md` section 4 says the message id is the event's `event_id` (UUIDv7); the code uses `<topic>-<partition>-<offset>` (`export.go:375`). **The code wins**; a port must match the code, and the `X-Event-Id` on imported records is the origin coordinates string. Consumers dedupe on payload `eventId` (auth-svc `routing/events.py`, `occurredAt` version rule), unaffected. (b) README and CROSS-REGION section 10 claim tests for the cycle guard, topology, config and `NATS_TEST_URL` integration tests; only `import_test.go` (306 lines) and `health_test.go` (104) exist (tree 2026-12-04: 2 test files), so those claims are unreproducible.

### Not implemented / 501 paths and why

Everything. Needs (none available): a NATS JetStream client (`rust-services/Cargo.lock` has no `async-nats`/`nats*`; a new reviewed dependency, e.g. `async-nats` with `jetstream` + rustls, plus `deny.toml` review); required features: async publish with ack futures and bounded pending window, `Nats-Msg-Id` dedupe, `CreateOrUpdateStream` with sources/placement/compression/duplicates, pull consumer with `FetchMaxWait`, ack/nak-with-delay/term, `Info().NumPending`, creds file, client-cert TLS, unlimited reconnect with state callbacks, JetStream API prefix. Existing crates cover the rest: `bliss-kafka` consumer (`recv_batch`, `commit_offset`) and producer (`publish_with_headers`, constructed per topic, so one lazily built producer per bridged topic plus DLQ), `bliss-kafka::security`, `bliss-kafka::retry` (confirm backoff formula), `bliss-observability`/`bliss-http-metrics`/`bliss-config`/`bliss-error`; the eight metrics and four endpoints would be new code. Go and Rust bridges cannot both run in one region (duplicates), so cutover must be region-wide with Go kept for rollback.

### Owner decisions outstanding

**Region-bridge: migrate or retire** (register row, `_open_`; MIGRATION_STATUS 2026-11-28 "do not retire; investigate"). Disposition recommendation (unchanged): do not retire or start a port until active use is verified read-only.

| Evidence/choice | Recommendation |
|---|---|
| Peer mesh active and `routing.events.v1` required | **Migrate** after capturing stream, ordering, loop, retry, DLQ, TLS and offset contracts; needs a Rust NATS client and real two-region validation |
| No production bridge/peers/traffic and owner confirms no planned use | **Retire** only through an approved change removing profile/overlay, NATS gateway exposure, credentials/ACLs, monitoring, topic ownership |
| Evidence incomplete or conflicting | **Keep the Go path, gate open**; do not infer retirement from the absent base compose service |

Owner must verify (read-only, by an authorised deployment owner; nothing was queried): (1) any `region-bridge`/`nats-*` container or task on any host, any use of the crossregion overlay or an out-of-repo gateway file; (2) `BRIDGE_PEER_REGIONS`/`SITE_ENDPOINT_MAP`/`PLACEMENT_CANDIDATES` in any `.env.prod`; (3) Kafka group `region-bridge`, `auth-routing-*` offsets, `routing.events.v1`/`region-bridge-dlq` counts, any record with `X-Origin-Region`; (4) port 7222 published or allow-listed (`nats-gateway-allowlist.sh`); (5) whether a second site is planned (scope: routing directory only). The bridge must stay restricted to routing-directory data; never expand it to tenant business events.

### Verification run

None. No test, build or infrastructure query was run for Rust. Go-side: only the two test files above exist. If migrating, acceptance (all future): two independent Kafka + JetStream clusters, real TLS/auth, export/import, loop prevention incl. `returned` rejection, per-key ordering, duplicates and dedupe window, crash/restart, rebalance/offset recovery, peer outage/recovery, poison to DLQ, bounded backpressure, Go/Rust differential on exact NATS headers and Kafka records, byte-for-byte equality of provisioned stream/consumer configs; preserve at-least-once (never claim exactly-once).

### Deployment and rollback

No Rust artefact. Go rollback path is the existing stack. Retirement plan (draft, MIGRATION_STATUS section 10; execute only after a signed decision): record decision; one commit removing the Jenkins entries and the `nats`/`region-bridge` compose entries, archiving the crossregion overlays, `infra/nats/` and NATS scripts; keep `services/region-bridge/` one release cycle with a `RETIRED.md` pointer; keep `region-bridge-dlq` in `create-topics.sh` until verified empty; rollback = revert the commit. Never delete a topic on the production broker as part of this.

### Open shared-crate requests and blockers

Blocked on the owner decision above; a NATS client crate approval and lock entries; a two-cluster Kafka + JetStream acceptance environment.

### Known risks

* Export with DLQ disabled and a `Reject` parks the topic forever (log-only signal); DLQ write failure loses the event; a peer down longer than `BRIDGE_STREAM_MAX_AGE`/`MAX_GB` discards backlog (`DiscardOld`); partial-batch retry on export can reorder a record (consumers sort by `seq`/`occurredAt`).
* NATS client TLS/creds optional in the binary; prod overlay supplies `NATS_TLS_*` and relies on server-side cluster/gateway auth; no application-level peer auth.
* `Placement.Cluster = region` couples `BRIDGE_REGION` to the NATS cluster name.
* Retiring it requires a decision on the whole multi-site feature set (auth-svc routing package, `routing_directory` table, placement, capacity reporter); `routing.events.v1` and `region-bridge-dlq` exist in prod Kafka and must be cleaned up deliberately.

#### Audit findings (2026-11-24)

4 findings (F-region-bridge-01..04); audited class NOT_IMPLEMENTED (blocked), explicitly not RETIREMENT_PENDING, and `Cargo.lock` has no NATS crate. **Closed 1:** F-region-bridge-01 (no Rust code, by design). **Open 3**, the first reflected in Known risks and the owner decision (do not retire; investigate; MIGRATION_STATUS.md section 10):

* **F-region-bridge-02 Medium, ops. Open.** `routing.events.v1` and `region-bridge-dlq` exist in production Kafka (`infra/kafka/create-topics.sh`) with the auth-svc capacity reporter producing about 2.9k events/day and no consumer; retirement must also settle topic clean-up and the multi-site auth feature set. Not in any audited production compose file (`docker-compose.prod.yml` has no `region-bridge`/`nats`; opt-in overlay `docker-compose.crossregion.yml`); "not deployed" is true for audited compose files only.
* **F-region-bridge-03 Low. Open (DOC-ONLY).** Documented guard/topology/config and `NATS_TEST_URL` tests and `region_bridge_*` alerts/dashboards do not exist; only the two Go test files were verified.
* **F-region-bridge-04 Low. Open (DOC-ONLY).** `docs/CROSS-REGION.md` section 4 says the NATS message id is the payload `event_id`; the code uses `<topic>-<partition>-<offset>`; a port must follow the code.

---

## sticky-relay

Go to Rust. Legacy `services/sticky-relay` (Go). A single-replica background sweeper: every `SWEEP_INTERVAL_S` (60 s) it calls sticky-svc `GET /internal/pins/undelivered` (header `X-Internal-Token`), groups open undelivered pins per (org, person) and publishes one `sticky.refresh` event per person to `task.events.v1`. sticky-svc claims returned rows (increments `delivery_attempts`), so nudges whose publish failed are kept in memory and re-sent before anything new is claimed. Serves `/healthz` and `/metrics` on port 8010. No database, no Redis. Rust: `rust-services/sticky-relay/` (10 `src` files, 1,569 lines, ~17 inline `#[test]`, plus `tests/{legacy_parity,sweep_loop}.rs`, tree check 2026-12-04; modules `config sweep pins emit relay metrics health gotime`). Shared crates: `bliss-config`, `bliss-observability`, `bliss-kafka`, `bliss-error`.

### Status & evidence class

* **Implemented / verified (differential scope only).** Parity-validated 2026-11-18 in an isolated environment (build host, throwaway `--internal` containers; production untouched); per MIGRATION_STATUS.md the whole-service differential was repeated 2026-11-27 (26/26 identical vs the real Go relay `63ecf26b` on a real Kafka, Rust image `-rust:3d28c0ce`) with the peer a **scripted** sticky-svc. Not shadow-validated, no canary or cutover.
* **Conflict, kept as labelled:** the 2026-11-26 status says the Rust image runs in production as `task-board/sticky-relay-rust:3d28c0ce` (`docker ps`, 2026-11-26) and that the 2026-11-25 remediation report calls no service parity-validated; `sticky-relay` is in `RUST_DEFAULT_SERVICES` (Makefile, 2026-12-04). The source's own line "legacy Go remains the system of record" is superseded by that. The source's claim that parity was "revalidated after the Kafka-client replacement" is **not supported** by the later audit (B1 below): the evidence directories do not record the Kafka client. Treat deployment as "configured and (per 2026-11-26 `docker ps`) running", production verification as **Unknown**.
* Evidence: `docs/migration/rust/evidence/sticky-relay/{system-parity-plain,system-parity-outage}/` plus Go-oracle goldens.

### What is implemented

| Item | Where |
|---|---|
| Service | `rust-services/sticky-relay/` |
| Image | `Dockerfile` (+ `Dockerfile.dockerignore`), pinned bases, `--locked`; Debian-slim + `ca-certificates` |
| Overlay | `deploy/docker-compose.rust.yml` (also `docker-compose.rust.d/sticky-relay.yml`); changes only the `sticky-relay` service |
| Parity harness | `tests/parity/{run-system-parity.sh, mock_sticky_svc.py, compare_system.py}` |
| Oracles | `tests/{gen_relay_goldens.sh, oracle_go/}` run the real legacy Go packages; `bliss-kafka/tests/gen_kafkaauth_matrix.py` and `bliss-config/tests/gen_go_matrix.py` run the real legacy binary |

Healthcheck: `/app/sticky-relay healthcheck` (the Go image's `wget` is absent); the overlay replaces the compose healthcheck. Kafka client `rust-rdkafka` (ADR-06), no compression, client id `sticky-relay`, explicit kafka-go partition assignment (kafka-go `Hash`, correct for this service because its legacy producer is kafka-go), 10 s send timeout inside the 30 s sweep bound.

### Deliberate and unavoidable differences from legacy

1. Error wording inside diagnostics (JSON syntax errors, connection/DNS errors, library text); status errors (`sticky-svc returned N: ...`) are byte-identical; log event/field names and order identical.
2. New WARN log `config_value_ignored` when a numeric variable is unusable and the default is used (Go ignored silently).
3. No redirect following on the sticky-svc call (the internal token must not follow a redirect).
4. `SWEEP_INTERVAL_S`/`STALE_AFTER_S` above 9,223,372,036 fall back to the default (Go wraps negative; `time.NewTicker` panics).
5. `-0` as `deliveryAttempts` and lone-surrogate escapes: serde vs Go JSON edge cases; sticky-svc emits neither.
6. Go `ServeMux` path-cleaning redirects (`//healthz`) not replicated.
7. Timestamps always UTC `Z` (Go prints local offset; containers run UTC).
8. Kafka client changed (above); healthcheck subcommand (above).
9. Footprint: Rust is not smaller. Idle with prod limits (128 MB, 0.25 CPU): **10.7 MiB RSS vs 4.4 MiB** Go; image **131 MB vs 30 MB**.

Differential testing found and fixed: Go `strings.ToUpper("ß")` stays `ß` (Rust `SS`); a directory as `KAFKA_SSL_CA_LOCATION` reads `read /ca: is a directory`; Go prints one U+FFFD per invalid byte when a snippet is cut mid-character; Go `time.Parse(RFC3339)` accepts a one-digit hour, `,` fraction separator and `+24:60` offset and rejects leap seconds; the original `rskafka` client could retry a refused connection/rejected credential forever (replaced by `rust-rdkafka`); hyper lower-cases header names (needed `title_case_headers`); a `select!` coin flip between cancellation and work (now biased like a Go context); `bliss-observability` float formatting rounds an exact tie up where Python/Go round to even.

### Not implemented / 501 paths and why

Not proven (none is a missing feature): TLS and `SASL_SSL` against a real broker (config and refusals verified vs the legacy binary, no handshake); a shadow `DRY_RUN` cycle in production; GitHub CI (`.github/workflows/rust-services.yml` job never executed on GitHub). Performance under load not applicable (no request traffic).

### Owner decisions outstanding

None attached. The promotion gate (`PARITY_VALIDATED` to `SHADOW_VALIDATED` to `CUTOVER_COMPLETE`) needs a human to run the dry cycle and read its log.

### Verification run

| Claim | Result | How |
|---|---|---|
| Planner (`sweep.Plan`) | **313 pin pages**, 0 differences | `tools/dev/cargo.sh test -p sticky-relay --test legacy_parity` vs real Go goldens |
| `sticky.refresh` bytes (key order, HTML escaping, ms-truncated `occurredAt`, 64-bit counts) | **9 batches / 56 events**, 0 differences | same, vs real `emit.Messages` |
| Kafka partition vs kafka-go `Hash` (segmentio v0.4.48) | **1,612 keys x 21 partition counts = 33,852 placements**, 0 differences | same |
| `openedAt` acceptance vs Go `time.Parse(RFC3339)` | **1,560 strings** (111 accepted), 0 differences | same |
| HTTP client behaviour (request shape, status errors, 512-byte snippet, decode, per-row skip) | **42 scripted responses** (22 ok / 20 error), 0 differences | same, vs real `pins.Client` |
| Config parsing | **85 environments** (69 values + 16 log levels) | `bliss-config` `go_sticky_relay_config_matrix` vs real binary |
| Kafka security config | **179 environments** (70 accepted / 109 refused, identical text) | `bliss-kafka` `kafkaauth_matrix` vs real binary |
| Sweep failure handling | 9 tests incl. claimed nudges survive a Kafka outage and go out before anything new is claimed; 30 s bound; cancellation | `tests/sweep_loop.rs` |
| Producer vs real broker | 9 tests: 400 messages over 6 partitions in per-key order; SASL PLAIN/SCRAM-256/SCRAM-512; wrong password rejected; unreachable broker/unknown topic fail | `bliss-kafka/tests/run-broker-tests.sh` (Kafka 3.9.0 KRaft) |
| Old vs new, whole service | **26/26** checks: 46 identical records (partition, key, value, per-partition order), identical sticky-svc requests, log events and field order, `/metrics` series and `# HELP/# TYPE`, `/healthz`, 404, HEAD, POST | `SCENARIO=plain tests/parity/run-system-parity.sh`; evidence `system-parity-plain/` |
| Old vs new under Kafka outage | **9/9**: Kafka stopped while a page was claimed; both keep the nudges and deliver exactly once after restart (10/10 records, no loss/dupes), health stayed 200 | `SCENARIO=outage ...`; `system-parity-outage/` |

Mutation checks (deliberately broken implementations must fail): negated-vs-clamped partition, masked hash, `<` vs `<=` at the nudge cap, no HTML escaping, one-digit hour, tightened zone limits, one replacement char per sequence, different NUL separator; all caught.

### Deployment and rollback

```bash
# [WRITE] first deploy: one dry cycle (logs what would be nudged, publishes nothing)
DRY_RUN=true docker compose -f docker-compose.prod.yml -f rust-services/sticky-relay/deploy/docker-compose.rust.yml up -d --build sticky-relay
# [WRITE] rollback: the same command without the overlay (the Go image stays built and tagged)
docker compose -f docker-compose.prod.yml up -d sticky-relay
```

Exactly one sweeper may run at a time (two would not corrupt anything, since sticky-svc claims rows, but would halve the effective backoff). In practice use `make prod-deploy` / `make prod-fallback`. Neither command above was run against production by the source's authors.

### Open shared-crate requests and blockers

None specific. Note the shared `bliss-kafka` producer default is kafka-go `Hash`: exactly right for sticky-relay (B5 below); do not change the crate default without keeping sticky-relay on `Hash`.

### Known risks

**Gap audit, 2026-11-23 (read-only; moved here from the doc-converter section where the combined audit was first recorded).** Scope: `services/sticky-relay` (Go) vs `rust-services/sticky-relay`. Planner, event JSON bytes, backoff ladder, pending-nudge retention, 30 s sweep bound, first tick one interval after start, health/metrics endpoints, config and Kafka security parsing are covered by oracle goldens and whole-service parity. Remaining items:

* **B1 (important):** the producer moved from `rskafka` to `rust-rdkafka` after the parity run; whole-service runs (26/26 plain, 9/9 outage) are described as re-run but the evidence directories hold only `report.txt` and logs that do not record the Kafka client, version, librdkafka version or commit; the shared `bliss-kafka` producer changed again afterwards (`producer.rs`, `consumer.rs` `with_offset_reset`, `partitioner.rs`). Re-run both scenarios against the current crate and store the producer config (`client.id`, acks, idempotence, librdkafka version) with the evidence.
* **B2 (medium):** the idempotent producer is new behaviour: kafka-go `Writer` used `RequiredAcks=All`, `BatchTimeout=50ms`, no idempotence; the shared `Producer` sets `enable.idempotence=true`, `acks=all`, `message.timeout.ms=10000`, `compression.type=none`. Without the **`IDEMPOTENT_WRITE` ACL** for the relay principal, producing fails where legacy worked; check production ACLs before cutover (the plaintext parity broker had none).
* **B3 (low):** both can re-send already-accepted messages after partial failure (duplicate nudge, harmless: "safe to lose and safe to repeat"); `bounded()` drops the publish future at the 30 s deadline/shutdown while librdkafka may still deliver.
* **B4 (info):** Rust has a 10 s send timeout inside the 30 s sweep bound; kafka-go retries until the context deadline; a transient 10-30 s broker stall fails the sweep in Rust and succeeds late in Go; nudges stay `pending` either way.
* **B5:** the legacy producer is kafka-go `Hash`, exactly the shared crate default; the same default is WRONG for Python/aiokafka producers (murmur2).
* **B6:** known deliberate differences already documented (above): error wording, `config_value_ignored`, no redirects, UTC timestamps, `//healthz` cleaning, footprint.
* **B7:** not proven: TLS/`SASL_SSL` against a real broker, shadow `DRY_RUN` cycle in production, GitHub CI.

#### Audit findings (2026-11-24)

6 findings (F-SR-01..06). **Closed 3:** F-SR-01 (the `PARITY_VALIDATED` label was stale: parity rerun 26/26 on 2026-11-27 with relay `63ecf26b` vs `-rust:3d28c0ce` on rdkafka; the peer was a scripted sticky-svc), F-SR-03 (blocking metadata fetch per publish: cached partition count and `spawn_blocking` in `bliss-kafka/producer.rs`), F-SR-06 (image 131 MB vs 30 MB, 10.7 vs 4.4 MiB idle: informational). **Open 3, all already in Known risks (no new item):**

* **F-SR-02 Medium = B2.** The idempotent producer is new vs kafka-go; the `IDEMPOTENT_WRITE`/WRITE ACL on the production broker is unverified.
* **F-SR-04 Low = B3.** `bounded()` (`src/relay.rs`) drops the publish future at the 30 s deadline; a duplicate nudge is possible and harmless.
* **F-SR-05 Low = B7.** TLS/SASL_SSL against a real broker, a shadow `DRY_RUN` cycle and GitHub CI have not been run.

---

## sticky-svc

Python/FastAPI to Rust (legacy is Python, not Go). Legacy `services/sticky-svc` (`app/routes`, `app/transitions.py`, migrations `001_init.sql` to `005_outbox.sql`, 36 Python modules/tests). Rust: `rust-services/sticky-svc/` (12 `src` files, 3,515 lines, ~23 inline tests; `tests/{kafka,postgres,redis}.rs`, runners `run-{kafka,postgres,redis}-tests.sh`, `tests/differential/`, tree check 2026-12-04). Reuses `bliss-auth`, `bliss-authz`, `bliss-db`, `bliss-error`, `bliss-internal-auth`, `bliss-kafka` (`rust-rdkafka`), `bliss-outbox`, `bliss-redis`, `bliss-http-metrics`, `bliss-observability`; `bliss_db::migrate::run_with_lock_key` keeps the legacy advisory key `taskboard:sticky:migrations` (the generic key must not be used); `bliss_outbox::OutboxTx` takes the caller's `PgConnection`.

### Status & evidence class

* **Implemented / unverified.** The source document's status line is `IMPLEMENTATION_IN_PROGRESS` (as of 2026-11-18, with later source-only passes 2026-11-20 and 2026-11-23); it must not be marked `PARITY_VALIDATED`, `CI_VALIDATED` or `MIGRATED`. The workspace compiled in the 2026-11-25 gates; the 2026-11-23 files (`http_size.rs`, `trace.rs`, `docs.rs`, `structlog_layer.rs`, edits to `app.rs`, `middleware.rs`, `workers.rs`, `domain.rs`, `config.rs`, `main.rs`, `lib.rs`) were written without a compiler, and the evidence table below predates them.
* Per MIGRATION_STATUS.md (not a source of this section): HTTP contract matrix DIFF-REAL 17 PASS + 1 DIFF (`invalid_org`, an artifact of an older legacy image); PG/Redis/Kafka runners pass; in `RUST_DEFAULT_SERVICES`; deployment column "Rust (health only)" (MIGRATION_STATUS.md: container health checks are the only production evidence, not a completed migration); D-06 and F-SS-01 (guard ordering) open. Production verification **Unknown**.
* Tree wins: the source says no Redis integration test and no differential suite exist; the tree now has `tests/redis.rs`, `tests/kafka.rs` and `tests/differential/` (whether re-run since is not recorded here).

### What is implemented

| Capability | Rust |
|---|---|
| `GET /healthz` `{"status":"ok","version":IMAGE_TAG or "dev"}`; `GET /readyz` (3 s `SELECT 1`, 503 envelope); `GET /metrics` | `app.rs` |
| `GET /sticky/pins` (bearer + authz-version guard; org RLS first; PINNED by default, `includeUnpinned`; limit 1-100, offset >= 0; order `(opened_at, task_id)`) | `app.rs::list_pins` |
| `POST /sticky/pins/{task_id}/ack-delivery` (idempotent 204; caller's open row; `last_delivered_at`) | `ack_delivery` |
| `PUT` / `DELETE /sticky/pins/{task_id}` (target-state PINNED / UNPINNED; locked read-modify-write; 404 not caller's, 409 closed; state change + outbox row in one tx; DELETE idempotent, never closes lifecycle) | `pin_task`, `unpin_task` |
| `GET /internal/pins/undelivered` (constant-time service token via `bliss-internal-auth`, unset token fails closed; cross-org trusted scope; bounded locking claim, increments attempts, 5m/15m/60m ladder; max 12 claims) | `undelivered` |
| Task projection: group `sticky-svc` on `task.events.v1`; `task.assigned/acknowledged/completed/ignored/left/missed/deleted`; manual commit after DB tx; `consumed_events` UUID dedup in the same tx; version-gated transitions; whole-batch seek-back on transient failure; malformed data skipped | `workers.rs`, `domain.rs` |
| Org purge: `org.deleted` on `auth.events` deletes `sticky_pins` in trusted scope, idempotent | `workers.rs` |
| Outbox publisher: 500 ms poll, advisory lock, ordered `FOR UPDATE SKIP LOCKED` batch of 100, 1 MiB cap, broker ack before `published_at`, 600-attempt quarantine, stop at first failed row | `workers.rs` + `bliss-outbox` |
| Retention: published outbox 7 d, consumed-event claims 30 d, 10k batches up to 500, 50 ms yields | `sticky-svc prune-event-tables [--dry-run]` |

Contracts: emits only `sticky.pin.changed` to `task.events.v1`, key = acting assignee UUID, JSON keys `type, eventId, orgId, occurredAt, assigneeId, taskId, pinState`. `sticky_pins` PK `(org_id, assignee_id, task_id)`; `status` and `pin_state` are separate axes; user operations never close lifecycle, only terminal task events do; assignment after a terminal close reopens and resets delivery state. RLS enabled and forced on `sticky_pins` (`app.org_id` or trusted `app.bypass_rls`); `consumed_events` and `outbox` have no org column (trusted worker scope only); startup requires a non-superuser/non-BYPASSRLS role and verifies forced RLS. Security: EdDSA, issuer `task-board`, required `sub`/`exp`/`iat`, 30 s leeway, JWKS cache/retry/breaker, Redis authz-version guard; no audience rule (legacy has none); 1 MiB body limit; request ids; security headers; CORS; user/IP buckets 600/minute, fail open on Redis error. Outbox delivery is **at least once** (broker ack then DB commit; a crash between can duplicate a stable event id).

Source-gap closures (source only): stuck-consumer gauges `kafka_consumer_oldest_inflight_event_age_seconds` / `kafka_consumer_last_commit_timestamp_seconds` via `bliss_kafka::stuck::StuckTracker` (one per consumer task outside the reconnect loop, zeroed only on deliberate shutdown, because `PythonConsumerStuckOnOneEvent` has `for: 30m`); `bliss-http-metrics` (`http_requests_total{handler,method,status}`, `http_request_duration_seconds` 0.1/0.5/1, `..._highr_seconds`, `http_requests_inprogress`; `instrument(app)` is the OUTERMOST layer so 401/429 are counted); service-local `http_request_size_bytes`/`http_response_size_bytes` (`src/http_size.rs`); ack-delivery malformed id answers 500 (legacy `str` param; PUT/DELETE keep 422); 422 `uuid_parsing` text `Input should be a valid UUID, <error>`; `updatedAt` drops a zero fraction; outbox poll errors ERROR once then every 10th at WARN; Kafka `traceparent` only when `OTEL_EXPORTER_OTLP_ENDPOINT` is set (earlier code emitted an invalid 32-digit `{:016x}` value); `/docs`, `/redoc`, `/openapi.json` only outside production (hand-written OpenAPI 3.1); Starlette-shaped 405 (`Allow`, no implicit HEAD), 404 for unknown sub-paths and 307 `redirect_slashes`; CORS preflight/`Vary: Origin`/413 drain from integrations-svc; no rate limit on unmatched routes; `includeUnpinned` accepts pydantic bool forms; consumer edge cases aligned (`org.deleted` unparsable id = DB DataError `rejected_by_db`; `statusVersion` outside int4 rejected only when a write is reached); aggregated production config validation; structlog JSON logs (`src/structlog_layer.rs`); `/metrics` type `text/plain; version=0.0.4; charset=utf-8`.

### Deliberate and unavoidable differences from legacy

* OpenTelemetry spans and OTLP export not ported (needs `opentelemetry`, `opentelemetry_sdk`, `opentelemetry-otlp` (gRPC/`tonic`), `tracing-opentelemetry`; D-I8-equivalent workspace decision).
* Rate limiter differs from slowapi (D-06 compatibility notes below); `http_rate_limited_total{service}` is Rust-only.
* `/docs/oauth2-redirect` not reproduced.
* Possibly pydantic accepts `"1.0"` for an int query (pydantic-core 2.27 `strip_decimal_zeros`); Rust rejects; unchanged pending a legacy run.
* Rust answers 401 `missing claims` for non-UUID `org_id`/`sub`.

### Not implemented / 501 paths and why

No 501 routes. Not ported: the OTel items above; `/docs/oauth2-redirect`. Never compiled since 2026-11-23: see Status.

### Owner decisions outstanding

**D-06 (rate-limit budgets and bucket compatibility), open.** Rust limiter vs `app/rate_limit.py`; items marked (L) rely on knowledge of slowapi 0.1.9/`limits`, not this repository, and must be confirmed on a disposable Redis with the legacy image before D-06 is answered:
1. Key rule identical: verified principal `user:<sub>`, else `ip:<X-Forwarded-For entry from the right skipping TRUSTED_PROXY_HOPS>`, else peer (`rate_limit_ip` in `middleware.rs`).
2. (L) slowapi's default limit is per route (bucket = key + endpoint function); Rust uses ONE counter per caller across routes: stricter for a caller using several endpoints; mixed rollout shares no counters.
3. (L) `limits` fixed window starts at the caller's first hit; Rust uses clock-aligned minute windows (`sticky-svc:ratelimit:<key>:<window>`) plus `EXPIRE 61`.
4. (L) slowapi keys look like `LIMITER/<key>/<scope>/600/1/minute`, never `sticky-svc:ratelimit:...`: buckets not shared with Python replicas.
5. slowapi sets `X-RateLimit-Limit/Remaining/Reset` and `Retry-After` on every decorated response; Rust sets the three `X-RateLimit-*` (Reset is an epoch) and `Retry-After` only on 429 (same as D-I2).
6. 429 body/headers identical (`rate_limited` envelope, `Retry-After: 60`, `X-Request-Id`). 7. Both fail open on Redis errors. 8. Neither limits unmatched routes; Rust counts a wrong-method request on a known path, legacy (L) does not count a partial route match.

Tracing question (REQUESTS Q1): keep "`traceparent` only when `OTEL_EXPORTER_OTLP_ENDPOINT` is set" (implemented) or port OTel workspace-wide? Legacy-source question (Q4): the working-copy `services/sticky-svc/app/auth.py` lacks the UUID-claim validation that the parity row says was added (the production checkout shows an uncommitted `auth.py` change); which legacy version must Rust match for invalid UUID claims? (Rust answers 401 `missing claims`.) Q3: `/docs/oauth2-redirect` needs FastAPI template text from the real image if wanted.

### Verification run

Dated 2026-11-18 unless stated (before the 2026-11-20/23 source-only passes):

| Gate | Result |
|---|---|
| Legacy Python suite | **107 passed** (isolated Python 3.13, throwaway PostgreSQL + Redis) |
| `cargo metadata` / `cargo check --workspace --locked` | PASS (18 workspace packages) |
| `cargo test --workspace --locked` | PASS 316 passed, 0 failed, 21 ignored |
| `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings` | PASS |
| sticky-svc unit tests | 10 passed |
| PostgreSQL 17 isolated (migration, forced RLS, tenant isolation, dedup, outbox rollback/locking, retention dry-run and delete; non-BYPASSRLS role) | PASS |
| Real Kafka consumer (isolated plaintext broker; ordered assignment/completion projection, consumed-event claims) | PASS on rerun (cold-start readiness window raised 60 s to 120 s) |
| Redis 7 isolated (tenant-separated keys, 600/minute, TTL, reconnect ping, bounded unreachable timeout) | PASS |
| Live FastAPI/Rust 7-scenario matrix (health, readiness, missing bearer, bounded query, 405, internal missing token, internal validation) | PASS; dynamic request ids normalised |
| JWT parity (valid, expired, bad signature, unknown kid, wrong issuer, wrong audience, missing sub, missing org, invalid org, invalid roles, member DELETE) | 11/11 matched Python vs Rust; the live Python invalid-UUID-org 500 was fixed by UUID claim validation in `app/auth.py` (but see legacy-source question) |
| Rust image | built as local `sticky-svc-rust:phase2-check`; non-production overlay validated; not run or deployed |

Acceptance matrix: API parity PASS (7 scenarios); JWT PASS; Database PASS; RLS PASS; Redis PASS; Concurrency PASS for dependencies, NOT RUN for full HTTP; **BLOCKED**: Event parity (needs normalised old-vs-new payload/header traces), Kafka reliability (rebalance, manual-commit observation, seek-back, retry/DLQ, outage, TLS/SASL unexecuted), Outbox recovery (crash points, outages, retry exhaustion), Background jobs, Observability (trace propagation, metric names/labels, lag gauges); Shadow NOT RUN; Rollback readiness PASS (Python image/migrations unchanged). A route-prefix defect found by the live differential was fixed and rebuilt but a clean normalised rerun was still required.

Remaining validation: old-vs-new HTTP/event differential incl. valid-JWT routes; HTTP pin/unpin transactions, watchdog claim/backoff, concurrent mutation, org purge in the PG suite; Redis authz revocation and distributed rate limit; Kafka rebalance/seek-back/DLQ/outage/TLS-SASL; outbox against a real broker; W3C trace and metric comparison; candidate image runtime validation, shadow, rollback proof, human cutover approval.

### Deployment and rollback

Overlay `rust-services/sticky-svc/deploy/docker-compose.rust.yml` (+ `docker-compose.rust.d/sticky-svc.yml`); in `RUST_DEFAULT_SERVICES` and `RUST_DRAIN_SERVICES` (drained, because slowapi buckets are not shared; D-06). Rollback = the Python image/service with the unchanged schema (migrations byte-for-byte unchanged). Nightly retention: `scripts/prune-event-tables.sh` keeps its schedule and still invokes Python; opt-in override `PRUNE_STICKY_SVC_COMMAND="/app/sticky-svc prune-event-tables"` exists; no production switch was made.

### Open shared-crate requests and blockers

From the merged `sticky-svc/REQUESTS.md` (2026-11-25; none recorded as applied):

* Lock edits: `sticky-svc` gains `bliss-observability`, `getrandom` (`{ workspace = true }`, locked 0.3), `http-body` ("1"), dev `tower` (0.5, `util`) in `Cargo.toml`; the `Cargo.lock` `sticky-svc` dependency list must gain the same four.
1. `bliss-http-metrics`: `http_request_size_bytes` / `http_response_size_bytes`. `crates/bliss-http-metrics/src/size.rs` exists but `lib.rs` has no `mod size;` and no `render()`. Spec: two prometheus `summary` series, label `handler` (route template, `none` unmatched), `_count`/`_sum` only (no quantile lines), HELP strings exactly `Content length of incoming requests by handler. Only value of header is respected. Otherwise ignored. No percentile calculated. ` (and the `outgoing responses` variant, trailing space included), samples as floats (`12.0`); request size = `Content-Length` of the request (0 if absent), response size = response `Content-Length` with fallback to `body().size_hint().exact()` (0 if unknown); both observed on every request; the `metrics` exporter cannot render a count/sum-only summary so the crate keeps a registry and a `render(handle)` helper appends `render_summaries()`. Stopgap: `sticky-svc/src/http_size.rs`; delete when the shared crate provides it. **Open.**
2. `bliss-observability`: a `tracing_subscriber::Layer` rendering structlog lines (`tracing_layer::init(level)`), moved from `sticky-svc/src/structlog_layer.rs` (identical copy in integrations-svc); needs `tracing`/`tracing-subscriber` deps. **Open.**
3. `bliss-kafka::producer` selectable partitioner (important). Shared `Producer` assigns kafka-go `Hash` (FNV-1a); the legacy Python producers (sticky-svc, integrations-svc outbox, task-svc, auth-svc, telemetry-svc) use aiokafka murmur2 (seed `0x9747b28c`, `(murmur2(key) & 0x7fffffff) % partitions`); only ~8.6 % of UUID keys agree over 12 partitions (2,000 random UUIDs), so a mixed rollout or rollback splits a key across partitions. **Tree 2026-12-04: applied** (`Partitioner::Murmur2` exists in `bliss-kafka/src/partitioner.rs` and is set in `sticky-svc/src/workers.rs`). Reference kept for tests: `murmur2(data): h = 0x9747b28c ^ len; per 4-byte LE block k: k*=m; k^=k>>24; k*=m; h*=m; h^=k (m=0x5bd1e995, u32 wrapping); tail len%4: 3 => h^=b[2]<<16; 2 => h^=b[1]<<8; 1 => h^=b[0]; h*=m; then h^=h>>13; h*=m; h^=h>>15`; signed i32 vectors `"21"` -> -973932308, `"foobar"` -> -790332482, `"abc"` -> 479470107, `"a-little-bit-long-string"` -> -985981536, `"a-little-bit-longer-string"` -> -1486304829; partition vectors (3 / 12 partitions) `"a0000000-0000-4000-8000-0000000000a1"` -> 2 / 11, `"...a2"` -> 1 / 1. The earlier integrations differential missed this (its two keys coincide under both functions at 3 partitions).
4. Information: sticky-svc config treats a set-but-empty variable as an empty string (pydantic-settings), like integrations-svc; no shared change.
5. New crates: OpenTelemetry set above (none in `Cargo.lock`).

### Known risks

* Mixed Python/Rust fleets: no shared rate-limit buckets (up to 2x budget); Kafka key ordering relies on `Murmur2` being kept.
* The 2026-11-23 source-only edits (listed in Status) have no compile/test evidence in this record.
* Event, trace and metric parity unexecuted; D-06 undecided; `auth.py` legacy-version question open.

#### Audit findings (2026-11-24)

8 findings (F-SS-01..08). **Closed 2:** F-SS-02 (no execution evidence: superseded by the 2026-11-27 DIFF-REAL contract matrix, 17 PASS + 1 DIFF, and the PG/Redis/Kafka runners), F-SS-08 (stale `REQUESTS.md` text on murmur2). **Already in Known risks:** F-SS-03 Medium (limiter buckets not shared: D-06), and the `auth.py` question = F-SS-01 Medium: the working-copy `auth.py` equals the production checkout and carries only an `isinstance(..., str)` type guard, not UUID validation; a non-UUID string claim is a legacy 500 and a Rust 401 (D-I7 class); the patched legacy rejects a non-string claim before the authz guard while Rust runs the guard first (`bliss-auth/authenticate.rs`): unverified by execution (a legacy image from HEAD must be built). **Open, not in Known risks:**

* **F-SS-04 Low. Open.** Offsets commit asynchronously and per batch, as the legacy shape.
* **F-SS-05 Low. Open.** OpenAPI/Swagger/ReDoc (`src/docs.rs`) are hand-written and `/docs/oauth2-redirect` is absent; non-production only.
* **F-SS-06 Low. Open.** Request/response size summaries are service-local (`src/http_size.rs`); the shared `bliss-http-metrics/src/size.rs` is still not compiled (no `mod size`).
* **F-SS-07 Info. Open.** `PIN_CHANGED_METRIC` (`workers.rs`) holds `sticky_events_skipped_total`; behaviour right, name misleading.

---

## task-svc

Python/FastAPI to Rust. Legacy `services/task-svc` (`app/`, migrations reused unchanged). Rust: `rust-services/task-svc/` (29 `src` files, 15,862 lines, ~108 inline tests, 11 integration test files, tree check 2026-12-04). Selected as an early independent migration: no D-01/D-02/messaging-crypto owner decision blocks the core. Tasks, assignees, projects, comments, reviews, schedules, analytics, export, plus Kafka consumer, org purge, outbox, deadline sweeper and schedule worker.

### Status & evidence class

* **Partial / implemented-unverified.** Source-written 2026-11-20 and 2026-11-23 without a compiler (the production host had builds prohibited after the 2026-11-20 disk incident); the workspace compiled in the 2026-11-25 gates; the `cargo test -p task-svc` / `run-postgres-tests.sh` results below are from an early baseline (lifecycle only) and do not cover the later modules. The source's own status line: `IMPLEMENTATION_IN_PROGRESS`.
* Per MIGRATION_STATUS.md: INT 36/36 real-PG; UNIT, COMPILE; **no differential**; deployment column "legacy" (opt-in; not in `RUST_DEFAULT_SERVICES`; in `RUST_DRAIN_SERVICES`). Tree 2026-12-04 confirms the D-T1 gap below is still true.
* No PostgreSQL test exists for the schedule worker, the analytics handlers end to end, `reads.rs`, `projects.rs`, `create.rs` (axum-coupled; needs `(db, cryptor, principal)` cores), or the outbox drain loop; no broker-backed consumer test.

### What is implemented

| Legacy | Rust |
|---|---|
| `main.py` app, lifespan, `/healthz`, `/readyz` (3 s DB bound), `/metrics`, CORS, docs off in prod; `middleware.py` (RequestID / SecurityHeaders / BodySizeLimit / Principal) | `main.rs`, `app.rs`, `middleware.rs` |
| `rate_limit.py` slowapi (600/min default, export 15/min, hide/unhide 60/min; user-else-IP key; 429 body; `Retry-After`; fail open) | `middleware.rs::rate_limit_middleware`, `limit_for`: legacy numbers/scope, NOT bucket-compatible |
| Starlette 404/405 `{"detail":..}` | `json_not_found_middleware` |
| `auth.py` (verify once per request) | `main.rs` + `app.rs::CachedAuth` + task-local `VERIFIED` |
| `tasks_write.py` create NOW (legacy + Smart Task Allocation modes, recipient resolution, org-member check, idempotency, outbox events, project channel sync) | `create.rs` |
| create SCHEDULED/RECURRING, `_insert_schedule`, `RecurrenceSpec/DeadlineRuleSpec/_validate_allocation` | `deferred.rs`, `create.rs` (only `recurrence.deadline` zone checks blocked, D-T1) |
| `tasks_read.py`: `GET /tasks/inbox`, `/tasks/sticky`, `/tasks/assigned`, `/tasks/{id}/detail`, `/tasks/sent` | `reads.rs` |
| `transitions.py` (acknowledge, complete, ignore, leave; conditional transitions, idempotent repeats, conflicts, deadline expiry to `MISSED`; atomic outbox) | `app.rs` |
| `projects_read/write.py`, `projects.py`: `GET/POST /projects`, `/projects/by-name`, `/projects/{id}`, `POST /projects/{id}/complete`, `/projects/{id}/channels`, `resolve_or_create_project`, `link_channels_to_project` | `projects.rs` |
| `tasks_comments.py`: `GET/POST /api/v1/tasks/{id}/comments` and `.../comments/{comment_id}/replies` (keyset cursor `base64url("<isoformat>|<id>")` on `(created_at,id)`; limits 3/20 comments, 10/50 replies; newest-first comments, oldest-first replies; two-level threads; 404 for missing/other-org/non-participant; body 1..=4000 chars, all-whitespace rejected, never trimmed, org-DEK encrypted; signal-only `task.comment_created` with sorted member list in the same tx; FastAPI-order checks) | `comments.rs` |
| `reviews.py`: `POST /api/v1/tasks/{id}/assignees/{assignee_id}/review` (sender-only: 404 unknown, 403 else; 409 until COMPLETED; re-post overwrites; encrypted text; signal-only `task.reviewed`) | `reviews.rs`, shared pydantic-shape validation `validate.rs` |
| `reassign.py`: `POST .../tasks/{id}/reassign` (COMPLETED rows win, else unanimous LEFT/IGNORED; active/MISSED/past-deadline refused; `FOR UPDATE`; `reassign_count` bumped) and `POST .../assignees/{assignee_id}/reassign` (COMPLETED/LEFT/IGNORED only; no `reassign_count` bump); `task.assigned` per reopened row; project-channel sync after commit sets `projectChannelSyncFailed` on failure | `reassign.rs`, `events.rs`, `task_context.rs` |
| `availability.py`: `GET /api/v1/tasks/availability` (SENT/ACKNOWLEDGED counts, hidden set, `canManage`), `POST .../availability/hidden`, `DELETE .../availability/hidden/{user_id}` (org_admin only, idempotent 204) | `availability.rs` |
| `participants.py`: `POST /api/v1/tasks/{id}/assignees` (channel members via messaging-svc before the tx; named people ACTIVE org members; max 500; never completed task or after deadline; caller sender or active participant; `task.assigned` per new assignee) and `DELETE .../assignees/{assignee_id}` (allocator only, never yourself; `task.withdrawn` with status version + 1) | `participants.rs`, `messaging.rs::resolve_channel_members` |
| `deadlines.py` sweeper (`miss_assignments`, `sweep_due_deadlines` `FOR UPDATE SKIP LOCKED` batches of 50, 20 batches/poll, 2 s worker, suspended orgs skipped, one `task.missed` per row same tx) | `deadlines.rs` (worker started and gracefully stopped in `main.rs`) |
| `schedules.py`: `GET /api/v1/tasks/schedules`, `DELETE`/`PATCH .../{schedule_id}` (409 when new time is not before a one-off deadline) | `schedules.rs` (hand-written fixed-offset ISO-8601 parser) |
| `schedule_worker.py` | `schedule_worker.rs`: claim `FOR UPDATE OF s SKIP LOCKED` (suspended orgs excluded in SQL), materialize (task, channels, assignees, outbox, channel sync, advance/complete), 60 s in-memory parking, stale-occurrence grace skip, 1 s poll |
| `deadlines.py` `resolve_deadline`, `DeadlineRule` | `deadline_rules.rs` (`trait TimeZoneResolver`, `UnconfiguredResolver`) |
| `tasks_analytics.py` (4 routes) | `analytics.rs` (all overview date maths in PostgreSQL) |
| `tasks_export.py` | `export.rs` |
| `internal_attribution.py`, `tasks_write.py` internal | `internal.rs`: `POST /api/v1/internal/tasks/attribution` (telemetry-svc caller; `extra="forbid"`, 1..=100 ids; body org is the RLS context) and `DELETE /api/v1/internal/tasks/by-title/{title}?org_id=&username=` (100-candidate cap; decrypt-and-compare; `task.deleted` per assignee; snake_case result keys); `X-Internal-Token` = `TASK_INTERNAL_TOKEN`, constant time, fail closed; validation 422 before token check (401/403) as FastAPI |
| `consumer.py`: group `task-svc`, topics `auth.events` + `messaging.events.v1`, earliest; `user.created`, `user.deactivated/reactivated/removed`, `channel.member.joined`, `org.deleted`; own tx + `consumed_events` claim per handler; commit once per fetch; seek-back + 1 to 30 s backoff; give up after 8 attempts (`event_handle_dead_lettered`, **no DLQ topic: legacy has none**); malformed JSON skipped; reconnect backoff doubles, a loop that ran 60 s resets it | `consumer.rs` |
| `org_purge.py` (9 tables in FK order, one system-scope tx, idempotent, then DEK cache purge; `consumed_events` has no `org_id`, not purged) | `purge.rs` |
| `outbox.py`, `outbox_dlq.py` | `bliss-outbox-worker` wired in `main.rs`: advisory lock `taskboard:task:outbox-drain`, batch 100, ack before `mark_published`, 600 attempts / 1 MiB quarantine, 0.5 s poll, 30 s backoff cap |
| `jobs/prune_event_tables.py` | `maintenance.rs`, `task-svc prune-event-tables [--dry-run]` (outbox 7 d published-only, `consumed_events` 30 d, `idempotency_keys` 1 d) |
| `config.py` prod validators | `config.rs`: `DATA_*` sentinels, `taskboard` role, `DATA_KEK_PROVIDER` != dev refused, `DATA_KEK_VERSION` honoured, `TB_ENV` trimmed, `WEB_ORIGIN`, `TRUSTED_PROXY_HOPS`, `SLOWAPI_STORAGE_URI`/`REDIS_URL`, `LOG_LEVEL`, `MESSAGING_INTERNAL_BASE` (default `http://messaging-svc:8004`), `MESSAGING_INTERNAL_TOKEN` and `TASK_INTERNAL_TOKEN` (required in production), `KAFKA_BROKERS` + Kafka security |

Messaging-svc client (`messaging.rs`): create project channel, fetch members, sync members; `X-Internal-Token`, no redirects, 2 s connect, 5/10 s total, no retries, 503 for transport errors and 502 for unexpected statuses (as legacy `httpx`). Schedule worker calls `GET /internal/channels/{id}/members?orgId&callerId` (5 s) and member-sync `POST`.

New calendar code: `calendar.rs` is the ONLY Rust-side calendar arithmetic (epoch days, leap years, weekdays, `date.fromisoformat`/`datetime.fromisoformat` Python 3.13 forms, `next_occurrence`, `first_occurrence`, `latest_due_occurrence`); governed by D-C1 (replaced if a date-time crate is approved).

Observability (2026-11-23): `bliss_http_metrics::install_recorder()` + outermost `instrument(router)` publish `http_requests_total{handler,method,status}` (route template or `none`), `http_request_duration_seconds`, `..._highr_seconds`, `http_requests_inprogress`; the consumer publishes `kafka_consumer_oldest_inflight_event_age_seconds` and `kafka_consumer_last_commit_timestamp_seconds{service="task-svc",topic,consumer_group}` through one `StuckTracker` spanning reconnects (`PythonConsumerStuckOnOneEvent` has `for: 30m`); `bliss-authz` publishes `authz_check_total{service,result}`.

Overview delta 2026-11-25 (legacy `tasks_analytics.py` change, ported): `allTime` query param (pydantic lax bool, 422 `bool_parsing`; `from` ignored; start = earliest visible task via `ALL_TIME_RANGE_SQL`, clamped to `to`, no 400-day cap/swap; previous window empty so deltas/trends null); Project Performance = tasks in window UNION `status='ACTIVE'` UNION `COMPLETED` with `completed_at` in window (`open_projects_sql`; non-admin held to `_AUTHORIZED_PROJECT`), never truncated (`OVERVIEW_PROJECTS_LIMIT` removed), whole-history completed/total and null `trendPct` for the latter two, order = tasks desc, case-folded name, id (`casefold` covers common cases only).

Contract notes for other services: topic `task.events.v1`, key = task id, `Partitioner::Murmur2` (legacy aiokafka; fixed in the 2026-11-23 audit); Rate-limit Redis keys `task-svc:ratelimit:<label>:<user:ID|ip:ADDR>:<minute>` (NOT slowapi's), store from `SLOWAPI_STORAGE_URI` else `REDIS_URL`.

### Deliberate and unavoidable differences from legacy

* `allocation: "SCHEDULED"/"RECURRING"` with `recurrence.deadline` answers **501** (D-T1); no UTC or fixed-offset substitute.
* Rate limiter reproduces legacy numbers/scope but not slowapi buckets (D-06).
* Timestamps go through PostgreSQL casts/`to_char` (D-C1). `POST /tasks` accepts `deadlineAt` only as ISO-8601 with an explicit zone; pydantic's other lax forms (numeric epochs, odd separators) answer 422 with approximate messages. The request fingerprint's `deadlineAt` serialization (six fractional digits only when non-zero) is **unverified** against a captured legacy fingerprint: a mismatch would make a retry spanning the cutover a 409.
* One timestamp per request for a task's `task.assigned` events; per-row decrypt instead of the legacy off-loop batch (same plaintext); non-UUID suspended-org flag skipped with a warning instead of failing the sweep.
* Cursor timestamp parser stricter than Python `fromisoformat` (Feb 30 reaches PostgreSQL, 500 not 400); `limit` accepts trimmed integers only; an invalid UUID in a path or cursor returns 500 (mirrors asyncpg); pydantic `json_invalid` position/message approximated; non-JSON content types treated as JSON.
* Analytics: invalid `channel_id` UUID answers 404 (legacy forwards it to messaging-svc); project-ranking ties ordered by id; "today" is the DB clock.
* Ids echoed in canonical lowercase (legacy echoes the raw path string) in events, Kafka key and some responses; `Uuid::parse_str` stricter on odd hyphen positions; `postgresql+asyncpg://` URLs not accepted; FastAPI 307 trailing-slash redirects answer 404; `DATA_DEK_CACHE_TTL_SECONDS` not read (crate default); `DATA_KEK_PROVIDER=kms`/Vault Transit refused at startup.
* OpenTelemetry (`tracing.py`) and `http_request_size_bytes`/`http_response_size_bytes` not ported.
* Superseded first-generation behaviour (REPLACED, not extended): `/tasks/inbox` returned a flat 6-field `TaskDto` without paging (legacy: full `StickyTaskDTO` with `limit`/`offset`); `GET /projects` had no visibility rule, nullable `channelId`, no `channelIds`; `POST /projects` took only a name and answered 200 (legacy: names + `channelIds` each validated against messaging-svc, 201).

### Not implemented / 501 paths and why

* **D-T1 (time-zone library)** blocks, and only blocks: (1) `POST /tasks` with `recurrence.deadline` (any kind): the IANA `timeZone` validity check and, for FIXED_TIME, comparison with the series start in that zone; such requests answer **501** after all other validation (an unvalidated zone would later park the schedule forever). (2) `resolve_deadline` for `RELATIVE`+`DAYS` and `FIXED_TIME` in the schedule worker: those occurrences roll back and are **parked and retried every 60 s** (nothing is created with a wrong deadline); `RELATIVE`+`MINUTES`/`HOURS` need no zone and work; rows already holding DAYS/FIXED_TIME rules (created by the Python service) are not served until a resolver exists. SCHEDULED tasks and RECURRING series without a deadline rule are fully implemented. Unblock: one `impl TimeZoneResolver` plus one line in `main.rs` (`zones`); contract `fold=0` (gap resolves forward, ambiguity to the first occurrence) in `deadline_rules.rs`. Corrected claim: the D-T1 packet lists DAILY/WEEKLY/MONTHLY `next_run` as zone-dependent; in the legacy source it is not (operates on UTC-aware datetimes), so it is implemented zone-free in `calendar.rs`. Also open from the telemetry packet: `ROLLUP_TIMEZONE`.
* **D-06**: a limiter IS shipped; D-06 still blocks bucket sharing with running Python replicas (mixed rollout: up to 2x), the owner's temporary stricter budgets (option C), fail-open vs fail-closed for export, and whether `X-RateLimit-*` must match slowapi byte for byte.
* **D-C1** blocks nothing functional (governs `calendar.rs`).

### Owner decisions outstanding

D-T1 (open; recommendation A `jiff`; 2026-11-28 owner decision "implement", not yet implemented in the tree), D-06 (open; "investigate"), D-C1 (open; replacing `calendar.rs` is a contained change). Questions (REQUESTS, 2026-11-25): (1) is a route with its own slowapi decorator (`/tasks/export`, hide/unhide) ALSO charged against the 600/minute default? Implemented as "no" (`middleware::limit_for`, the one place to change); (2) confirm the legacy runtime zone is UTC (naive `from`/`to` export bounds read as UTC); (3) confirm production schedules with `DAYS`/`FIXED_TIME` rules exist (they stay parked in Rust until a resolver is configured) and the production `ROLLUP_TIMEZONE` for telemetry-svc; (4) `DATA_KEK_PROVIDER=kms`/Vault is refused by Rust: is production on `dev`?; (5) should `DATA_DEK_CACHE_TTL_SECONDS` be honoured (needs `bliss-crypto` to accept a TTL from config)?

### Verification run

Early baseline (lifecycle slice, before the source-only passes): legacy task-svc unit suite **216 passed** (isolated Redis, Edge/Caddy fixtures); `cargo test -p task-svc --locked` 3 passed (2 PG cases ignored by the default runner); `tests/run-postgres-tests.sh` 2 passed against throwaway PostgreSQL (forced-RLS test; lifecycle: all four transitions, repeat idempotency, invalid-transition conflicts, cross-org denial, deadline-to-`MISSED`, one outbox event per transition); `cargo fmt -p task-svc` and `clippy -p task-svc --all-targets --locked -D warnings` passed; the Docker image was built. Not differential-parity evidence.

Later passes (2026-11-20 to 2026-11-25): tests written, not run at their date: real-PostgreSQL `tests/{comments,reassign,availability,deadlines,schedules,participants,internal,consumer,analytics_export}.rs` (`analytics_export.rs` `#[ignore]`d, compiled-not-run) and unit tests in most modules (`calendar.rs`, `deadline_rules.rs` with a fake spring-forward zone, `deferred.rs`, `analytics.rs`, `export.rs`, `middleware.rs`, `schedule_worker.rs`, `config.rs`, `create.rs`, `messaging.rs` with 2 in-process HTTP tests, `bliss-outbox-worker`); `run-postgres-tests.sh` runs `postgres`, `comments`, `reassign`, `availability`, `deadlines`, `schedules`, `participants`, `internal`. MIGRATION_STATUS.md later records INT 36/36 real-PG (2026-11-28). The 2026-11-23 re-audit fixed: missing request-id/security-header/body-size/CORS/404-405/rate-limit layers; bearer verified twice per request (double-counted `authz_check_total`; `CachedAuth`); outbox publisher used the Go-compatible partitioner (now `Murmur2`); missing `DATA_*`/`taskboard`-role/KEK-provider production validators; no 3 s `/readyz` bound; consumer reconnect without backoff; empty `user_projection.username` instead of token-username fallback; create-project `strip()` missed U+001C..U+001F (`py_strip`); no `prune-event-tables`; SCHEDULED `deadlineAt` now compared with `scheduledFor`. Audited equivalent: transitions, reads, projects, availability, reviews, events, consumer SQL, purge, outbox parameters, participants, reassign, comments, internal routes.

Not done: live Python/Rust API differential; Redis/Kafka suites; crypto interoperability (exact at-rest ciphertext parity for all task/project columns); transition HTTP auth/error-shape/concurrency differential; first real `--locked` build to confirm hand-edited lock entries; unchecked axum assumptions: `/assignees/me/...` static vs `/assignees/{assignee_id}/...` (matchit), `/tasks/analytics/overview` vs `/tasks/{task_id}/...`, `Router::layer` also wrapping the fallback with `MatchedPath` set; `sqlx` binding of `smallint` and enum casts.

### Deployment and rollback

Overlay `rust-services/task-svc/deploy/docker-compose.rust.yml` (+ `docker-compose.rust.d/task-svc.yml`); non-root image; opt-in only; drained rather than recreated one by one (`RUST_DRAIN_SERVICES`). Rollback = Python image, same schema. No production deployment or traffic change recorded.

### Open shared-crate requests and blockers

From the merged `task-svc/REQUESTS.md` (2026-11-25; none recorded as applied):

* Lock edits: none in that pass. Earlier source-only passes hand-edited the `task-svc` lock entry for `base64` (0.22), `reqwest`, `bliss-internal-auth`, `bliss-kafka`, `bliss-outbox-worker` (new crate), `sha2`; the first real `--locked` build must confirm them (regenerate on a dev host if rejected).
1. A shared rate-limit crate (suggested `bliss-ratelimit`): sticky-svc, integrations-svc and task-svc each carry a copy of the fixed-window Redis `INCR` limiter (task-svc adds per-route budgets); one crate with the key rule (`user:` else hop-skipped `ip:`), 429 body, `Retry-After`, `X-RateLimit-*`, fail open and in-process fallback gives D-06 one place to change. **Open.**
2. A shared request-id / security-headers / body-size / CORS middleware set (identical copies in sticky-svc and task-svc). **Open.**
3. `bliss-kafka::stuck::StuckTracker` lifecycle verified (one per consumer task outside the reconnect loop; `on_shutdown()` only on deliberate stop); no change requested.
4. New crates pending decisions: D-T1 a time-zone crate (`jiff` or `chrono-tz`, or the PostgreSQL option) implementing `TimeZoneResolver` (3 methods) with supply-chain approval and `deny.toml`/`audit.sh` updates; D-C1 optionally `chrono` (already locked for telemetry-svc and integrations-svc) or `time`/`jiff` to replace `calendar.rs`.

### Known risks

* Parked schedules for DAYS/FIXED_TIME rules created by the Python service until D-T1 is implemented.
* Request-fingerprint serialization mismatch could 409 a retry spanning cutover.
* Mixed-fleet limiter buckets are separate (up to 2x); no PostgreSQL tests for several handlers; hand-edited lockfile; double-verify and axum routing assumptions unchecked.

#### Audit findings (2026-11-24)

12 findings (F-task-01..12). **Closed 2:** F-task-04 (the D-06 text said no limiter: one ships at the legacy numbers and was measured against real slowapi, MIGRATION_STATUS.md section 7), F-task-12 (hand-edited lock replaced). **Already in Known risks (by ID):** F-task-09 (idempotency fingerprint serialization), F-task-10 (36/36 real-PG tests exist since; HTTP stack, schedule worker and differential still missing), the parked-schedule half of F-task-02. **Open or Unknown, not in Known risks:**

* **F-task-01 High. Open.** Any `recurrence.deadline` on `POST /tasks` answers 501, also RELATIVE minutes/hours because the zone-name check needs the resolver (`create.rs`, `deferred.rs`); the web client offers it. D-T1, queue R1.
* **F-task-02 High (second half). Open.** The schedule worker's one-hour grace skip runs before `resolve_deadline` (`schedule_worker.rs`), so a Python-created DAYS/FIXED_TIME series stuck longer than 1 h silently loses that occurrence and may end early; every 60 s retry re-calls messaging-svc. Whether such rows exist in production: Unknown.
* **F-task-03 Medium. Open.** `main.rs:114` wires `UnconfiguredResolver`; no time-zone crate in `Cargo.lock`.
* **F-task-05, -06 Low. Unknown.** 429 body `requestId` uses the generated id where legacy used the inbound header or `""`; a disallowed-origin preflight answers 200 where Starlette answers 400. Not rechecked.
* **F-task-07 Low. Open.** `scripts/prune-event-tables.sh` and `scripts/telemetry-prune.sh` still run `python -m app.jobs.*`; a cutover would silently stop retention.
* **F-task-08 Medium. Open (legacy flaw preserved).** Org purge never deletes `outbox` rows, which hold plaintext titles/descriptions (published rows live 7 days, unpublished forever; `purge.rs` states the outbox "is drained, not purged"). Not in Q-LEGACY-FLAWS.
* **F-task-11 Low. Open.** Accepted divergences: invalid UUID 500/404, canonical-lowercase ids, 307 redirects answered 404, `DATA_DEK_CACHE_TTL_SECONDS` ignored, `DATA_KEK_PROVIDER=kms` refused.

---

## telemetry-svc

Python/FastAPI to Rust. Legacy `services/telemetry-svc/app/` (FastAPI, SQLAlchemy/asyncpg, aiokafka, slowapi; migrations `0001`..`0014`). Rust: `rust-services/telemetry-svc/` (26 `src` files, 14,083 lines, ~106 inline tests; `tests/{analytics,beacon,consumer,settings,timeline,postgres}.rs`, runners `run-postgres-tests.sh`, `run-redis-tests.sh`, tree check 2026-12-04). Activity ingest (beacon, intervals), sessions, timeline, analytics, export, rollups, retention, meeting sync, reconciliation, anomaly detection. There is no Kafka producer in this service.

### Status & evidence class

* **Implemented / unverified.** The source (2026-11-23, source-only) says everything except the first interval-ingest slice was written without a compiler; the workspace compiled in the 2026-11-25 gates. An earlier compiled slice (intervals ingest, settings read, 60/min limiter; `cargo check`, clippy, 5 unit tests, PG/Redis runs) predates substantial changes and its evidence does not apply to the current tree.
* Per MIGRATION_STATUS.md: INT (PG and Redis runners pass), a CPython JSON differential (12 hard cases; found the DEL bug), UNIT; no service differential; deployment column "Rust (health only)"; `telemetry-svc` is in `RUST_DEFAULT_SERVICES` and `RUST_DRAIN_SERVICES` (Makefile, 2026-12-04). No parity, performance or production-readiness claim.

### What is implemented

| Legacy | Rust |
|---|---|
| `GET /healthz` `{"status":"ok","version":IMAGE_TAG}`; `GET /readyz` (3 s `SELECT 1`; failure 503 `{"error":{"code":"service_unavailable","message":"database unavailable",...}}`); `GET /metrics` | `main.rs` + `bliss_http_metrics` (`http_request_size/response_size_bytes` not ported) |
| `POST /telemetry/beacon` | `beacon.rs`, `sessions.rs`, `activity.rs`, `audit.rs`, `session_device.rs`, `validate.rs`; 120/min |
| `POST /telemetry/intervals` | `api.rs::post_intervals`, `interval_wire.rs`, `intervals.rs`; pydantic-shape 422 (field order, nested `loc`, `extra_forbidden`, `timestamp_offset`, model-validator errors; FastAPI order malformed-JSON 422, 401, 422, 429); 60/min |
| `GET/PUT /telemetry/settings` (audited via auth-svc) | `api.rs::read_settings`, `settings.rs` |
| `GET /telemetry/members`, `.../{id}/timeline`, `.../{id}/sessions` | `timeline.rs` |
| `GET /telemetry/members/{id}/summary`, `GET /telemetry/org/summary`, `GET /telemetry/export` | `analytics.rs`; export 10/min |
| Unknown path / wrong method (`{"detail":"Not Found"}` / `Method Not Allowed` + `Allow`) | `http_layer.rs` |
| Kafka consumer: group `telemetry-svc`, topics `auth.events`, `task.events.v1`, `messaging.events.v1`, `notification.events.v1`, `integration.events.v1`; `latest` reset; batches of 200 / 250 ms; claim in `consumed_events`; commit after tx; seek-back + 1 s on transient failure; row isolation on SQLSTATE 22/23; `org.deleted` flush-then-purge; reconnect 1..30 s; no DLQ (none in legacy) | `consumer.rs`, `event_mapping.rs`, `purge.rs` |
| `sweeper.py` (60 s, advisory xact lock, `ended_at = last_seen_at`, `timeout`) | `workers.rs::spawn_sweeper` |
| `jobs/rollup.py` roller (900 s, today + yesterday, late re-reconcile, meeting pull) + CLI | `spawn_roller`, `rollup_day`, CLI `rollup` |
| `jobs/prune.py` + CLI (partition drop, refuses un-rolled-up days, interval retention) | `workers.rs::prune`, CLI `prune [--dry-run]` |
| `meeting_sync.py`, `reconcile*.py`, `anomaly.py` | `meeting_sync.rs`, `reconcile.rs`, `reconcile_store.rs`, `anomaly.rs`; only UTC `ROLLUP_TIMEZONE` |
| `org_purge.py` (12 tables, `org_keys` last, DEK cache dropped) | `purge.rs` |
| `audit_forward.py` (file events after commit; setting events before commit) | `audit.rs`, `settings.rs` |

Middleware (all in `http_layer.rs`, order outermost-first as legacy: metrics (added last in `main.rs`, so outermost), CORS, security headers, request id, body cap, principal, rate limit): Starlette `CORSMiddleware` (`WEB_ORIGIN` + `app://`, `file://`, `null`, loopback outside production; preflight 200 `OK` / 400 `Disallowed CORS ...`; `X-Request-Id, Retry-After` exposed; credentials; max-age 600), six security headers (set when absent), request id (inbound if 1..128 chars, else uuid4 hex), 1 MiB `Content-Length` cap (413 plain text / 400 `invalid content-length`), best-effort principal pre-verification cached for the handler, default rate limit, JSON 404/405.

Rate limits (`ratelimit.rs`; D-06: legacy numbers and scopes reproduced, bucket compatibility NOT): default 600/minute via the same route set and position as `SlowAPIMiddleware`; beacon 120/minute (after 401/422), intervals 60/minute, export 10/minute (before range and admin checks); key `user:<id>` if verified else `ip:<client ip>` skipping `TRUSTED_PROXY_HOPS` from the right of `X-Forwarded-For`, else peer, else `unknown`; store `SLOWAPI_STORAGE_URI` > `REDIS_URL` > in-process (capped at 4096 buckets); Redis failure fails open; 429 `{"error":{"code":"rate_limited","message":"too many requests","requestId":<inbound header or "">}}` with `Retry-After: 60`; `X-RateLimit-Limit|Remaining|Reset` stamped on answered requests; `Retry-After` on 2xx (stamped by slowapi) not reproduced. Key `telemetry-svc:ratelimit:<method:route>:<key>:<minute>` (atomic `INCR`+`EXPIRE`); mixed-rollout budget up to the sum (beacon 240, intervals 120, export 20, default 1200 per minute). The earlier intervals limiter (`telemetry-svc:ratelimit:user:<id>:<window>`) is replaced.

Consumer stuck tracker verified: one `StuckTracker::new("telemetry-svc","telemetry-svc")` per consumer task, created inside the spawned task and outside the reconnect loop; `on_batch_fetched` after a fetch, `on_commit` after commits, `on_shutdown()` only on the deliberate shutdown signal.

Tracing (`trace.rs`): gated by `OTEL_EXPORTER_OTLP_ENDPOINT` (unset in production per D-I8, so legacy production emits no `traceparent` and exports nothing); parses/validates inbound `traceparent`/`tracestate`, opens the request's server context (same trace, fresh span id; new sampled root when absent/invalid), stamps a child `traceparent`/`tracestate` on every outbound HTTP call (task attribution, both audit forwards, meeting sync; a new root for the roller's background calls), `trace::from_kafka_headers`. Not implemented: span creation/OTLP export, DB spans, Kafka consumer spans.

Tables (migrations 0001..0014, run unchanged via `MIGRATIONS_DIR`, same lock key; Rust adds none): `org_keys`, `activity_events` (day partitions, `ensure_activity_partitions`), `user_sessions`, `activity_daily` (+`rec_*`), `app_usage_daily`, `site_usage_daily`, `ingest_tokens`, `consumed_events`, `activity_sessions`, `client_event_claims`, `beacon_batches`, `activity_intervals`, `org_tracking_settings`, `meeting_stints`, `meeting_sync_state`, `activity_devices`, `activity_ingest_counters`. Bug fixed: `main.rs` listed `meeting_sync_state` in `require_forced_rls`, but migration 0014 gives that table no RLS (no `org_id`; system-owned), so the startup check would have refused to start; removed. Redis: authz-version guard (`AUTHZ_REDIS_URL`/`REDIS_URL`, `RearmOnReject`, `authz_check_total` by `bliss-authz`) and the rate-limit store. Auth: bearer JWT via `bliss-auth`; `Principal.plan` not carried (unused). Config: new `rate_limit_redis_url`; `LOG_LEVEL`, `WEB_ORIGIN`, `TRUSTED_PROXY_HOPS`, `OTEL_EXPORTER_OTLP_ENDPOINT` now consumed.

**Desktop sampler and browser-extension ingest-token paths: finding, the legacy tree has no such code.** `app/routes/` has only `analytics`, `ingest` (beacon), `intervals`, `subject`, `timeline` (the 12 routes above); no `/telemetry/tokens`, `/telemetry/agent/*`, `/telemetry/otlp/*` or `X-Ingest-Token` handling (`grep -rn ingest_token app/` hits only `org_purge.py`). `ingest_tokens` exists as DDL (`0001_init.sql`, `0007_agent_provisioning.sql`: `kind` `extension|desktop`, sha256 `token_hash`, `device_key`, `last_seen_at`, `agent_version`, `platform`; RLS `0002_rls.sql`) and in the purge list only. Referenced-but-absent modules: `infra/observability/otel-collector.yaml` (activity logs to `http://telemetry-svc:8006/telemetry/otlp/logs` with `X-Ingest-Token`, naming `routes/agent.py`, `routes/otlp_bridge.py`), `tests/test_otlp_logs.py`, `tests/integration/test_sessionizer*.py` (`importorskip`-guarded), comments in `ingest.py`, `rate_limit.py`, migrations 0005/0007/0008; the collector's activity exporter gets a 404 from legacy. The only desktop path is the beacon with `source: "desktop"` and OS-tracker events `app.focus` / `os.idle` turned into `legacy_os` intervals (confidence 60 / 70) by `beacon.rs::legacy_from_event` / `write_derived`. Nothing invented; Rust keeps the table in the forced-RLS check and purge and answers the routes 404. MIGRATION_STATUS.md agrees: nothing to port, and the collector's target is served by neither implementation.

### Deliberate and unavoidable differences from legacy

* pydantic text approximations: JSON-syntax error text/position, datetime and UUID parse-reason text, `datetime.fromisoformat` coverage in beacon `occurredAt`.
* `HEAD` on a `GET` route answered by axum (legacy 405; axum panics on overlapping method registrations so left as a deviation); `/docs`, `/redoc`, `/openapi.json` 404.
* `Retry-After` not stamped on 2xx; no `http_request_size_bytes`/`http_response_size_bytes`.
* Limiter bucket text and window algorithm differ from slowapi (D-06).
* A handler panic is not turned into the 500 envelope (no `CatchPanicLayer`; `tower-http` would add it).
* Logging is `tracing` JSON, not the structlog renderer.
* The 429 envelope's `requestId` is the INBOUND `X-Request-Id` (or `""`), as the legacy slowapi handler, not the resolved id; `http_layer.rs` renders it itself.
* Legacy gap copied: the org purge omits `meeting_stints`, `activity_devices`, `activity_ingest_counters` (all carry `org_id`).

### Not implemented / 501 paths and why

* Ingest-token issuance/validation, `/telemetry/otlp/logs`, `/telemetry/agent/*`: absent in legacy, not implemented (answered 404).
* Non-UTC `ROLLUP_TIMEZONE`: refused at startup (D-T1). `DATA_KEK_PROVIDER=kms`: refused at startup (D-03).
* OpenTelemetry spans/OTLP export: needs `opentelemetry`, `opentelemetry_sdk`, `opentelemetry-otlp` (gRPC, `tonic`/`prost`), `tracing-opentelemetry`, `opentelemetry-http`.

### Owner decisions outstanding

* **D-06** (rate-limit bucket compatibility): blocked = sharing buckets with Python replicas; the limiter itself runs. Options A/B/C untouched.
* **D-C1** (chrono; used by the intervals, beacon, timeline and workers code), **D-T1** (time zones; non-UTC rollup), D-I8 (tracing), D-03 (KMS).
* **Question 1 (open): is the production telemetry-svc image built from this tree?** If a different (richer) source exists, point to it; if this tree is the truth, the collector's `otlphttp/activity` exporter gets 404 and the pairing tokens are an unused table; otherwise the agent/OTLP-bridge feature is new work to specify.
* **Question 2: slowapi assumptions to confirm in a differential run** (library source not in the repository): (a) a decorated route's limit REPLACES the 600/min default for that route (if wrong, Rust beacon is limited too leniently); (b) the decorator check runs after 401/422; (c) default-limit buckets are per route and per key; (d) success responses carry `X-RateLimit-*` and `Retry-After` (only the first three reproduced; same as D-I2).
* **Question 3:** HEAD on GET routes: confirm nothing depends on it. **Question 4:** `/docs` etc. 404 (same as sticky-svc). **Question 5:** should the org purge be extended to the three omitted tables (a behaviour change, not a port)?

### Verification run

None for the current tree beyond the later runner results recorded in MIGRATION_STATUS.md (PG and Redis runners pass; CPython JSON differential 12 hard cases). Source-only unit tests, unexecuted when written: `trace`, `ratelimit`, `http_layer` (origin policy), `interval_wire`, `config`; no test drives the assembled middleware stack over HTTP (needs a compiled harness). The Redis integration test moved from `api.rs` to `ratelimit.rs` under the same name, so `tests/run-redis-tests.sh` is unchanged. Not run: service-level differential, rebalance/outage Kafka tests.

### Deployment and rollback

Overlay `rust-services/telemetry-svc/deploy/docker-compose.rust.yml` (+ `docker-compose.rust.d/telemetry-svc.yml`); in `RUST_DEFAULT_SERVICES` and `RUST_DRAIN_SERVICES` (Makefile, 2026-12-04); MIGRATION_STATUS.md deployment column is "Rust (health only)" (container health checks are the only production evidence; not a completed migration); production verification **Unknown**. Rollback = Python image, unchanged migrations/lock key; legacy deployment stays the rollback path.

### Open shared-crate requests and blockers

From the merged `telemetry-svc/REQUESTS.md` (2026-11-25; none recorded as applied):

* Lock edits (2026-11-23 second pass): none added, none removed (modules use only crates already listed: `axum`, `bliss-auth`, `bliss-config` incl. `bliss_config::py::is_production`, `bliss-error`, `bliss-kafka` `consumer::Header`, `bliss-redis`, `chrono`, `reqwest`, `serde_json`, `tokio` `task_local!`, `tracing-subscriber` `EnvFilter`, `uuid` v4). Earlier: `bliss-crypto` (feature `postgres`) added; `uuid` gained `v4`; re-verify that `Cargo.lock` lists the dependency edges.
1. A shared HTTP-envelope / rate-limit crate (suggested `bliss-http`): sticky-svc, integrations-svc and telemetry-svc each hand-copy the fixed-window limiter and CORS/security-header/request-id/body-cap set; telemetry's `ratelimit.rs` + `http_layer.rs` is the most complete copy. Do not extract until D-06 is decided (the bucket scheme would change). **Open.**
2. `bliss-error`: nothing required (note the 429 `requestId` rule above).
3. Shared pydantic-shape validation: `validate.rs` (telemetry) and task-svc's flatter module should become one crate; `interval_wire.rs` adds datetime (`datetime_parsing`, `timestamp_offset`), UUID, `Literal` and list-bound helpers worth promoting. **Open.**
4. `bliss-http-metrics` and `bliss-kafka::consumer::Consumer`: nothing required (`http_layer::wrap` first, `instrument` LAST in `main.rs::app`; `trace::from_kafka_headers` reads `ReceivedMessage.headers`).
5. New crates (only if the owner wants spans): the OpenTelemetry set above; `tower-http` (`CatchPanicLayer`); chrono (D-C1) and a time-zone crate (D-T1) remain decisions.

### Known risks

* Unverified source: no HTTP-level test of the middleware order; pydantic message approximations; panics are not converted to the 500 envelope.
* Mixed Python/Rust fleets: separate limiter buckets (up to 2x).
* Collector's OTLP log target is a 404 on both implementations.
* Legacy purge gap (three tables with `org_id` never purged) copied.

#### Audit findings (2026-11-24)

10 findings (F-telem-01..10). **Closed 4:** F-telem-03 (audit gate corrected 2026-11-25), F-telem-06 (slowapi semantics measured: a route's own limit replaces the 600/min default, MIGRATION_STATUS.md section 7), F-telem-09 (`meeting_sync_state` removed from the forced-RLS list), F-telem-10 (orphan legacy tests, nothing to port). **Already in Known risks (by ID):** F-telem-01 High (org purge omits `meeting_stints`, `activity_devices`, `activity_ingest_counters`; `purge.rs` lists 12 tables; retention never prunes them and `meeting_sync` can re-insert stints; Q-LEGACY-FLAWS), F-telem-02 (collector `/telemetry/otlp/logs` target and `ingest_tokens` are dead), F-telem-07 (panics not mapped to the 500 envelope), F-telem-08 (assembled middleware stack untested; PG/Redis runners pass). **Open, not in Known risks:**

* **F-telem-04 Medium. Open.** Only `UTC`/`Etc/UTC` are accepted as `ROLLUP_TIMEZONE` (`config.rs:158-165`), anything else is a startup refusal; the production value is unknown (D-T1).
* **F-telem-05 Low. Open.** `DATA_KEK_VERSION` is ignored and a literal 1 is passed to the KEK provider (`main.rs`); matters only if production bumped it.

---

## ws-gateway

Go to Rust. Three independently runnable binaries in one Rust package (`rust-services/ws-gateway/`: `src/bin/{ws-gateway,delivery-svc,outbox-redrive}.rs`, 33 `src` files, 15,454 lines, ~213 inline tests; `tests/redis.rs`, `tests/run-redis-tests.sh`, tree check 2026-12-04): the main WebSocket gateway, `delivery-svc` (Kafka to Redis outbox + signed push to gateway nodes) and the `outbox-redrive` operator tool. They remain one bounded context (one image with all three binaries; not three microservices). Legacy Go: `services/ws-gateway/{cmd/delivery-svc,cmd/outbox-redrive,internal/{server,router,durable,fanout,push,store,contract,metrics,config,...}}`. Media is LiveKit, not ws-gateway.

### Status & evidence class

* **Implemented / unverified**, **not complete**, production refusal kept. Each source section is dated and almost all of it is source-only ("never compiled or run"); the workspace compiled in the 2026-11-25 gates. Status per binary (source status table, 2026-11): gateway, delivery-svc and outbox-redrive all `IMPLEMENTATION_IN_PROGRESS`, functional parity PARTIAL, no live Go/Rust differential, no Kafka/Go differential, no end-to-end redrive run.
* Per MIGRATION_STATUS.md: INT (Redis suites), UNIT (retry-delay boundary matrix, SIGTERM); no differential; `healthcheck` subcommand compiled, never run in a container; deployment column "legacy" (overlay exists, opt-in only; listed in `RUST_APPROVED_EXCEPTIONS.txt`, i.e. not Rust-by-default); the image has no `HEALTHCHECK`/`EXPOSE` (F-D1, re-checked 2026-12-04; the overlay supplies the probe); owner decision 2026-11-28: ws-gateway opt-in, complete its validation plan without building an image.
* Tree wins over the older "Still missing" lists in the source: later sections of the source itself (token renewal, presence transitions, peer push, signalling, authz watcher, ordered worker, broadcast mode, revoke consumer) supersede the early "missing" bullets; they are listed once below. The early statement "the shared authenticator does not expose multi-membership claims" was wrong: `claims.rs` derives memberships/`exp`/`av`/`sid` from the claim map `verify_bearer_with_claims` already returns.
* Production start is still refused in the gateway binary, "now for the accurate reason" (remaining parity gaps below).

### What is implemented

**Gateway (`bin/ws-gateway.rs`), source-only unless noted.**

| Area | Behaviour (constants, env names, metrics) |
|---|---|
| Early compiled increment | `/ws` bearer auth via shared JWKS/AuthzGuard with the legacy `token` query fallback; Go origin allowlist (exact web origin, Electron `null`/`file://`/`app://`, loopback only when the web origin is not HTTPS); per-node/per-user caps; 64-frame queues, full queue sheds the connection; ready/replay on `hello` (100-event Redis window), ping/pong; Redis presence (45 s heartbeat, 120 s stale prune, 10 min expiry, cluster-tagged keys, expiring node registry); `/internal/push`; `/healthz`; Redis-backed `/readyz`; `/metrics` |
| Signed internal push (`push.rs`) | Ed25519 JWT `X-Internal-Push-JWT`: `iss=ws-gateway`, `aud=["ws-gateway-internal-push"]`, `sub=<role>`, `jti`, `iat`, `exp` (30 s minted, 60 s max, 5 s skew), `bh` = base64url SHA-256 of the exact body. Role = whose configured key verified (`WS_GATEWAY_PUSH_VERIFY_KEY_DELIVERY_SVC`, `WS_GATEWAY_PUSH_VERIFY_KEY_GATEWAY_PEER`); an invalid configured key is fatal. Single-use `jti` per node (in memory, 250,000, fails closed when saturated; per node/process as in Go, so replay to another node within the token's life is possible and a restart forgets). No fallback after a bad signature; unsigned form needs `WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH` and a role without a verify key (else `downgrade_rejected`). Batch authorization by role (shape, event vocabulary, 50,000 recipients). `ws_push_received_total{result}`: `delivered missing unauthorized replayed replay_guard_full legacy_rejected downgrade_rejected legacy_header_path too_large forbidden forbidden_type`. Fixed: peer role was `gateway-peer` (Go: `ws-gateway-peer`) |
| Port of Go packages (2026-11-23) | `contract.rs` (`recipients_of` with first-seen dedupe, `delivery_payload` stripping `members`, compact 33-byte replay record; fixed `message.created` omitting the sender, `message.forwarded` routed to members, `mail.delivered` adding the recipient, missing `user.theme_prefs_changed` and `task.withdrawn` rules; `call.ending_soon` added 2026-11-25); `frames.rs` (ceilings ping 256 B / hello 512 B / ack 8 KiB / renew 16 KiB; violation budget 50, refill 2/s, then close; hello 1 per 10 s; per-user hello burst 6 at 0.2/s; worker queue 32 frames / 256 KiB); `ack.rs` (`message.ack` batching 500 ms per recipient, 1024 pending, UUID-only, 256 per POST, 3 attempts, breaker 5 failures / 10 s, 8 parallel flushes); `hydrate.rs` (compact refs via messaging-svc; failure is an error, never silent); `claims.rs`; `turn.rs` (coturn REST HMAC-SHA1 of `expiry:userId`, STUN-only degradation); `presence_store.rs` + `bliss-redis` `presence_*` (Lua add/remove-if-last); `ws_metrics.rs` + `bliss-http-metrics::go` (`http_requests_total{method,path,status}`, `unmatched`, `OTHER`, `/metrics` excluded, `/ws` untimed). `bliss-redis::replay_outbox` returns bytes (compact records are not UTF-8). Routes: `/presence`, `/presence/query` (POST, 500 ids, 1 MiB), `/turn-credentials` (503 authz outage, 403 suspension, else 401); abuse close 1008, hello limits close 1013; `presence.snapshot` on hello; `replay.failed` with `retryAfterMs`; `ws_replay_outcomes_total` |
| Broadcast mode (`fanout.rs`, `commit_tracker.rs`, `retrier.rs`) | Go's DEFAULT: `WS_FANOUT_MODE` (`broadcast` default and for any unrecognised value; `routed` starts no consumer and needs `WS_ADVERTISE_ADDR`); group `WS_BROADCAST_GROUP_ID` else `ws-gateway-<hostname>` (refuses to start with neither); live push before any Redis write; 8 writers, 2 s inline budget, 2 quick attempts; retrier when the store is down; contiguous-prefix commits; pause at 5,000 uncommittable records; parking as routed mode. Node address `WS_ADVERTISE_ADDR` (`WS_NODE_ADDRESS` accepted), `peer::normalize_addr` |
| Revocation / blocklist | `revoke.rs`: `session.revoked` consumer, group `ws-gateway-session-revoke-<nodeId>` at the topic tip, close 1008 "session revoked", `ws_session_revoke_*`; `blocklist.rs` (`GET /internal/calls/blocked`, 2 s); `ttlcache.rs` |
| Token renewal (`renew.rs`) | `token.refresh.required` nudges (max 3 per expiry; `WS_TOKEN_RENEW_LEAD_SECONDS` default 60, floor two ping intervals, 0 = off), `token expired` close, per-tick authz-version re-check (`authorization changed`), `auth.renew` (same user and session, not earlier expiry; failures send `auth.renew_failed` and close); metrics `ws_token_renew_requests_total`, `ws_token_renewals_total{result}`, `ws_token_expiry_closes_total`, `ws_authz_closes_total{reason}`, `ws_token_renew_lead_seconds` |
| Presence (`presence_service.rs`) | `presence.online/offline` batched per org (200 ms, 5,000 cap), snapshot cache 300 ms, offline grace 5 s; `WS_PRESENCE_BATCH_MS`, `WS_PRESENCE_SNAPSHOT_TTL_MS`, `WS_PRESENCE_OFFLINE_GRACE_MS`; shutdown waits max 10 s; `ws_presence_{offline,transitions}_total{outcome}`, `ws_presence_event_recipients`, `ws_presence_snapshot_reads_total{result}` |
| Peer push / signalling / authz watch / worker | `peer.rs`: local first, then ONE signed `{"broadcast":{...}}` push per remote node (role `ws-gateway-peer`, 16 parallel, addresses cached 10 s); **no unsigned fallback** (advertising `WS_ADVERTISE_ADDR` without `WS_GATEWAY_PUSH_SIGNING_KEY` refuses to start unless `WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH`; Go only logs). `signalling.rs`: `rtc.offer/answer/ice/cancel`, `typing`, `call.invite/accept/decline/cancel/end` as Go (server-stamped `fromUserId`, same-org fresh-presence gate cached 3 s, block check cached 5 s, 200 frames/s with `rtc.rate_limited`, `rtc.peer.unreachable`, `call.resolved` echo). `authz_watch.rs`: **Redis pub/sub** `authz:changed` (`<user>:<version>`) and `orgsusp:changed` (`<org>:1\|0`), not Kafka; `ws_authz_announcement_closes_total`. One ordered worker per connection (queue 32 / 256 KiB; deadlines 30 / 8 / 5 s) so pings are answered during slow dependencies (F-13). New series `ws_node_fanout_*`, `ws_connections_shed_total`, `ws_send_buffer_depth`, `ws_replay_truncated_total`, `ws_redis_ops_total` / `ws_redis_op_duration_seconds` (read by `WSGatewayRedisSlow`) |
| Parity closure (2026-11-23) | legacy client whose replay READ fails stays connected (`unavailable`; failed hydrate still closes); request-id layer (<= 128 bytes else UUID), six security headers (`Content-Security-Policy: default-src 'none'; frame-ancestors 'none'`), CORS (credentialed echo, `OPTIONS` 204; metrics layer INNERMOST as Go); `/healthz` version = `IMAGE_TAG`; `/readyz` 3 s Redis ping, plain `ready`/`not ready`; `REDIS_CA_CERT`/`REDIS_TLS_SKIP_VERIFY` via `bliss_redis::TlsOptions` + `Redis::open_with_tls` (written against `redis` 1.x without a compiler; **unverified**) |

**delivery-svc / outbox-redrive (routed path, 2026-11-23; replaces the single-file `delivery.rs`).**

| File | Behaviour |
|---|---|
| `router.rs` | `prepare`, `persist` (500-recipient chunks, 4 parallel, one pipelined round trip per chunk, exact owed set, cancel-safe), `dispatch` (pipelined presence read, per-node batches), push queues (128 deep, 256 workers, 3 attempts, idle retire 30 s) |
| `route_consumer.rs` | group `delivery-svc`, serial records, offset after durable or parked, 5 s attempt timeouts, routing give-up 30 s (`ws_route_abandoned_total`), `ws_route_stuck_seconds`, first start at topic END, one `StuckTracker` across reconnects |
| `park.rs` | parked-record v1 shared with Go and `outbox-redrive`: JSON `v, parkedAt, reason, attempts, topic, partition, offset, eventId, type, scoreMs`, std-base64 `outbox`, `recipients`; 2000 recipients per record, 900 KiB cap, key = eventId else `topic/partition/offset`; `ParkPolicy` (3 refusals, or 15 min while Redis serves other writes); acks=all |
| `pushclient.rs` | one signed POST per node; retry on transport/429/5xx |
| `redrive.rs`, `bin/outbox-redrive.rs` | classify (undecodable / expired > 24 h on `scoreMs` / live), end-offset snapshot instead of idle timeout, 500-recipient chunks, `would_write` dry-run line, `--max`, no group commit, exit 0 / 1 (write failure or read error) / 2 (configuration) |
| `bin/delivery-svc.rs`, `delivery.rs` | `WS_FANOUT_PARK_TOPIC` (unset = `ws.fanout.parked.v1`, empty = disabled), `WS_FANOUT_PARK_AFTER_S`, missing park topic fatal, SIGTERM, Redis limits 5 s for pipelines, 3 s `/readyz` ping; signs every push over the exact bytes; refuses to start without `WS_GATEWAY_PUSH_SIGNING_KEY` unless `WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH` (Go behaviour) |
| `bliss-redis`, metrics | `append_outbox_pipeline`, `zrangebyscore_pipeline`, `get_pipeline`, `RedisError::is_rejected`; `ws_fanout_*`, `ws_route_*`, `ws_push_*`, `ws_stage_*`, `ws_fanout_parked_recipients_total`, `ws_fanout_parking_enabled` |

Delivery guarantees (unchanged): Kafka delivery is at-least-once at the consumer/outbox boundary (a failed batch seeks back after some recipient writes succeeded; the outbox append is the reconnect recovery path); live WebSocket fan-out is best-effort (accepted = a local bounded queue accepted the frame; no client ack awaited; queue overflow sheds the connection); replay capped at 100 buffered events and the outbox retention; the replay cursor is inclusive so duplicates are possible and client event-id dedup is required; exactly-once is NOT claimed.

### Deliberate and unavoidable differences from legacy

* Single `redis` multiplexed connection, no Redis Cluster (see Not implemented); node key hash-tagging only in the (refused) cluster case.
* `hello` runs in an ordered worker now (F-13 closed in source); `auth.renew` too.
* Push body > 8 MiB: axum 413 vs Go 400. Per-node replay guard (same limit as Go).
* Delivered body not HTML-escaped inside re-encoded objects in earlier code; **fixed** by `contract.rs::go_compact` (audit 4): Go's `json.Marshal` compacts and HTML-escapes `<>&`, U+2028/9 (outbox member is the ZSET identity, so a dual run would create two entries per event).
* Park classification recognises `WRONGTYPE` only (Go also counts a generic `ERR ` reply except max-clients/OOM): parks less, never more.
* `ws_route_stuck_seconds` set on a 1 s ticker in Rust (Go at scrape time); `parkedAt` has millisecond precision (Go nanoseconds); `kafka_consumer_oldest_inflight_event_age_seconds` moves only on fetch/commit.
* OpenTelemetry consumer spans/`traceparent` propagation not ported (D-I8); Go runtime/process collectors (`go_*`, `process_*`) absent; panic recoverer absent (a handler panic aborts only that task; no 500).
* Event JSON keys exact-case (Go `encoding/json` case-insensitive; producers emit exact names); top-level JSON `null` is "unparseable" in Rust (Go: no recipients, no metric).
* Offline-grace and batching windows use a spawned timer per org (Go `time.AfterFunc`): same semantics, no shutdown test.

### Not implemented / 501 paths and why

* **Redis Cluster**: `bliss-redis` is one multiplexed connection; a multi-node `REDIS_CLUSTER_URLS` / comma-separated `REDIS_URL` is **refused at startup** (gateway, delivery-svc, outbox-redrive) with an explicit message. Needs the `redis` crate `cluster-async` feature (new transitive crates, dev-host build to update `Cargo.lock`) and slot-aware pipelines/Lua (cluster variants of the presence scripts exist). Go builds a `ClusterClient` from several `REDIS_URL`s and hash-tags keys only then. Rust delivery-svc always writes UNTAGGED keys.
* **HTTP server timeouts** (Go `ReadHeaderTimeout 10 s`, `Read/WriteTimeout 15 s`, `IdleTimeout 60 s`; delivery-svc listener 10/15/15/60 s): `axum::serve` does not expose them; needs a hyper-util connection-builder wrapper.
* **OpenTelemetry** (no OTel crate in the lock), recoverer middleware, `tracing.Init`.
* Not started anywhere: nothing of `internal/server`'s socket loop is verified against Go beyond the above.
* Open small gaps: a `message.ack` id is not re-validated beyond length; `fanout.rs` commits one offset per released watermark (no 1 s pacing like routed mode).

### Owner decisions outstanding

D-I8 (OpenTelemetry workspace-wide, deferred), D-C1 (date-time crate; `contract.rs` has `parse_rfc3339_ms`/`epoch_ms`/`format_rfc3339_ms` hand-written to avoid one). No ws-gateway-specific D-ID. Open question from REQUESTS: should broadcast mode be paced (1 s commit pacing) like routed mode? **Open.**

### Verification run

Early compiled increment (2026-11-20, main gateway before the later source-only passes): `cargo check -p ws-gateway --locked` PASS (three binaries); `cargo test -p ws-gateway -p bliss-redis --locked` PASS (9 gateway lib tests, 5 gateway bin tests; the valid-token test uses a local Ed25519 JWKS server, completes an upgrade, verifies ping/pong; 6 generic Redis-client tests and the gateway Redis integration test ignored by the default runner); `tests/run-redis-tests.sh` PASS against isolated real Redis (1/1); `cargo clippy -p ws-gateway -p bliss-redis --all-targets --locked -D warnings` PASS; non-production compose overlay validation PASS; Docker build with all three binaries PASS (non-root `app` user); container smoke test against isolated Redis: `/healthz`, `/readyz`, node registration, disallowed-Origin `403`, allowed-Origin/no-token `401`. A newer MIGRATION_STATUS.md line records the Redis suites as passing 2026-11-27 and a retry-delay boundary matrix and SIGTERM unit tests.

Not run: live Go/Rust differential, Kafka integration/rebalance, multi-node/load/failure tests; all code from 2026-11-23 (gateway-side port, delivery-svc routing, broadcast, revoke, renewal, presence, peer/signalling/authz-watch) has no compile-time or test evidence in this record. Validation still owed: Redis-backed test of `persist` partial failure (a WRONGTYPE key), `dispatch` and the pipelines (an `#[ignore]`d `tests/redis.rs` test was added: partial WRONGTYPE failure, idempotence, 100-entry trim, 120 s stale window, GET pipeline; unexecuted when written); real-Kafka test of serial commit-after-durable, rebalance, outage recovery, parking and redrive; Go-vs-Rust differential on the same recorded events (recipient sets, outbox members, scores, pushed bodies); Go-signed/Rust-verified and Rust-signed/Go-verified push round trips.

**Independent delivery-svc / outbox-redrive audit (inventory entries 15 and 16, 2026-11-25; source-only; "fixed" = changed to match Go, not built).** Severity H = data loss/outage/does not start, M = operator or dual-run would notice, L = cosmetic/edge. 27 findings; 22 fixed in source:

* **H, fixed:** (1) delivery-svc installed no tracing subscriber, discarding every `tracing::error!/warn!` incl. parked-record logs (`bin/delivery-svc.rs`); (6) a parked record with invalid base64 decoded to an EMPTY member and `outbox-redrive --apply` would have written an empty string into every recipient's outbox (`park.rs` `decode`); (17) broadcast `fanout.rs` hung instead of reconnecting after a Kafka read error (helpers stopped only on process shutdown; now a per-connection stop channel).
* **M, fixed:** (2) `ws_route_stuck_seconds` only `set()` on retry failure and stage start times overwritten (now 1 s ticker, first start kept); (3) `StuckTracker::on_commit` after every record zeroed `kafka_consumer_oldest_inflight_event_age_seconds` while later records were in flight; (4) stripped payload bytes differed from Go's compact + HTML-escaped `json.Marshal(map[string]RawMessage)`, so a dual run would create two outbox entries per event (`contract.rs` `go_compact`); (5) `Delivery` serialize over `Arc<RawValue>` needed serde `rc` (probable compile error; compile unverified); (7) `outbox-redrive` accepted only `--apply` (now also `-apply`, `-max N`, `-topic X`; the runbook form works); (8) mistyped `-topic` gave a successful empty run (now exit 2); (9) invented `REDIS_CLUSTER_URLS` (cluster now refused loudly); (10) startup topic check aborted on any topic-level metadata error (now only UnknownTopicOrPartition); (12) `ws_redis_op_duration_seconds{purpose}` children not pre-created, so `WSGatewayRedisSlow` evaluated empty until the first op.
* **L, fixed:** (11) `/readyz` 3 s bound and plain bodies; (13) partially failed outbox pipeline counted `ok`; (14) node-address cache refused inserts when full (Go prunes then drops all); (15) `null` in `members` skipped the whole event; (16) OffsetCommit per event (now highest finished offset per partition at most once a second, at batch end and on shutdown); (18) retrier wrapped persist and parking in one 5 s timeout (Go: Redis 5 s, parking 15 s); (27) `tests/redis.rs` gained an `#[ignore]`d pipelined-path test (unexecuted).
* **Open:** (19, M) rdkafka `max.poll.interval.ms` (5 min) evicts the serial consumer from the group during a Redis outage > 5 min (kafka-go heartbeats independently; no loss, rebalance churn; needs a `bliss-kafka` knob); (20, L) refusal classification narrower (WRONGTYPE only; parks less, never more); (21, L) no OTel consumer spans; (22, L) no HTTP server timeouts on the health/metrics listener and no `go_*`/`process_*` collectors; (23, L) `kafka_consumer_oldest_inflight_event_age_seconds` moves only on fetch/commit (Go relies on `ws_route_stuck_seconds`, which the `gateway.yml` alert reads); (26, L) `deploy/docker-compose.redrive.yml` starts delivery-svc without `WS_GATEWAY_PUSH_SIGNING_KEY` or `WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH`, which the binary refuses (as Go does).
* **Accepted / inherited:** (24) exact-case JSON keys vs Go case-insensitive, top-level `null` unparseable; (25) a per-node push batch carries one payload copy per recipient and the gateway rejects > 8 MiB / > 50,000 recipients permanently (same in Go; recipients still get the event from the replay outbox).

Verified equal by side-by-side reading (no change): topic list, group `delivery-svc`, `latest` start, commit after durable; recipient routing table, dedupe, compact `message.created` record (0x01 + two UUIDs), score from `occurredAt`; outbox write (`outbox:user:<id>` ZADD / `ZREMRANGEBYRANK 0 -101` / `EXPIRE 86400`, chunks of 500, 4 parallel; "100 entries / 24 h" are `maxReplayHard` / `outboxTTL`); routing lookup (`presence:u:<id>` from now-120 s; the earlier 30 s window, wall-clock score, untagged cluster key, whole-batch re-read on push refusal, and missing parking/timeouts/give-up/stuck gauge were fixed in the 2026-11-23 rewrite); async push (queue 128, 256 workers, 3 attempts, retry only on transport/429/5xx); park policy; signed push headers; metric names/labels/buckets; redrive validation, 24 h expiry, dry run, exit codes. Not covered: `hydrate.rs`, the gateway side of `/internal/push`, presence, other gateway files.

### Deployment and rollback

`rust-services/ws-gateway/Dockerfile` builds all three binaries into one non-root image (no `HEALTHCHECK`/`EXPOSE`; F-D1). Operator overlay `rust-services/ws-gateway/deploy/docker-compose.redrive.yml` (non-production only; set `WS_GATEWAY_INTERNAL_TOKEN` to a non-empty local secret); `docker-compose.rust.d/ws-gateway.yml` is the `make prod-deploy` overlay (image `.../ws-gateway-rust:${IMAGE_TAG:-latest}`, healthcheck `/app/ws-gateway healthcheck` = HTTP 200 from `/readyz` on `$PORT` default 8080, i.e. Redis PING; env/volumes/networks inherited from the legacy service). **ws-gateway is a singleton with live sockets**: a failed Rust attempt drops every connection and the fallback drops them again; clients reconnect and replay from the outbox, so pick a quiet moment. The advertised address (`WS_ADVERTISE_ADDR`, legacy `WS_NODE_ADDRESS`) must be reachable by delivery-svc, not derived from an inbound request. Rollback: leave the Rust overlay stopped / `make prod-fallback` and keep the Go gateway, delivery-svc and redrive entries; no production traffic or database change was made. Needed before the redrive overlay works: delivery-svc `WS_GATEWAY_PUSH_SIGNING_KEY` (or `WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH=true`), `WS_FANOUT_PARK_TOPIC` as wanted, and the gateway's matching `WS_GATEWAY_PUSH_VERIFY_KEY_DELIVERY_SVC` (finding 26).

### Open shared-crate requests and blockers

From `rust-services/ws-gateway/REQUESTS.md` (delivery-svc / outbox-redrive audit; none recorded as applied):

* **LOCK-EDITS:** none; no dependency added or removed in `rust-services/ws-gateway/Cargo.toml` (fixes use `tracing-subscriber`, `rdkafka`, `base64`, `serde`, `serde_json`). Separately, the 2026-11-23 TLS work added the `tls-rustls-insecure` feature to the `redis` manifest entry (needs a dev-host build to update the lock). **NEW-CRATES-NEEDED:** none.
1. `bliss-kafka` `Consumer`: expose consumer-config overrides (at least `max.poll.interval.ms`, e.g. a constructor taking extra `(key, value)` pairs); finding 19. **Open** (tree 2026-12-04: no `max.poll.interval` handling in `bliss-kafka/src`).
2. `bliss-redis`: a Redis Cluster client (Go builds a `ClusterClient` from several comma-separated `REDIS_URL`s); until then delivery-svc and outbox-redrive refuse a comma-separated `REDIS_URL`; finding 9. **Open** (no cluster feature in `bliss-redis/Cargo.toml`, tree 2026-12-04).
3. `bliss-redis` `RedisError`: carry the error kind/prefix so `is_rejected` reproduces Go's classification (WRONGTYPE and generic `ERR ` except max-clients/OOM; `durable/classify.go:44-66`); finding 20. **Open.**
4. `bliss-kafka::stuck`: optional periodic refresh of the in-flight age; finding 23. **Open.**

Questions to the lead (all **Open**): (a) gateway interoperability: key hash-tagging must follow the same rule in `bin/ws-gateway.rs`/`gateway.rs` and delivery-svc; Rust delivery-svc writes UNTAGGED keys, so if the gateway still reads `REDIS_CLUSTER_URLS` and tags keys, `outbox:user:*`, `presence:u:*`, `node:*` disagree (the gateway now refuses a multi-node `REDIS_CLUSTER_URLS`); (b) `ws_metrics.rs::preinit()` is called by delivery-svc and zeroes (`absolute(0)`) gateway series: harmless at startup but must stay free of anything that panics without a gateway runtime; (c) `push.rs` receiver: the Rust client sends exactly `{"deliveries":[{"userId","payload"}]}` with the payload as embedded JSON and no `broadcast` key, and the gateway must treat `payload` as opaque JSON (compact-escaped bytes per finding 4); (d) `hydrate.rs` must keep decoding both the 33-byte compact record and the JSON member (now byte-identical to Go's: sorted keys, HTML-escaped, compact); (e) the redrive overlay's signing-key/verify-key variables (finding 26); (f) broadcast-mode commit pacing (above).

### Known risks

* Singleton with live sockets; first Rust attempt drops all connections.
* No differential, no Kafka/multi-node/load/failure runs; entire 2026-11-23 body of code uncompiled-in-record and untested.
* Redis Cluster unsupported (refused); HTTP server timeouts and panic recovery absent.
* Consumer eviction from the group after a Redis outage > 5 min (finding 19) causes rebalance churn.
* Replay guard is per node and per process (same as Go); duplicate events possible (client dedup required).

#### Audit findings (2026-11-24)

Per-entry findings F-ws-01..12 (ws-gateway), F-del-01..06 (delivery-svc), F-red-01..06 (outbox-redrive), plus the delivery audit table (#19-#26). **Closed 5 (+ #26):** F-ws-01 (SIGTERM: `ws_gateway::shutdown::shutdown_signal`, used by the bin), F-ws-12 (DOC-ONLY PASS rows superseded by the Redis integration suites), F-del-01, F-del-03 (parker uses `spawn_blocking`), F-red-06; #26 (overlay env) was already fixed. **Already in Known risks:** F-ws-04, F-ws-02, F-ws-03 (also F-notif-03), #19. **Open or Unknown, not in Known risks:**

* **F-ws-04 detail.** The gateway still reads `REDIS_CLUSTER_URLS` first (`bin/ws-gateway.rs:1363`), a variable no legacy code reads.
* **F-ws-05 Medium.** The production refusal remains (`bin/ws-gateway.rs:1392`; owner decision: opt-in). With `WS_ADVERTISE_ADDR` set and neither `WS_GATEWAY_PUSH_SIGNING_KEY` nor the legacy flag the Rust gateway refuses to boot (Go logs an error).
* **F-ws-06 Medium. Unknown.** Startup differences: a routed gateway without `WS_GATEWAY_PUSH_VERIFY_KEY_DELIVERY_SVC` only logs; the first node registration failure is fatal; `env_bool` accepts fewer spellings than delivery-svc; `WS_FANOUT_PARK_AFTER_S=0` becomes 900 s; default `WS_MAX_CONNECTIONS` 12,000 vs Go 50,000.
* **F-ws-07 Low.** A legacy client with a failed hydrate gets no 1013 close frame. **F-ws-08/-09 Low.** `/presence/query` is a cross-org online oracle and the token may be in the query string (both preserved from Go). **F-ws-10 Info.** One async `Mutex<HashMap>` hub held while iterating.
* **F-ws-11 Low (F-X-13).** The prod compose uses `wget` healthchecks and `/usr/local/bin/delivery-svc`; the Rust image has a `healthcheck` subcommand (compiled, never run in a container) but no `HEALTHCHECK`/`EXPOSE`; the overlay supplies the probe.
* **F-del-02 / F-red-04 Medium.** delivery-svc and outbox-redrive call `Redis::open` and ignore `REDIS_CA_CERT`/`REDIS_TLS_SKIP_VERIFY` (only the gateway uses `open_with_tls`); production Redis is plain today.
* **Delivery audit #20-#25.** #20 only `WRONGTYPE` is a refusal (`bliss-redis/src/lib.rs:43-47`); #21 no OTel consumer spans; #22 no HTTP timeouts on the health listener; #23 stuck gauge moves only on fetch/commit; #24 accepted JSON-case differences; #25 per-node batch copies the payload per recipient (8 MiB / 50,000 cap, inherited). F-del-04..06 Low: `parkedAt` ms vs ns, async commit, stale doc counts.
* **Redrive.** F-red-01 Low: `-apply=true` is rejected (`-apply` works). F-red-02 Low: Ctrl-C only (`outbox-redrive.rs:167`), no SIGTERM. F-red-03 Low: `Record::outbox_bytes()` swallows decode errors (`park.rs:85`), safe only because `classify` runs first. F-red-05 Info: a read error aborts the run.
