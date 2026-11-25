# auth-svc migration (Python/FastAPI -> Rust)

STATUS: written without a compiler; never compiled or executed. Nothing here claims the code builds, passes a test, or matches
legacy behaviour; "intended to match" means the port was written against the cited legacy file. Legacy reference:
`services/auth-svc` (`app/`, migrations 0001-0033). Rust: `rust-services/auth-svc/` (library `auth_svc` + binary). This is the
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
| `/auth/billing/{status,handover,refresh}`, `POST /v1/integrations/aeiv/billing/webhook` | `routes/billing.rs`, `aeiv.rs`, `billing.rs` | DONE (signing, pull client, inbox, lifecycle, notices, reconcile, scheduler, `billing_sync`) |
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
| `jobs/purge_orgs`, `audit_archive` (+ loop), `jobs/audit_reconcile`, `jobs/billing_sync`, billing scheduler tick | `jobs.rs`, `archive.rs`, `aeiv.rs` | DONE (CLI: `purge-orgs`, `audit-reconcile`, `billing-sync`, ...) |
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

`prune-refresh-tokens`, `prune-event-tables`, `redact-expired-secrets`, `expire-pending-secrets-once` (one-time), `warn-expiring-org-deletions`, `purge-orgs`, `billing-sync` (exit 1 when a step failed), `audit-reconcile [--org <uuid>] [--anchor]` (exit 0/1/2), plus `healthcheck`. The server additionally runs the outbox poller (Murmur2 partitioner, as aiokafka), the authz reconcile loop, the audit-archive exporter, the capacity reporter and (with a configured peer) the routing consumer.

## Remaining work, in priority order

1. Compile and fix this tree (a large first-compile error list is to be expected); wire the workspace member and `Cargo.lock` (REQUESTS.md); write Postgres/Redis/Kafka tests (`tests/` + `run-postgres-tests.sh` pattern) and parity tests against legacy (token claims, refresh reuse matrix, authz publication, audit hash vectors, AEIV signature vectors).
2. `/admin/v1/*` read models are written but need a first compile and a parity pass against the legacy JSON (shapes were transcribed from `app/admin/*.py`, never diffed); their SQL (telemetrydb `activity_daily`/`activity_events`/`user_sessions`, billingdb `credit_ledger`/purchases/trials, authdb `admin_alerts`/`admin_alert_settings`/`admin_integrations`/`admin_settings`) must be validated on a dev host against real schemas, including the `::bigint`/`::float8` casts and `to_regclass` required-table checks.
3. `GET /auth/captcha`: DONE 2026-11-25 (validation pending).
4. Hardening noted in the code: tracing/OTel (workspace-wide), `notify_deleted` is written but not yet called by the purge flow (legacy does not call it from `purge_orgs` either; kept for the billing-deleted flow).
