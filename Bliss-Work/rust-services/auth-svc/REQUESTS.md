# auth-svc requests to the lead

STATUS: nothing here was compiled or tested. The lead applies these; the auth-svc agent edited none of them.

## LOCK-EDITS

New workspace member: add `"auth-svc"` to `rust-services/Cargo.toml` `members`, and a `[[package]] name = "auth-svc"` entry to `Cargo.lock`.
Every dependency below is ALREADY in `Cargo.lock` (checked by name/version); only the new package node's dependency list changes.

`[dependencies]` of `auth-svc` (the whole manifest is new; versions as in `auth-svc/Cargo.toml`):

* workspace: `argon2`, `getrandom`, `hmac`, `metrics`, `regex`, `reqwest`, `serde`, `serde_json`, `sha2`, `sqlx`, `thiserror`, `tokio`, `tracing`, `uuid` (features `v4`, `v7`, `serde`)
* external, already locked: `axum 0.8`, `base64 0.22`, `form_urlencoded 1`, `futures-util 0.3`, `metrics-exporter-prometheus 0.16`, `percent-encoding 2`, `redis 1.8` (features `script`, `tokio-comp`, `tokio-rustls-comp`, no defaults), `ring 0.17`, `sha1 0.10`, `tracing-subscriber 0.3`
* path: `bliss-auth`, `bliss-authz`, `bliss-config`, `bliss-crypto` (feature `postgres`), `bliss-db` (feature `system-scope`), `bliss-error` (feature `axum`), `bliss-http-metrics`, `bliss-internal-auth`, `bliss-kafka`, `bliss-observability`, `bliss-outbox`, `bliss-redis`

`[dev-dependencies]`: `http-body-util 0.1`, `tower 0.5` (feature `util`).

Notes: `futures-util`, `percent-encoding`, `form_urlencoded`, `sha1`, `hmac`, `bliss-internal-auth`, `bliss-observability` are declared for the modules still to be written (internal routes, TOTP, password reset links) or are used lightly; drop any the lead finds unused after the first compile. The `redis` dependency is used directly because `bliss-redis` lacks the commands below (see SHARED-CRATE-REQUESTS).

## SHARED-CRATE-REQUESTS

0. Applied by the lead (thanks): `bliss_kafka::partitioner::Partitioner::Murmur2` and `Producer::partitioner`; `events::KafkaSink` uses `Partitioner::Murmur2` because the legacy producer is Python/aiokafka (per-key order depends on a key keeping its partition).

1. `bliss-redis`: add `publish`, a set-if-newer script (the `authz_publish._SET_IF_NEWER` Lua), non-transactional pipelines of `SET .. EX` / `DEL` / `PUBLISH`, `INCR`, `EXPIRE`, `TTL`, `HSET`/`HGETALL`/`HINCRBY`, `EVAL` returning an integer. auth-svc carries its own `src/redisx.rs` for these until then. It also relies on `bliss-redis` having installed the rustls `ring` crypto provider (it is installed by `AuthzGuard::build` -> `Redis::open` at startup); `redisx` does not install one itself.
2. `bliss-outbox-worker`: `Publish::publish` must receive the outbox ROW ID (and ideally the parsed payload) so a service can apply a per-row transform before producing. auth-svc strips `resetUrl`/`verifyUrl`/`inviteUrl`/`ownerEmail`/`recipientEmail` from 7 secret event types and adds `outboxId` (legacy `_redact_for_publish`), which needs the row id. Until then auth-svc has its own `events::Poller` (same advisory lock, claim, oversize, attempt rules; 60 s backoff cap as legacy auth-svc, the shared crate caps at 30 s).
3. `bliss-db`: a typed `Tx::rescope(Tenant)` (bypass -> one org inside the same transaction). The legacy create-org flow probes the slug under bypass, then turns bypass off and binds the new org in the SAME transaction; `dbx::rescope_to_org` issues the two `set_config` statements by hand.
4. `bliss-authz`: none needed (`allow_admins`, `org_suspended`, `RearmOnReject` already exist). Observation: the guard's metric `authz_check_total{service="auth-svc"}` is emitted by `GuardOptions::new`.
5. `bliss-auth`: none needed. auth-svc re-composes `jwt::decode` + `JwksCache` + `AuthzGuard` in `security::verify_bearer` because legacy auth-svc answers `missing kid` and `incomplete claims` where `Authenticator` answers `unknown signing key` / `missing claims`. If the lead prefers one flow for all services, `Authenticator` would need a strict-kid option and configurable claim messages.

## NEW-CRATES-NEEDED

* `axum` `multipart` (`multer`) is not in the lock: `routes/invites_batch.rs` parses `multipart/form-data` by hand and CSV by hand. If the lead prefers the crates, they replace `parse_multipart` / `parse_csv`.

* CAPTCHA image rendering (`routes/captcha_image.py`: Pillow + DejaVu Sans Bold, per-character distortion, warp): needs a raster/PNG + font crate (for example `image` + `ab_glyph`, or `png` + `ab_glyph`); none is in `Cargo.lock`. Blocks `GET /auth/captcha` only; validation is ported.
* `.xlsx`/`.xls` invite import goes through doc-converter over HTTP (`reqwest`, locked); TXT/CSV import needs nothing new. No crate needed.
* Slug transliteration (`python-slugify` uses `text-unidecode`): a transliteration crate (for example `deunicode`) would make non-ASCII org names slug like legacy. Not locked; ASCII-only behaviour is implemented.

## QUESTIONS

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
