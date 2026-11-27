# auth-svc migration (Python/FastAPI -> Rust)

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `rust-services/auth-svc/REQUESTS.md` | [auth-svc requests to the lead](#merged-record-auth-svc-requests-to-the-lead) | `0a7c9e6bfff2e76b` |


STATUS: written without a compiler; never compiled or executed. Nothing here claims the code builds, passes a test, or matches
legacy behaviour; "intended to match" means the port was written against the cited legacy file. Legacy reference:
`services/auth-svc` (`app/`, migrations 0001-0038; 0034-0038 are applied by the shared migration runner from `services/auth-svc/migrations`, nothing is ported as SQL). Rust: `rust-services/auth-svc/` (library `auth_svc` + binary). This is the
first pass; it covers the token/session security contract and the session routes, and records precisely what remains.

## Audit of the pre-existing fragment

The fragment (`Cargo.toml`, `src/lib.rs`, `src/tokens.rs`, about 200 lines) was unregistered and inconsistent: `lib.rs` declared 20
modules (`audit`, `authz_publish`, `billing`, `captcha`, `config`, `dto`, `errors`, `events`, `jwt`, `origin`, `password`,
`presentation`, `rate_limit`, `rbac`, `routing`, `session`, `suspension`, `totp`, `validate`) of which only `tokens` existed, and its
manifest named a doc (`auth-svc-migration.md`) that did not exist. `tokens.rs` (opaque secret = 32 random bytes base64url no padding,
SHA-256 storage form, backup codes `xxxxx-xxxxx`, constant-time compare) matches `service.new_refresh_secret` / `sha256_bytes` /
`generate_backup_codes` and is kept unchanged. Everything else is new. The fragment's plan to emit no `aud` is confirmed correct:
`bliss-auth` REFUSES any truthy `aud`.

## Cross-service contracts (what other services depend on)

| Contract | Where | Value |
|---|---|---|
| Access token | `keys.rs` (`security/keys.py`) | EdDSA, header `{"alg","kid","typ":"JWT"}` (keys sorted, as PyJWT); claims in order `sub, org_id, roles, username, plan, jti, iss, iat, exp, [memberships <=24 of {o,u}], [sid], [av]`; compact JSON; TTL 300 s; issuer `JWT_ISSUER` (default `task-board`); NO `aud`; `av` an integer (D-07 moot for minting); `super_admin` only with `allow_super_admin` |
| JWKS | `GET /.well-known/jwks.json` | `{"keys":[{kty OKP, crv Ed25519, x, kid, alg EdDSA, use sig}]}`; the previous key is added during rotation (`JWT_PUBLIC_KEY_PATH_PREVIOUS` + `JWT_KID_PREVIOUS`) when its kid differs |
| Verification (auth-svc's own routes) | `security.rs` | `bliss-auth` JWT/JWKS pieces + `AuthzGuard(allow_admins=true, RearmOnReject)`; legacy details `missing kid`, `incomplete claims`; guard code as `detail` |
| Redis authz | `authz_publish.rs` | `authz:v:<user>` (set-if-newer Lua, TTL 2 h), `authz:ready` (TTL 90 s, only after a full pass), `orgsusp:<org>`=`1` (TTL 10 min; SUSPENDED/DELETION_PENDING/DELETED), pub/sub `authz:changed` `<user>:<ver>` and `orgsusp:changed` `<org>:1|0`; flush after every successful mutating request (503 `AUTHZ_PROPAGATION_PENDING`, `Retry-After: 5` on failure); reconcile every 20 s over a 15 min window with 30 s scan overlap |
| Kafka | `events.rs` | topic `auth.events`, key = `userId`; envelope `eventId`(v7) `orgId` `occurredAt`(ms, Z) `type` + non-null payload; outbox lock key `taskboard:auth:outbox-drain`; 7 secret event types stripped of `resetUrl verifyUrl inviteUrl ownerEmail recipientEmail` and given `outboxId` before Kafka |
| Audit chain | `audit.rs` | `SHA256(prev \|\| "\x1f".join([org, actor, action, target, canonical meta, at.isoformat(), seq]))`, genesis 32 zero bytes, written through `audit_append()` (0031) under `pg_advisory_xact_lock(hashtext('audit:<org>'))`; `at` comes from PostgreSQL `clock_timestamp()` rendered as Python `isoformat` |
| Column encryption | `state.rs` | `bliss-crypto` `Cryptor<AnyKek, PgDekStore>` (dev Argon2id KEK or Vault Transit), blind index `SHA-256(DATA_BLIND_INDEX_KEY)` HMAC; decrypt/encrypt run inside the org (or bypass) `Tx` |

## Legacy map and status

Legend: DONE = written (uncompiled), TODO = not written, BLOCKED = needs a decision or crate.

### HTTP routes

| Legacy | Rust | Status |
|---|---|---|
| `GET /.well-known/jwks.json`, `/healthz`, `/readyz`, `/metrics` | `routes/public.rs` | DONE |
| `POST /auth/login`, `/auth/refresh`, `/auth/logout` | `routes/auth.rs` | DONE |
| `POST /auth/orgs` (create org: placement, trial, Owner, verification mail, MFA-pending) | `routes/orgs.rs`, `routing.rs` | DONE (ops notification of capacity alerts is log-only) |
| `GET /auth/orgs/mine`, `POST /auth/orgs/{id}/switch`, `POST /auth/orgs/{id}/leave` | `routes/auth.rs`, `routes/members.rs` | DONE |
| `GET/PATCH /auth/me`, `/auth/directory`, `/auth/users`, `/auth/users/{id}` | `routes/auth.rs`, `theme.rs` | DONE |
| `/auth/sessions*` | `routes/sessions.rs` | DONE |
| `/auth/members*` (list, role, deactivate, reactivate, remove, member sessions), `GET /auth/audit` | `routes/members.rs`, `members.rs`, `rbac.rs` | DONE |
| `/auth/invites` (create/list/revoke), `/verify`, `/accept` | `routes/invites.rs` | DONE (cross-site 307 redirect included) |
| `/auth/invites/batch`, `/auth/invites/import/parse` | `routes/invites_batch.rs` | DONE (per-email transactions, 5 concurrent, `invite_batches` idempotency; hand-written multipart + CSV readers, xlsx/xls via doc-converter) |
| `GET /auth/org`, `POST /auth/org/delete`, `/delete/cancel`, `GET/POST /auth/org/mfa` | `routes/org.rs` | DONE |
| `POST /auth/org/ownership/transfer` | `routes/ownership.rs` | DONE (idempotent by `operationId`, refusals audited) |
| `/auth/password/{forgot,reset,reset/verify,change}`, `/auth/email/{verify,verify/peek,resend}` | `routes/account.rs`, `account.rs` | DONE |
| `/auth/mfa/totp/enroll/{start,confirm}`, `/backup-codes/regenerate`, `/auth/mfa/challenge/verify`, `/auth/mfa/disable` | `routes/mfa.rs`, `mfa.rs`, `totp.rs` | DONE (pyotp-compatible TOTP, replay counter, step-up, backup codes) |
| `GET /auth/captcha` | - | **IMPLEMENTED 2026-11-25** (`routes/captcha.rs`, `captcha_image.rs`, `captcha::generate_challenge`; `ab_glyph` + bundled DejaVu Sans Bold). Compiled + 21 unit tests; samples reviewed by eye. NOT validated: Redis-backed store, human/OCR legibility, differential vs the Python renderer |
| `/auth/super-admin/login`, `/me` | `routes/super_admin.rs` | DONE |
| `/auth/support` | `routes/super_admin.rs` | DONE |
| `/auth/billing/{status,handover,refresh}`, `POST /v1/integrations/aeiv/billing/webhook` | `routes/billing.rs`, `aeiv.rs`, `billing.rs` | DONE (signing, pull client, inbox, lifecycle, notices, scheduler). 2026-11-25 delta: `status` adds `subscriptionType` (+ `paymentStatus`/`paymentAmountMinor`/`autoRenew` for a complimentary org, admins only); `handover` 503 is now `BILLING_NOT_CONFIGURED`, and 409 `COMPLIMENTARY_ACTIVE` while a grant is live; the webhook counts `aeiv_webhook_rejected_total{reason}` |
| `GET /auth/billing/donations/availability`, `POST /auth/billing/donations/handover` (AEIV-hosted donations) | `routes/billing.rs`, `donation.rs`, `billing_svc.rs` | DONE 2026-11-25 (any live member; amount/org/donor read from billing-svc's record; 10 tokens/user/minute; `donation.*` events are stored then forwarded to billing-svc, never touch the subscription state machine) |
| `GET /internal/v1/orgs/{org}/entitlement` (messaging-svc's mail worker) | `routes/internal.rs` | DONE 2026-11-25 (`plan`, `suspended`, `subscriptionType`, `access`) |
| `/internal/users/{id}`, `/audit/verify/{org}`, `/keys/rotate/{org}`, `/users/reproject/{org}`, `/v1/orgs/{org}/admins`, `/outbox-events/{id}`, `/audit/file-events`, `/audit/org-setting-events` | `routes/internal.rs` | DONE |
| `POST /internal/v1/admin/exemptions/check` (billing-svc's contract) | `exemptions.rs` | DONE |
| `/admin/v1/me`, `/audit`, `/audit/verify`, `/exemptions` (list, create, check, revoke, per-exemption audit) | `routes/admin.rs` | DONE (platform admin audit chain included) |
| `/admin/v1/monitoring/{overview,services,timeseries,alerts,links}` | `routes/admin_reads.rs` + `admin_ops.rs` (Prometheus/Alertmanager over `reqwest`) | DONE (source-only) |
| `/admin/v1/overview` | `routes/admin_reads.rs` over `admin_reads.rs` | DONE (source-only); same `available:false` + reason contract as legacy, notes and filters kept |
| `/admin/v1/users`, `/workspaces`, `/workspaces/{id}`, `/platforms`, `/credits`, `/ledger`, `/modules`, `/geo`, `/visitors`, `/downloads`, `/trials`, `/currency`, `/social` | `routes/admin_reads.rs` | DONE (source-only); visitors/downloads/social stay explicitly un-instrumented, as legacy |
| `/admin/v1/alerts` (+`/scan`, `/settings`, `/{id}/ack`, `/{id}/resolve`) | `routes/admin_reads.rs` + `admin_ops.rs` (alert engine: expiring exemptions, failed logins, integrations, credit/revenue/trial/activity thresholds) | DONE (source-only); mutations written to the platform admin audit chain |
| `/admin/v1/integrations` (+PATCH `/{provider}`), `/settings` (GET, PATCH) | `routes/admin_reads.rs` | DONE (source-only) |
| `/admin/v1/export/{users,workspaces,ledger,audit}.csv` | `routes/admin_reads.rs` | DONE (source-only): formula guard, `X-Total-Count`, `X-Export-Truncated`, 5000-row cap, each export audited |

### Background work, CLIs, middleware

| Legacy | Rust | Status |
|---|---|---|
| Outbox poller (`events/poller.py`) | `events.rs::Poller` (Murmur2 partitioner, as aiokafka) | DONE |
| Authz publisher + reconcile loop + request middleware | `authz_publish.rs`, `middleware.rs` | DONE |
| Middleware stack, default + sensitive limiters | `middleware.rs`, `ratelimit.rs` | DONE (differences below) |
| `jobs/prune_refresh_tokens`, `prune_event_tables`, `redact_expired_secrets`, `expire_pending_secrets_once`, `org_delete_notices.warn_expiring` | `jobs.rs`, `routes/org.rs`, CLI subcommands in `main.rs` | DONE |
| Routing directory/placement/policy/decision/redirect/events | `routing.rs` | DONE |
| Routing CONSUMER (`routing/consumer.py`), capacity REPORTER (`reporter.py`) with boot backfill, ops alerts (`notify.py`) | `routing_workers.rs` | DONE (consumer only with a configured peer; group `auth-routing-<SITE_ID>`) |
| `jobs/purge_orgs`, `audit_archive` (+ loop), `jobs/audit_reconcile`, billing scheduler tick | `jobs.rs`, `archive.rs`, `aeiv.rs` | DONE (CLI: `purge-orgs`, `audit-reconcile`, ...) |
| `jobs/billing_sync` (advisory lock, run ledger `billing_sync_runs`, `--check`, Pushgateway metrics) + `billing/reconcile.py` (feed checkpoints 0037, persistent replay 0038, donation reconciliation) | `billing_sync.rs`, `feed.rs` | DONE 2026-11-25 (source of truth for the logic; only the pure parts are tested) |
| `billing/complimentary.py` + `jobs/grant_complimentary.py` (owner-only; NO HTTP route by design) | `complimentary.rs`, `billing.rs` (`Facts::complimentary`), CLI `grant-complimentary grant\|revoke\|show` | DONE 2026-11-25 |
| `routes/rbac_policy.py` (no Owner-only admin governance), `invites*`, `members_service` | `rbac.rs`, `members.rs`, `routes/invites*.rs` | DONE 2026-11-25: `assert_admin_governance` / `ADMIN_MANAGEMENT_REQUIRES_OWNER` removed; any live admin may invite any role; an `org_admin` invite is honoured at acceptance only while its issuer is still an active admin; admin-to-admin status audits carry `meta.targetRole = "org_admin"` |
| Tracing (`tracing.py`) | - | not ported workspace-wide (D-I8) |

## Rate limits (D-06 open)

`ratelimit.rs::sensitive_rule` reproduces EVERY legacy per-endpoint number and window (`/auth/login` 10/60, `/auth/refresh` 30/60,
`/auth/orgs` 5/60, `/auth/invites/batch` 5/300, `/auth/captcha` = `CAPTCHA_RATE_LIMIT_PER_MINUTE`, `/admin/v1/alerts/scan` 10/60, ...).
That limiter was hand-written in Python (not slowapi): the key `authrl:<METHOD>:<path>:<ip>`, `INCR`/`EXPIRE`/`TTL`, `Retry-After` = remaining
TTL and the in-process fallback on Redis errors are ported as-is, so it IS bucket-compatible with running Python replicas. The slowapi
default (120/min per `user:<id>` else `ip:<ip>`, all routes, fail open, `X-RateLimit-*`) is NOT: its key text/algorithm are library
internals, so it is a fixed-window `INCR` (`auth-svc:ratelimit:<key>:<window>`); in a mixed rollout a caller can get up to 2x, and `Retry-After`
on 2xx is absent (D-I2 pattern). The client IP is the rightmost-minus-`TRUSTED_PROXY_HOPS` `X-Forwarded-For` entry.

## Differences from legacy (deliberate or unavoidable)

1. Body larger than 1 MiB WITHOUT `Content-Length` is cut by axum's body limit, not by the streaming check (413 either way, body text differs).
2. `HEAD` on a GET route is served (axum) where FastAPI answers 405.
3. Org slugs are ASCII-only (non-ASCII letters act as separators); legacy transliterates with `text-unidecode`. Names that are entirely non-ASCII slug to `org`.
4. `EmailStr` rejection text after `value is not a valid email address:` is approximated; acceptance rules are an approximation of `email-validator` (no IDN/punycode, no deliverability check).
5. 422 bodies carry `type`/`loc`/`msg` only (auth-svc drops `input`/`ctx`); messages follow pydantic v2 for the supported rules (`missing`, `string_type`, `string_too_short/long`, `int_parsing`, `greater_than_equal`, `less_than_equal`, `bool_parsing`, `json_invalid`, theme/avatar rules); less common pydantic shapes are not reproduced.
6. Timestamps are formatted by PostgreSQL (`dbx::iso_z`, `isoformat`); `now()` is the transaction start where Python used a wall-clock read at the call.
7. Raw non-UUID ids reaching a `uuid` column answer 400 `invalid request` (legacy `DataError` handler); this is reproduced for the routes ported so far.
8. `Set-Cookie` attribute order follows Python's `http.cookies` (`HttpOnly; Max-Age; Path; SameSite; Secure`).
9. The CAPTCHA store/validation, JWKS fetch (`bliss-auth` `HttpJwksFetcher`, 3 s, breaker) and DEK cache come from shared crates with their own documented differences.

### Admin read-model differences and notes
* `adminsrc.rs` is the single boundary for the two read-only databases (telemetrydb, billingdb): one lazy service-local `sqlx::PgPool` each, configured as legacy `admin/db.py` (max 4 = pool 2 + overflow 2, 1800 s recycle, `statement_timeout=30000`, `SET TRANSACTION READ ONLY` per use, 30 s availability cache with required-table checks). It is not a `bliss-db` pool (REQUESTS.md question 9). Telemetry reads additionally `set_config('app.bypass_rls','on',true)`, as legacy.
* TLS: legacy maps any non-`disable` sslmode to a verifying SSL context; `adminsrc::normalize_sslmode` maps those to `verify-ca` (keeps `verify-full`). Whether sqlx's `verify-ca` is behaviourally identical to the Python context (hostname check) is unverified.
* `list_users` decrypts email and display name with the service `Cryptor`. Legacy builds this through the `cryptor` factory and appears to misuse it; the Rust code implements the evident intent. Flagged for review, not decided.
* Cross-database "joins" are two-step intersections of ids, as legacy. No timestamps are parsed in Rust (D-C1); every date range is resolved and formatted by PostgreSQL.
* Legacy shutdown disposal of the admin engines is not ported (pools drop on exit).

## Owner-decision blockers

* D-06: see above (only the default 120/min limiter is affected).
* D-07: moot for minting; verifiers (shared crates) follow Python.
* D-04: nothing in code; `audit_append()` is the only write path.
* BW2-03: no crypto/auth contract changed; port is exact.
* D-C1: no date-time crate; PostgreSQL formats and compares all timestamps.
* CAPTCHA image: implemented 2026-11-25 (see the route table); remaining work is validation, not code.

## Files written (all uncompiled)

`Cargo.toml`, `Dockerfile`, `Dockerfile.dockerignore`, `REQUESTS.md`; `src/`: `lib main config error validate pyjson dbx password tokens keys security state service session_events audit events authz_publish redisx ratelimit middleware billing captcha mfa theme account totp rbac members routing routing_workers jobs archive aeiv exemptions adminsrc admin_reads admin_ops` `.rs`; `src/routes/`: `mod auth public sessions account mfa members invites invites_batch org orgs ownership internal billing super_admin admin admin_reads` `.rs`. About 14 000 lines. Unit tests are inline `#[cfg(test)]` modules over pure logic only (JSON rendering, audit/admin-audit hashing, key/JWT round trip against `bliss_auth::jwt::decode`, TOTP RFC 6238 vectors, AEIV signature round trips, rate-limit table, origin/CORS rules, cookies, state machine, placement/route decisions, theme parsing, CAPTCHA store, multipart/CSV readers, archive chain recomputation). No PostgreSQL/Redis/Kafka test and no `tests/` directory exist yet.

## Operational CLI (`auth-svc <command> [--dry-run]`)

`prune-refresh-tokens`, `prune-event-tables`, `redact-expired-secrets`, `expire-pending-secrets-once` (one-time), `warn-expiring-org-deletions`, `purge-orgs`, `billing-sync [--check [--max-age-minutes N]]` (exit 1 when a step failed or, with `--check`, when no completed run is recent; 0 and a log line when another run holds the advisory lock; 2 on bad arguments), `grant-complimentary grant --org-id ID --expect-org-name NAME --seats N [--plan monthly|annual] [--years N] --reason TEXT [--authority TEXT] [--dry-run] | revoke --org-id ID --reason TEXT [--authority TEXT] [--dry-run] | show --org-id ID` (JSON on stdout, `refused: ...` + exit 2 on a refused request), `audit-reconcile [--org <uuid>] [--anchor]` (exit 0/1/2), plus `healthcheck`. The server additionally runs the outbox poller (Murmur2 partitioner, as aiokafka), the authz reconcile loop, the audit-archive exporter, the capacity reporter and (with a configured peer) the routing consumer.

## Remaining work, in priority order

1. Compile and fix this tree (a large first-compile error list is to be expected); wire the workspace member and `Cargo.lock` (REQUESTS.md); write Postgres/Redis/Kafka tests (`tests/` + `run-postgres-tests.sh` pattern) and parity tests against legacy (token claims, refresh reuse matrix, authz publication, audit hash vectors, AEIV signature vectors).
2. `/admin/v1/*` read models are written but need a first compile and a parity pass against the legacy JSON (shapes were transcribed from `app/admin/*.py`, never diffed); their SQL (telemetrydb `activity_daily`/`activity_events`/`user_sessions`, billingdb `credit_ledger`/purchases/trials, authdb `admin_alerts`/`admin_alert_settings`/`admin_integrations`/`admin_settings`) must be validated on a dev host against real schemas, including the `::bigint`/`::float8` casts and `to_regclass` required-table checks.
3. `GET /auth/captcha`: DONE 2026-11-25 (validation pending).
4. Hardening noted in the code: tracing/OTel (workspace-wide), `notify_deleted` is written but not yet called by the purge flow (legacy does not call it from `purge_orgs` either; kept for the billing-deleted flow).

## 2026-11-25 delta port (complimentary subscriptions, billing sync, AEIV feed, donations, RBAC)

Ported against `/tmp/.../scratchpad/delta/auth-svc.diff` (snapshot the port was written from -> current legacy). New config (names and defaults as legacy): `DONATIONS_ENABLED` (true), `DONATION_RECONCILE_MIN_AGE_MINUTES` (5, >=1), `DONATION_RECONCILE_MAX_AGE_DAYS` (30, >=1), `DONATION_RECONCILE_BATCH` (200, 1..500), `AEIV_FEED_LOOKBACK_MINUTES` (120, 5..10080); out-of-range values fail startup by NAME (pydantic's message text is not reproduced). `BILLING_INTERNAL_BASE`/`BILLING_INTERNAL_TOKEN` already existed.

Tested in Rust (no database): the resolver for every grant state (live, not started, expired, revoked, grant without period end, no grant) with exact timestamps, UTC civil arithmetic and `add_years` (29 February), grant term validation, CLI argument parsing and output shapes, donation claims, the donation request/ownership/payable rules, feed page validation (`usable`) and ledger stats, tick counts, metric lines, the billing-svc client and the AEIV pull client against in-process fake servers (signature verified over method, path+query and sha256(body)), the entitlement endpoint body, the RBAC matrix, config bounds.

NOT verifiable without a real PostgreSQL / Kafka / AEIV (the legacy integration suite `test_complimentary`, `test_billing_sync_job`, `test_donation_flow`, `test_aeiv_feed_*` is the oracle and has NOT been run against this code): every SQL statement of `complimentary.rs`, `feed.rs`, `billing_sync.rs`, the grant/takeover/conflict branches of `aeiv::apply`, the advisory-lock behaviour, RLS interaction of the new tables, and the Pushgateway push.

Known differences from legacy: (1) the tick retries any internal (500) failure per org three times (legacy: only dropped-connection errors); (2) a database failure while storing a pulled snapshot is reported to the scheduler as an AEIV failure (500) and holds the suspension back, where legacy would raise; (3) `billing_sync_done` logs the stats as one JSON field; (4) CLI JSON is `serde_json` pretty output (non-ASCII not `\u`-escaped); (5) `str.casefold()` is approximated by lower-casing with `ss` for `ß`; (6) the donation-pass `failed` branch of the job (an unexpected exception inside reconciliation) does not exist because the Rust function cannot raise; (7) the recorded failure text of an inbox event that billing-svc could not be reached for is `ApiErr: billing_svc_<status>_<code>`, legacy `BillingSvcError: ...`; (8) `--check` reads only the database and does not need signing keys or Redis (legacy skips `init_cryptor` for it too).


---

## Merged record: auth-svc requests to the lead

> **Former file:** `rust-services/auth-svc/REQUESTS.md` (last modified 2026-11-25, SHA-256 `0a7c9e6bfff2e76b…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

STATUS: nothing here was compiled or tested. The lead applies these; the auth-svc agent edited none of them.

### LOCK-EDITS

New workspace member: add `"auth-svc"` to `rust-services/Cargo.toml` `members`, and a `[[package]] name = "auth-svc"` entry to `Cargo.lock`.
Every dependency below is ALREADY in `Cargo.lock` (checked by name/version); only the new package node's dependency list changes.

`[dependencies]` of `auth-svc` (the whole manifest is new; versions as in `auth-svc/Cargo.toml`):

* workspace: `argon2`, `getrandom`, `hmac`, `metrics`, `regex`, `reqwest`, `serde`, `serde_json`, `sha2`, `sqlx`, `thiserror`, `tokio`, `tracing`, `uuid` (features `v4`, `v7`, `serde`)
* external, already locked: `axum 0.8`, `base64 0.22`, `form_urlencoded 1`, `futures-util 0.3`, `metrics-exporter-prometheus 0.16`, `percent-encoding 2`, `redis 1.8` (features `script`, `tokio-comp`, `tokio-rustls-comp`, no defaults), `ring 0.17`, `sha1 0.10`, `tracing-subscriber 0.3`
* path: `bliss-auth`, `bliss-authz`, `bliss-config`, `bliss-crypto` (feature `postgres`), `bliss-db` (feature `system-scope`), `bliss-error` (feature `axum`), `bliss-http-metrics`, `bliss-internal-auth`, `bliss-kafka`, `bliss-observability`, `bliss-outbox`, `bliss-redis`

`[dev-dependencies]`: `http-body-util 0.1`, `tower 0.5` (feature `util`).

Notes: `futures-util`, `percent-encoding`, `form_urlencoded`, `sha1`, `hmac`, `bliss-internal-auth`, `bliss-observability` are declared for the modules still to be written (internal routes, TOTP, password reset links) or are used lightly; drop any the lead finds unused after the first compile. The `redis` dependency is used directly because `bliss-redis` lacks the commands below (see SHARED-CRATE-REQUESTS).

### SHARED-CRATE-REQUESTS

0. Applied by the lead (thanks): `bliss_kafka::partitioner::Partitioner::Murmur2` and `Producer::partitioner`; `events::KafkaSink` uses `Partitioner::Murmur2` because the legacy producer is Python/aiokafka (per-key order depends on a key keeping its partition).

1. `bliss-redis`: add `publish`, a set-if-newer script (the `authz_publish._SET_IF_NEWER` Lua), non-transactional pipelines of `SET .. EX` / `DEL` / `PUBLISH`, `INCR`, `EXPIRE`, `TTL`, `HSET`/`HGETALL`/`HINCRBY`, `EVAL` returning an integer. auth-svc carries its own `src/redisx.rs` for these until then. It also relies on `bliss-redis` having installed the rustls `ring` crypto provider (it is installed by `AuthzGuard::build` -> `Redis::open` at startup); `redisx` does not install one itself.
2. `bliss-outbox-worker`: `Publish::publish` must receive the outbox ROW ID (and ideally the parsed payload) so a service can apply a per-row transform before producing. auth-svc strips `resetUrl`/`verifyUrl`/`inviteUrl`/`ownerEmail`/`recipientEmail` from 7 secret event types and adds `outboxId` (legacy `_redact_for_publish`), which needs the row id. Until then auth-svc has its own `events::Poller` (same advisory lock, claim, oversize, attempt rules; 60 s backoff cap as legacy auth-svc, the shared crate caps at 30 s).
3. `bliss-db`: a typed `Tx::rescope(Tenant)` (bypass -> one org inside the same transaction). The legacy create-org flow probes the slug under bypass, then turns bypass off and binds the new org in the SAME transaction; `dbx::rescope_to_org` issues the two `set_config` statements by hand.
4. `bliss-authz`: none needed (`allow_admins`, `org_suspended`, `RearmOnReject` already exist). Observation: the guard's metric `authz_check_total{service="auth-svc"}` is emitted by `GuardOptions::new`.
5. `bliss-auth`: none needed. auth-svc re-composes `jwt::decode` + `JwksCache` + `AuthzGuard` in `security::verify_bearer` because legacy auth-svc answers `missing kid` and `incomplete claims` where `Authenticator` answers `unknown signing key` / `missing claims`. If the lead prefers one flow for all services, `Authenticator` would need a strict-kid option and configurable claim messages.

### NEW-CRATES-NEEDED

* `axum` `multipart` (`multer`) is not in the lock: `routes/invites_batch.rs` parses `multipart/form-data` by hand and CSV by hand. If the lead prefers the crates, they replace `parse_multipart` / `parse_csv`.

* CAPTCHA image rendering (`routes/captcha_image.py`: Pillow + DejaVu Sans Bold, per-character distortion, warp): needs a raster/PNG + font crate (for example `image` + `ab_glyph`, or `png` + `ab_glyph`); none is in `Cargo.lock`. Blocks `GET /auth/captcha` only; validation is ported.
* `.xlsx`/`.xls` invite import goes through doc-converter over HTTP (`reqwest`, locked); TXT/CSV import needs nothing new. No crate needed.
* Slug transliteration (`python-slugify` uses `text-unidecode`): a transliteration crate (for example `deunicode`) would make non-ASCII org names slug like legacy. Not locked; ASCII-only behaviour is implemented.

### QUESTIONS

0. The audit archive (`archive.rs`) opens a SECOND PostgreSQL pool with `sqlx::PgPool` directly (`AUDIT_ARCHIVE_DATABASE_URL`, INSERT/SELECT-only role) because `bliss-db` is tenant/system-scoped to one database; confirm that is acceptable or provide a `bliss-db` constructor for an unscoped read/append pool.

1. D-06 (open): the sensitive per-endpoint limiter is bucket-compatible with Python (`authrl:<METHOD>:<path>:<ip>`, same numbers); only the slowapi default limit (120/min) is not. Confirm option A/B/C for it. Until then it is a fixed-window `INCR` (`auth-svc:ratelimit:<key>:<window>`), global per key, fail open, and a mixed rollout can allow up to 2x.
2. D-07: `av` is only ever minted as an integer, so the float question is moot for minting; verifiers follow Python (reject `2.0`). Confirm no consumer needs a float `av`.
3. D-04 (open): `audit_append()` is called exactly as legacy; whether `scripts/provision-audit-roles.sql` has been run in production decides whether the application role may still INSERT into `audit_log` directly (this service never does).
4. BW2-03 (open): no crypto/auth contract was changed. The ported token contract (claims, kid/JWKS, no `aud`) and the envelope encryption (via `bliss-crypto`, dev KEK or Vault Transit) follow legacy exactly.
5. D-C1 (open): no date-time crate was added; every timestamp is formatted/compared by PostgreSQL.
6. Org-slug transliteration and the exact text of `EmailStr` rejections (pydantic/email-validator) are approximated; confirm that is acceptable or supply `deunicode` / an email-validator port.
7. Should the legacy `Instrumentator` metric names be kept (`bliss_http_metrics::instrument` is wired as the outermost layer, as for the other Python ports)?

9. `/admin/v1/*` read models (`src/adminsrc.rs`): telemetrydb and billingdb are separate PostgreSQL databases read read-only by legacy `app/admin/db.py`. `bliss-db` is single-database, so `AdminSources` holds one lazy service-local `sqlx::PgPool` per database (`TELEMETRY_DATABASE_URL` / `BILLING_DATABASE_URL`, each derived from `AUTH_DATABASE_URL` with the database name replaced when unset), configured exactly as legacy: max 4 connections (pool 2 + overflow 2), 1800 s max lifetime, `statement_timeout=30000`, `SET TRANSACTION READ ONLY` for every use, non-`disable` sslmode mapped to certificate verification (`verify-ca`; `verify-full` kept), 30 s cached availability check (`to_regclass` on the required tables). Same shape as question 0: please confirm this is acceptable or provide an unscoped read-only pool constructor in `bliss-db` (it could also carry the audit-archive pool). The telemetry pool sets `app.bypass_rls=on` inside the transaction, as legacy.
10. `admin_reads::list_users` decrypts email and display name with the service `Cryptor`; legacy appears to call the `cryptor` factory incorrectly there (so the legacy list may degrade). The Rust code implements the intended behaviour. Confirm the intent, or say the legacy output must be reproduced as is.
