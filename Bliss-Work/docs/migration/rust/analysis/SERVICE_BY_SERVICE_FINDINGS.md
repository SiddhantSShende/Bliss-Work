# SERVICE_BY_SERVICE_FINDINGS

> **Consolidated 2026-11-26.** The former `LEGACY_TO_RUST_PARITY_REPORT.md` (a near-duplicate of this file) is merged at the end as [Merged record: LEGACY_TO_RUST_PARITY_REPORT (unique content only)](#merged-record-legacy_to_rust_parity_report-unique-content-only).


Detailed technical findings for each of the 16 inventory entries (classification, surface inventory, parity table, numbered findings with severity and location, security notes, build readiness, tests, claim verification, owner decisions, limitations). Entries are in inventory order. Cross-cutting findings that affect several entries follow at the end; the shared-crate/build findings (F-X-*) are in `MASTER_MIGRATION_AUDIT.md` (section "Merged record: CROSS_SERVICE_ARCHITECTURE_AUDIT") and `MASTER_MIGRATION_AUDIT.md` (section "Merged record: BUILD_AND_DEPENDENCY_READINESS").

Provenance: audit 2026-11-24; target `/home/blisswork/work/rust-migration-wc/Bliss-Work/` (source manifest `AUDIT_SOURCE_MANIFEST.sha256`); legacy git HEAD `63ecf26b`. Read-only; nothing compiled or executed. Section text below was produced by independent per-entry auditors and spot-verified by the lead (Cargo.lock, `ssl.minimum.tls.version`, SIGTERM handling, captcha route absence, lettre absence were re-checked directly). Paths are relative to `Bliss-Work/` of the working copy unless absolute. `R/` = `rust-services/<svc>`, `G/` = legacy Go service dir.

---
## 1 auth-svc

### Classification: PARTIALLY_IMPLEMENTED

107 of the 108 legacy HTTP routes are registered and have real bodies (no 501 / `todo!` / `unimplemented!` / stub in `rust-services/auth-svc/src`). The one missing route is `GET /auth/captcha` (`rust-services/auth-svc/src/routes/mod.rs` has no such route; `captcha.rs:9-10` and `lib.rs:28` say so). Login and registration both REQUIRE a CAPTCHA by default (`config.rs:175` `CAPTCHA_ENABLED` default true; exempt platforms only `macos,ios`, `config.rs:180`; `/auth/orgs` never exempt, `routes/orgs.rs:56`). So with the CAPTCHA route absent, every non-macOS/iOS login and every sign-up answers 400 `invalid or expired captcha`, unless the operator sets `CAPTCHA_ENABLED=false` (a security downgrade, not a parity). That alone prevents FULLY_IMPLEMENTED_UNVALIDATED. Beyond it: the code was never compiled (`Cargo.toml:15-17`, doc header), the working-copy `Cargo.lock` is structurally corrupt (F-auth-02), there is no `tests/` dir, no DB/Redis/Kafka/HTTP/differential test, no auth-svc evidence artifact, no CI job and no deploy overlay. The completion matrix row (`MIGRATION_STATUS.md (section "Merged record: Inventory completion matrix (16 entries)"):13`) says SOURCE_IMPLEMENTED_UNVALIDATED while listing the CAPTCHA image as missing; those two statements are in tension (a required user-facing route is absent).

### Surface inventory

| Item | Legacy (Python, `services/auth-svc/app` + `services/shared/*`) | Rust (`rust-services/auth-svc`) |
|---|---|---|
| LOC | app 21,369 py lines (+ 3,495-line vendored font); tests 14,584 lines (49 test files + 40 under `tests/integration`) ; shared libs used ~1,690 | src 16,987 lines in 38 top-level + 17 route files (`wc -l`), 100 `#[test]`/`#[tokio::test]` fns inline, `tests/` absent |
| HTTP routes (method+path) | 108 (enumerated below) + Instrumentator `/metrics` | 108 registered (`routes/mod.rs:31-133`) = 107 legacy + `/metrics`; missing: `GET /auth/captcha` |
| In-process workers | outbox poller, routing consumer (only with peers), capacity reporter, authz reconcile loop, audit-archive exporter (`main.py:97-110`) | all five spawned `main.rs:133-153` (consumer only with peers, `main.rs:140`) |
| CLIs (`python -m app.jobs.*`) | 7: prune_refresh_tokens, prune_event_tables, redact_expired_secrets, expire_pending_secrets_once, purge_orgs, audit_reconcile, billing_sync | 9 subcommands `main.rs:158-209` (the 7 + `warn-expiring-org-deletions` + `healthcheck`); invocation form differs (`auth-svc <cmd>`) |
| Migrations | 33 files (`services/auth-svc/migrations`, 2,103 lines) | reuses the same dir; Dockerfile copies it (`Dockerfile:12,24`); runner = `bliss_db::migrate::run` |
| Workspace registration | n/a | `rust-services/Cargo.toml` members includes `"auth-svc"` (line ~36); `Cargo.lock` has a hand-written `auth-svc` package (line 165) but see F-auth-02 |
| Dockerfile | `services/auth-svc/Dockerfile` | `rust-services/auth-svc/Dockerfile` + `.dockerignore` (present, never built) |
| CI | n/a | untracked `.github/workflows/rust-services.yml`: workspace-wide fmt/clippy/test only; **no** auth-svc image build, no auth-svc parity/differential job (only a legacy-auth-svc build for crypto interop, line 142-147) |
| Deploy overlay | compose service `auth-svc` (2 replicas, python healthcheck) | **none** (every other ported service has `deploy/docker-compose.rust.yml`; auth-svc has none) |

#### Route-by-route map (legacy file:line -> Rust). All Rust rows are in `rust-services/auth-svc/src/routes/mod.rs` (route table) and the named handler module.
- public (`routes/jwks.py:22,27,36`): `GET /.well-known/jwks.json`, `/healthz`, `/readyz` -> `routes/public.rs` OK. `/metrics` (Instrumentator, `main.py:230`) -> `public.rs:metrics` OK.
- captcha (`routes/captcha.py:22`): `GET /auth/captcha` -> **MISSING**.
- auth (`routes/auth.py`): `POST /auth/orgs`(50) -> `orgs.rs`; `POST /auth/login`(253), `/refresh`(420), `/logout`(466), `GET /auth/orgs/mine`(520), `POST /auth/orgs/{id}/switch`(583), `GET|PATCH /auth/me`(703,716), `GET /auth/directory`(803), `GET /auth/users`(840), `GET /auth/users/{id}`(871) -> `routes/auth.rs`; `POST /auth/orgs/{id}/leave`(662) -> `routes/members.rs`. All present.
- sessions (`routes/sessions.py:33,70,117`): `GET /auth/sessions`, `DELETE /auth/sessions/{family}`, `POST /auth/sessions/revoke-others` -> `routes/sessions.rs`. Present.
- members (`routes/members.py:63..278`): `GET /auth/members`, `PATCH .../{id}/role`, `POST .../deactivate|reactivate`, `DELETE /auth/members/{id}`, `GET .../{id}/sessions`, `DELETE .../{id}/sessions/{family}`, `GET /auth/audit` -> `routes/members.rs`. Present (8/8).
- invites (`routes/invites.py`, `invites_batch.py`): `POST|GET /auth/invites`, `DELETE /{id}`, `GET /verify`, `POST /accept`, `POST /batch`, `POST /import/parse` -> `invites.rs`, `invites_batch.rs`. Present (7/7).
- org lifecycle (`routes/org_lifecycle.py`): `GET /auth/org`, `POST /org/delete`, `/org/delete/cancel`, `GET|POST /org/mfa` -> `routes/org.rs`; `POST /auth/org/ownership/transfer` -> `routes/ownership.rs`. Present (6/6).
- password/email (`password_reset.py`, `email_verify.py`): `POST /auth/password/forgot|reset|change`, `GET /password/reset/verify`, `GET /email/verify/peek`, `POST /email/verify|resend` -> `routes/account.rs`. Present (7/7).
- mfa (`mfa_totp.py`, `mfa_challenge.py`): `POST /auth/mfa/totp/enroll/start|confirm`, `/backup-codes/regenerate`, `/auth/mfa/challenge/verify`, `/auth/mfa/disable` -> `routes/mfa.rs`. Present (5/5).
- super-admin/support (`super_admin.py`, `support.py`): `POST /auth/super-admin/login`, `GET /auth/super-admin/me`, `POST /auth/support` -> `routes/super_admin.rs`. Present (3/3).
- billing (`routes/billing.py`, `aeiv_webhook.py`): `GET /auth/billing/status`, `POST /handover|/refresh`, `POST /v1/integrations/aeiv/billing/webhook` -> `routes/billing.rs`. Present (4/4).
- internal (`routes/internal.py`, `internal_file_audit.py`, `internal_setting_audit.py`, `admin/internal.py`): `GET /internal/users/{id}`, `GET /internal/audit/verify/{org}`, `POST /internal/keys/rotate/{org}`, `POST /internal/users/reproject/{org}`, `GET /internal/v1/orgs/{org}/admins`, `GET /internal/outbox-events/{id}`, `POST /internal/audit/file-events`, `POST /internal/audit/org-setting-events` -> `routes/internal.rs`; `POST /internal/v1/admin/exemptions/check` -> `exemptions.rs:156`. Present (9/9). (Stale header comment `routes/internal.rs:15` still says exemptions/check "Not ported yet"; it is registered at `routes/mod.rs:~90`.)
- admin (`admin/routes.py`, 40 routes `/admin/v1/*`): me, monitoring/{overview,services,timeseries,alerts,links}, overview, users, workspaces(+{id}), platforms, credits, ledger, exemptions(GET,POST,check,revoke,audit), modules, geo, visitors, downloads, trials, currency, social, alerts(GET,scan,settings,ack,resolve), audit(+verify), integrations(GET,PATCH), settings(GET,PATCH), export/{users,workspaces,ledger,audit}.csv -> `routes/admin.rs` + `routes/admin_reads.rs`. Present 40/40 (mechanical diff of legacy decorators vs `routes/mod.rs` = only `GET /auth/captcha` missing, only `GET /metrics` extra).

### Parity table

| Area | Verdict | Reason (path:line) |
|---|---|---|
| API / routes | PARTIAL | 107/108; `GET /auth/captcha` absent (`routes/mod.rs`; `captcha.rs:9`). Middleware order matches legacy (`middleware.rs:44-55` vs `main.py:144-181`). |
| Business logic | NOT_VERIFIED (read-parity high) | login/refresh/reuse/lockout/MFA/audit/purge/billing re-read against legacy and match (see Claim verification); nothing executed. |
| Database / RLS | PARTIAL | RLS GUC discipline preserved via `dbx::begin_*`; startup `require_forced_rls` is new and all 8 listed tables are FORCE-RLS in migrations (0003, 0005, 0032). Migration runner omits legacy bypass-prepend (F-auth-05). |
| Kafka | PARTIAL / NOT_VERIFIED | `auth.events`/`routing.events.v1` producer: murmur2 partitioner, `acks=all`, idempotent (`events.rs:149-155`, `bliss-kafka/producer.rs:60-66`); consumer group `auth-routing-<SITE_ID>`, earliest, manual commit. Blocking metadata fetch per publish (F-auth-07). No traceparent headers (legacy `inject_headers`). rdkafka vs legacy aiokafka client (D-10 ADR deviation, memory note). |
| Redis | MATCH (source) | `authz:v:`, `orgsusp:`, `authz:ready`, `authz:changed`, `orgsusp:changed` identical (`bliss-authz/src/lib.rs:42-46` vs `shared/authz_version/authz_version.py:58-62`); TTLs 2h/10min/90s, 20 s loop, 15 min window, 30 s overlap, Lua text identical (`authz_publish.rs:41-46`, `redisx.rs:23-34`). `authrl:<METHOD>:<path>:<ip>` identical (`ratelimit.rs:98`). Default limiter not compatible (D-06). `captcha:<id>` hash + Lua identical. |
| Workers / jobs | MATCH (source) | 5 loops + 7 CLIs ported; invocation mechanism not wired into ops (F-auth-03). |
| External integrations | PARTIAL | AEIV client/webhook, doc-converter, Prometheus/Alertmanager, telemetry/billing read pools, audit-archive DB all ported in source; none executed. Capacity ops-alert webhook only when URL set (as legacy). |
| Observability / OTel | PARTIAL | `bliss_http_metrics::instrument` + app counters named as legacy (`authz_publish_failures_total`, `audit_archive_*`, `outbox_dead_lettered_total`); OTel tracing not ported (`auth-svc-migration.md` D-I8), no trace headers on Kafka. |

### Findings

**F-auth-01 | CRITICAL | parity (functional blocker) | `GET /auth/captcha` not implemented, yet login and signup require a CAPTCHA**
- Rust: `rust-services/auth-svc/src/routes/mod.rs:31-133` (route absent), `captcha.rs:9-10`, `lib.rs:28`, `REQUESTS.md` "NEW-CRATES-NEEDED". No image/png/font crate in `rust-services/Cargo.lock` (grep `image|png|ab_glyph|fontdue|rusttype` = none; only transitive `flate2`), no `.ttf` in the Rust tree. Legacy: `routes/captcha.py:22-34`, `routes/captcha_image.py` (386 lines, Pillow + DejaVuSans-Bold), `app/assets/fonts/DejaVuSans-Bold.ttf`.
- The image is NOT produced and NOT a 501: the path is simply unregistered, so it answers the 404 envelope (`routes/mod.rs:134`). Validation/store (`captcha.rs:62-165`) is implemented, so a Rust login is accepted only if a captcha was minted by a legacy replica sharing the same Redis (`captcha:<id>`, same hash format) — only possible in a mixed fleet.
- Consequence: with `CAPTCHA_ENABLED=true` (default, `config.rs:175`) login from web/Windows/Linux/Android and ALL registrations (`/auth/orgs`, never exempt) fail 400. Turning CAPTCHA off removes the bot/credential-stuffing control. The rate-limit table still has a `GET /auth/captcha` rule (`ratelimit.rs:86`) for a route that does not exist.
- Evidence: read source + lock grep.

**F-auth-02 | CRITICAL | build | Working-copy `rust-services/Cargo.lock` is internally inconsistent (workspace-wide)**
- `$W/rust-services/Cargo.lock` (mtime 2026-11-23T09:33:22Z, after the 05:33Z freeze): static parse finds 23 duplicated `[[package]]` entries (same name+version+source twice: base64 0.23.1, cpufeatures 0.3.1, getrandom 0.4.3, hashbrown 0.17.1, nix 0.32.0, rand 0.10.4, rand_core 0.10.1, syn 3.0.10, thiserror 2.0.21, windows-* 0.52.6 …) and 57 dependency references that resolve to no package (e.g. `base64 0.22.1` used by auth-svc `Cargo.lock:170`, `getrandom 0.3.4`, `cpufeatures 0.2.17`, `thiserror 1.0.69`, `rand 0.9.5`). Concretely lines 293-304 are two identical `base64 0.23.1` entries while the older `0.22.1` entry present in the freeze (`handoff .../Cargo.lock`, same line region `version = "0.22.1"`) is gone. The extracted handoff copy parses clean (0 duplicates, 0 unresolved). The diff vs freeze shows version lines of older duplicate-version packages overwritten by the newer version (e.g. base64 0.22.1 -> 0.23.1, cpufeatures 0.2.17 -> 0.3.1).
- Consequence: `cargo build --locked` / `cargo metadata --locked` for the whole workspace (every CI step uses `--locked`, `.github/workflows/rust-services.yml:70-75`; Dockerfile `cargo build --release --locked -p auth-svc`, `Dockerfile:13`) is expected to fail before compiling any service. This contradicts `MIGRATION_STATUS.md (section "Merged record: Unvalidated source changes"):5` ("static lock check … 0 problems"), which checked names and dep-list equality, not duplicates or version resolution.
- Evidence: script over the file (kept in scratchpad `tmp/lockcheck.py`); NOT VERIFIED by cargo — REQUIRES ISOLATED VALIDATION. Applies to every service, listed here because auth-svc is the first affected `[[package]]` I examined.

**F-auth-03 | HIGH | ops | Operational scripts, healthcheck and runbooks still address the Python entrypoints; no auth-svc cutover overlay**
- `scripts/purge-orgs.sh:50` (`compose exec -T auth-svc python -m app.jobs.purge_orgs`), `scripts/billing-sync.sh:28`, `scripts/redact-expired-secrets.sh:43`, `scripts/refresh-token-prune.sh:55`, `scripts/prune-event-tables.sh:67` (`auth-svc:python -m app.jobs.prune_event_tables`), `infra/observability/prometheus/rules/authorization.yml:98` (tells operators to run `python -m app.jobs.audit_reconcile`), `docker-compose.prod.yml:~830` healthcheck `['CMD','python','-I','-S','-c',…]`. The Rust image (`rust-services/auth-svc/Dockerfile:21-31`) has no Python; its CLI is `/app/auth-svc <cmd>`. Prod checkout = `/home/blisswork/projects/Bliss-Work/Bliss-Work/scripts`.
- No `rust-services/auth-svc/deploy/` overlay exists. Consequence: swapping the image breaks the nightly purge/prune/redaction/billing-sync/audit-reconcile and marks the container unhealthy (the legacy compose probe needs python). GDPR purge (`purge-orgs`) silently not running is the worst case.
- Evidence: read source.

**F-auth-04 | HIGH | test | Zero execution evidence for any auth-svc code**
- `rust-services/auth-svc/Cargo.toml:15-17` and every module header: "written without a compiler; never compiled or executed". 100 inline unit tests (pure logic) never run; no `tests/` dir; no PostgreSQL/Redis/Kafka/HTTP/differential/parity test. Evidence directory `docs/migration/rust/evidence/phase0/*.txt` (2026-11-18) covers shared crates `bliss-auth/authz/kafka/redis/db` and predates every auth-svc file (all auth-svc files dated 2026-11-23 05:46-09:02Z); `evidence/` has no auth-svc entry. Legacy has 89 test files that are not mirrored.
- Evidence: `find`, `ls`, `grep`.

**F-auth-05 | MEDIUM | data | Rust migration runner does not set `app.bypass_rls` before each migration file**
- Legacy: `services/auth-svc/app/db.py:~150-157` prepends `SELECT set_config('app.bypass_rls','on',true);` to every migration file, with a long comment on why (FORCE RLS makes DML in migrations silently match 0 rows). Rust: `rust-services/crates/bliss-db/src/migrate.rs:131-160` (`step_exec(conn, sql)` only; `grep bypass` = nothing) while its header claims it is "ported from the Python runner".
- Migrations with DML on RLS tables that do not set the GUC themselves: `0018_audit_log_uuid_id.sql:60` (UPDATE audit_log), `0029_authz_version.sql:32` (UPDATE users), `0031_audit_integrity.sql:84` (INSERT INTO audit_log). (0007/0015/0026/0032/0033 set it themselves.) On production all 33 are recorded with matching checksum so nothing re-runs; the risk is a restore-then-migrate, a fresh DB with data, or any future migration with DML. Silent partial backfill. NOT VERIFIED (needs a DB).
- Evidence: read source (both runners).

**F-auth-06 | MEDIUM | security (DoS) | Unbounded Argon2 concurrency**
- `rust-services/auth-svc/src/password.rs:96-117`: every hash/verify/dummy runs on `tokio::task::spawn_blocking` with no semaphore (grep `Semaphore` only in `routes/invites_batch.rs`). Each Argon2id call allocates 64 MiB (`password.rs:30-31`). tokio's blocking pool allows up to 512 threads by default; compose limit for the container is 512M (`docker-compose.prod.yml` auth-svc `memory: 512M`). Legacy used `asyncio.to_thread` (`security/passwords.py:128-137`), bounded by the default executor size. Per-IP limiter (10/min login) is IP-keyed so a distributed burst, or the unthrottled `/auth/invites/accept`-style paths that verify passwords, can OOM the process. Evidence: read source + tokio default (library knowledge, not verified in repo).

**F-auth-07 | MEDIUM | performance/reliability | Kafka publish does a synchronous metadata fetch per message inside async code**
- `rust-services/crates/bliss-kafka/src/producer.rs:100-126,128-153`: `publish()` calls `partitions()` -> `producer.client().fetch_metadata(..., retry_deadline=10s)` (blocking librdkafka call) on a tokio worker for every `publish` call; `events.rs:149-163` calls `publish` once per outbox row (up to 100 per 500 ms tick). A slow/unreachable broker blocks runtime worker threads up to 10 s each, starving HTTP handling in the same runtime. Legacy aiokafka cached metadata. Evidence: read source.

**F-auth-08 | LOW | parity | Body-size handling differs from the doc's claim**
- Doc (`auth-svc-migration.md` "Differences" #1; `middleware.rs:9-10`) says a >1 MiB body without Content-Length is cut by axum's body limit (413). No `DefaultBodyLimit` is configured anywhere in auth-svc (`grep DefaultBodyLimit` hits only ws-gateway); axum's default extractor limit is 2 MiB (library default, NOT VERIFIED), so a chunked body between 1 and 2 MiB would be accepted where legacy answers 413 (`app/middleware.py` BodySizeLimitMiddleware, 1 MiB streaming). Content-Length-declared oversize is rejected correctly (`middleware.rs:101-114`). Evidence: read source.

**F-auth-09 | LOW | parity | Default 120/min limiter is not bucket-compatible (D-06 open)**
- `ratelimit.rs:149-170`: own key `auth-svc:ratelimit:<key>:<window>`, fixed 60 s clock-aligned window, fail-open, non-atomic `INCR` then `EXPIRE` (a crash between leaves a key without TTL; bounded by window in key name). Legacy slowapi key/window are library-internal. Sensitive limiter (27 rules) is exact: numbers/windows/Redis key verified line-by-line against `app/rate_limit.py:78-155` (27 = 27). Mixed rollout up to 2x. Documented decision, not a surprise.

**F-auth-10 | LOW | parity | Admin permission model collapsed to the super_admin role check**
- Legacy `admin/routes.py:41-91` maps 10 permissions (`exemptions:manage`, `analytics:view`, `billing:view`, `ip:view`, `audit:view`, `exports:create`, `alerts:manage`, `integrations:manage`, …) via `require_permission`; Rust uses `SuperAdmin` extractor for all (`routes/admin.rs:3`, `admin_reads.rs` all handlers). Equivalent today (single role holds all), but the ADMIN-002 "second narrower role" hook (`test_admin_permission_wiring.py`) is dropped. Evidence: read source.

**F-auth-11 | LOW | build | Static build-readiness nits** (see section below): unused declared deps (`futures-util`, `percent-encoding`, `http-body-util`, `tower` used nowhere in `src/`), `sqlx` workspace features lack `json` while `bliss-outbox` decodes `serde_json::Value` (listed as unverified in `MIGRATION_STATUS.md (section "Merged record: Unvalidated source changes"):29`), stale module headers contradicting the code (`jobs.rs:13` "billing_sync not ported", `routes/invites.rs:16`, `routes/admin.rs:14`, `routes/org.rs:7`, `routes/internal.rs:15`, `lib.rs:21-22`).

**F-auth-12 | INFO | security | Legacy weaknesses preserved verbatim (not regressions)**
- CSRF origin guard allows absent/`null`/localhost-any-port Origin even in production (`security.rs:225-262` = `security/origin.py:36-64`); super-admin login has no MFA/identity lockout, only a 5/min per-IP budget (`routes/super_admin.rs:9`); `/metrics` unauthenticated (`routes/public.rs`); support mail recipient hard-coded to a personal address (`routes/super_admin.rs:34` = `routes/support.py:29`); super-admin tokens carry no `av`/`sid` (not revocable before TTL 3600 s, `config.py:54`); `/internal/*` protected by one shared secret only. Kept for parity; flag for owner.

**F-auth-13 | INFO | observability | Kafka headers**: legacy injected W3C `traceparent` (`events/poller.py` `inject_headers()`); Rust `KafkaSink` uses `publish` not `publish_with_headers` (`events.rs:153-163`). Tracing is workspace-deferred.

### Security & tenant-isolation notes
- JWT verify (`security.rs:52-105`): bearer header -> unverified header -> truthy `kid` required (`missing kid`) -> JWKS key (503 `auth keys unavailable` on breaker/fetch error, `unknown signing key` on miss) -> `bliss_auth::jwt::decode` (EdDSA only, issuer = `JWT_ISSUER`, leeway 30 s, requires `exp`,`iat`,`sub`; `bliss-auth/jwt.rs:134-178`) -> `sub`/`org_id` truthy (`incomplete claims`) -> `AuthzGuard.check` (`allow_admins=true`, `RearmOnReject`, `main.rs:60-62`). Order and strings match `security/auth_dep.py:93-143`. `aud`: legacy `jwt.decode` passes no `audience`, so PyJWT rejects any token with a truthy `aud`; Rust refuses any truthy `aud` (`bliss-auth/jwt.rs:177-179`) and never mints one (`keys.rs` claim list). MATCH.
- Duplicate bearer verification: legacy design verifies once in `PrincipalMiddleware` and caches (`middleware.py:157-184`); the Rust middleware does the same (`middleware.rs:200-215`, `CachedPrincipal`) and extractors reuse it (`security.rs:107-120`). Residual duplicates, identical to legacy: (a) a token that FAILS verification is verified a second time by the extractor (middleware swallows, `resolve` re-runs) -> double JWKS lookup / double guard Redis call / double `authz_rejected` log, (b) MFA enrollment calls `verify_bearer` again after the middleware (`routes/mfa.rs:74` = `routes/mfa_service.py:110`). No duplicate on the success path for ordinary routes. The migration doc's "double bearer verification removed" claim (matrix, other service) does not apply here.
- auth-svc verifies its own tokens by HTTP-fetching its own `JWKS_URL` (`config.rs:130`, `main.rs:70`) although it holds the key locally; same as legacy; startup ordering risk only on a cold cluster (3 s timeout + breaker).
- Tenant isolation: all org-scoped handlers open `dbx::begin_org*` (`app.org_id` GUC); pre-context flows use `begin_bypass` (`AuthPreContext`) exactly where legacy used `set_bypass_rls`; the Rust DB layer additionally refuses to start on a superuser/BYPASSRLS role outside development (`main.rs:108-109`, `bliss-db/pool.rs:85-95`) and checks FORCE RLS on 8 tables (`main.rs:120`). Legacy had only config-level checks. Improvement.
- Refresh reuse detection (`service.rs:478-556` vs `service.py:785-951`): same row lock, same 30 s grace + `is_latest_in_family` + one-time `rotated_to` write, family revocation committed before the 401, deactivated/pending-deletion/subscription backstops. MATCH (read).
- Lockout/enumeration: dummy verify on unknown email; atomic counter; identity-level lockout; failed count persisted after rollback (`service.rs:771-805` = `service.py:1236-1301`). MATCH.
- Argon2 params: `password.rs:30-40` default t=3, m=65536 KiB, p=4, 32-byte tag, 16-byte salt = argon2-cffi 23.1.0 defaults (`requirements.txt:8`); env overrides >0; verify uses stored params. MATCH on paper; `dummy_verify` hash falls back to empty string if hashing ever failed (`password.rs:129-131`), making misses cheap (Low).
- TOTP: SHA-1, 30 s, 6 digits, +/-1 window, largest-matching-counter + `FOR UPDATE` replay counter (`totp.rs`, `mfa.rs:305-318` = `mfa_service.py:179-215`); RFC 6238 vectors in unit tests (never run).
- Internal routes: constant-time compare, fail closed on empty secret, token checked before body validation (`routes/internal.rs:30-37`).
- Audit: all audit writes go through `audit_append()` with the same advisory lock key `audit:<org>` and hash recipe (`audit.rs:61-115` = `service.py:1542-1611`); `isoformat` rendered by PostgreSQL to match Python's `isoformat()` (`dbx.rs:155`). No direct `INSERT INTO audit_log` in Rust (`grep` clean). Platform admin chain `admin_audit_log` direct INSERT is legacy behaviour (`admin/audit.py:102`).
- Secrets in events: 7 secret event types stripped of 5 fields + `outboxId`, pulled via `/internal/outbox-events` (`events.rs:111-133`, `internal.rs:96-115`) = legacy.

### Build-readiness static findings
- `lib.rs` `pub mod` list (37 modules) all have files; every `routes/*` module in `routes/mod.rs` exists; no orphan `.rs`.
- Crates used in source (`axum`, `base64`, `bliss-*`, `form_urlencoded`, `hmac`, `metrics`, `metrics-exporter-prometheus`, `redis`, `regex`, `reqwest`, `ring`, `serde`, `serde_json`, `sha1`, `sha2`, `sqlx`, `thiserror`, `tokio`, `tracing`, `tracing-subscriber`, `uuid`, `argon2`, `getrandom`) are all declared in `auth-svc/Cargo.toml`; declared but unused: `futures-util`, `percent-encoding` (and dev `http-body-util`, `tower` — no tests use them).
- 55 shared-crate symbols the service imports (`bliss_db::{Db,Tx,Tenant,OrgId,SystemPurpose,migrate::run,require_forced_rls,spawn_pool_gauges,pool_for_migrations}`, `bliss_outbox::OutboxTx::{try_advisory_lock,claim,mark_published,quarantine_oversize,record_publish_failure}`, `bliss_authz::{AuthzGuard,GuardOptions,FailFastPolicy,py_str,truthy,py_repr}`, `bliss_auth::{jwt,jwks}`, `bliss_kafka::{Producer,Partitioner::Murmur2,Consumer,StuckTracker,classify_postgres_error}`, `bliss_http_metrics::{instrument,install_recorder}`, `bliss_error::request_id::*`, `bliss_config::py::*`, `bliss_crypto::*`) exist by name (grep). Signatures spot-checked only for `bliss-outbox` and `begin_system`; everything else NOT VERIFIED.
- Cargo features: `bliss-db "system-scope"`, `bliss-crypto "postgres"`, `bliss-error "axum"` exist. `redis = "1.8"` features `script,tokio-comp,tokio-rustls-comp` and `redisx.rs:49-52` (`AsyncConnectionConfig::set_connection_timeout/response_timeout`, async closures) are API recalled from memory (the repo's own list, `MIGRATION_STATUS.md (section "Merged record: Unvalidated source changes"):29`, flags `redisx.rs`).
- `Cargo.lock`: `auth-svc` package present (165-206) with deps equal to `Cargo.toml` (checked), but see F-auth-02 for the lock's overall state.
- `rust-version = "1.100"` / toolchain `1.100.0` pinned (`rust-toolchain.toml`); `edition 2024`. Not verified that this toolchain exists on the dev host.
- Lints: workspace `unwrap_used/expect_used/panic = warn`, CI uses `clippy -D warnings`; non-test `expect` only on static regexes (`middleware.rs`, `aeiv.rs`). `entry_hash` takes 8 args (threshold 8, `clippy.toml`) borderline.
- Dockerfile: builds `-p auth-svc --locked` from repo root; copies migrations; healthcheck `/app/auth-svc healthcheck`; user uid 10001 (same as legacy). `.dockerignore` re-includes whole `services/auth-svc` (Python source in the build context, harmless).

### Test & evidence status
| Category | Status |
|---|---|
| unit | Written-never-run: 100 inline tests (keys round-trip vs `bliss_auth::jwt::decode`, TOTP RFC vectors, audit hash, rate-limit table, origin/CORS, state machine, archive chain) — no run log |
| integration / db / rls | Missing (no `tests/`, no `run-postgres-tests.sh` for auth-svc) |
| redis | Missing for auth-svc (shared `bliss-redis`/`bliss-authz` live tests exist, evidence/phase0 2026-11-18, predates auth-svc) |
| kafka | Missing for auth-svc (shared `bliss-kafka` broker test only; murmur2 vectors = Python port, Rust unrun per `MIGRATION_STATUS.md (section "Merged record: Unvalidated source changes"):29`) |
| http / ws | Missing |
| security | Missing (no JWT-forgery, CSRF, lockout, replay tests executed) |
| differential / parity vs legacy | Missing (no `.parity-out`; `docs` list parity tests as remaining work #1) |
| failure / concurrency | Missing (refresh-reuse matrix, outbox single-drainer, authz propagation 503 untested) |
| docker | Written-never-built (`Dockerfile`) |
| CI | No auth-svc job; workspace `--locked` jobs cannot pass given F-auth-02 |

### Claim verification
- CAPTCHA image generation — **NOT-FOUND / CONTRADICTS "route list complete"**: not produced, not a 501; route unregistered (`routes/mod.rs`, `captcha.rs:9-10`, `lib.rs:28`). Doc is honest about it (`auth-svc-migration.md` BLOCKED row); matrix lists it as "outstanding".
- Routes list completeness — **VERIFIED-IN-SOURCE (107/108)**: scripted diff of 108 legacy decorators vs 108 Rust registrations; only `GET /auth/captcha` missing; `GET /metrics` added (legacy Instrumentator).
- Admin/internal routes — **VERIFIED-IN-SOURCE**: 40 `/admin/v1/*` + 9 `/internal/*` present with real bodies (`routes/admin.rs`, `admin_reads.rs`, `internal.rs`, `exemptions.rs:156`). Admin read models written from legacy SQL, never diffed (doc remaining #2).
- Outbox poller + partitioner — **VERIFIED-IN-SOURCE (with an unverifiable premise)**: legacy producer = `AIOKafkaProducer(enable_idempotence=True, acks="all")` with NO custom partitioner (`shared/kafka_lazy_producer/kafka_lazy_producer.py:55-65`; grep `partitioner` in auth-svc/shared = none), i.e. aiokafka's default (murmur2, Java-compatible; aiokafka not installed on this host so NOT VERIFIED from library source). Rust: `Partitioner::Murmur2` for every topic (`events.rs:155`), implementation `bliss-kafka/partitioner.rs:44-80` with 5 Kafka reference vectors and 2 "aiokafka" UUID vectors whose provenance is an out-of-repo Python port (`MIGRATION_STATUS.md (section "Merged record: Unvalidated source changes"):29`). `routing.events.v1` and `auth.events` go through the same single poller/producer path, both keyed (`routing.rs:268,275,295` site/org/invite key; `routing_workers.rs:231` `SITE_ID`). Lock key `taskboard:auth:outbox-drain`, batch 100, 500 ms, backoff cap 60 s, oversize 1 MiB, 600 attempts all = legacy (`events.rs:36-47`). Divergence: Rust uses `bliss_outbox::OutboxTx` claim `ORDER BY created_at, id` (adds `id` tiebreak). Never run.
- authz Redis keys/channels — **VERIFIED-IN-SOURCE** (table above); `orgsusp:*` flag sync, stale scan/DEL/PUBLISH, sentinel-after-complete-pass, 503 `AUTHZ_PROPAGATION_PENDING` + `Retry-After: 5` (`middleware.rs:310-330`) all match `authz_publish.py`. Minor: Rust releases the publisher mutex between publish and org sync in `reconcile` (`authz_publish.rs:226-233`) where legacy holds `_lock` throughout (watermark can only move conservatively).
- Workers/CLIs — **VERIFIED-IN-SOURCE**: purge-orgs (`jobs.rs:166-269`, per-org transaction, same 8 statements, tombstone, shred-first, `org.deleted`), audit-reconcile + exporter (`archive.rs`, exit 0/1/2, metrics names), prune-refresh-tokens/prune-event-tables/redact/expire-once (`jobs.rs:30-152`, constants 10 000/24 h/500/7 d), billing scheduler tick + billing-sync (`aeiv.rs:717-870`, hold-back-on-AEIV-failure rule). Differences: `cryptor().purge_org` DEK-cache drop omitted (no effect in a separate CLI process, same as legacy `python -m`).
- JWKS/EdDSA minting + rotation — **VERIFIED-IN-SOURCE**: claim order, header `{"alg","kid","typ"}`, `memberships` <=24, `sid`, `av` int, no `aud`, `super_admin` guard (`keys.rs:16-251` = `security/keys.py:100-180`); JWKS lists current + previous kid (`JWT_PUBLIC_KEY_PATH_PREVIOUS`/`JWT_KID_PREVIOUS`) only when kids differ (`keys.rs`, `config.rs`). No rotation endpoint exists in either (`/internal/keys/rotate/{org}` is org-DEK rotation, not JWT keys).
- Session / refresh reuse detection — **VERIFIED-IN-SOURCE** (security notes).
- MFA/TOTP — **VERIFIED-IN-SOURCE** (security notes).
- Password hashing — **VERIFIED-IN-SOURCE** on parameters; unbounded concurrency (F-auth-06).
- `audit_append` — **VERIFIED-IN-SOURCE** (security notes). D-04 (whether prod roles were provisioned) is not determinable from source.
- Separate read-only pools — **VERIFIED-IN-SOURCE**: `adminsrc.rs:1-27,86-100` two lazy `sqlx::PgPool` (telemetrydb, billingdb) 4 connections, 1800 s lifetime, `statement_timeout=30000`, `SET TRANSACTION READ ONLY` per use (app-level only, as legacy), telemetry sets `app.bypass_rls`; `archive.rs:84-86` third pool (2 conns) with its own URL. All outside `bliss-db`, so they bypass bliss-db's privileged-role refusal and metrics. sslmode mapping (`normalize_sslmode`) is a behavioural approximation of the Python SSL context (doc says unverified).
- Rate-limiter bucket compatibility (D-06) — **VERIFIED for sensitive limiter, CONTRADICTED for default limiter** (F-auth-09).
- JWT `aud` — **VERIFIED-IN-SOURCE** (security notes).
- Duplicate bearer-token verification — **VERIFIED: none on the success path; two residual duplicates inherited from legacy** (security notes).
- Doc claims contradicted by source: "~14 000 lines" vs 16,987 (cosmetic); stale "not ported yet" headers (F-auth-11); "413 either way" (F-auth-08); "static lock check clean" vs F-auth-02.

### Owner decisions touching this entry
- D-06 (open): sensitive limiter exact; default 120/min own keys; impact = mixed-rollout 2x ceiling, missing `Retry-After` on 2xx / different `X-RateLimit-Reset` value. Needs A/B/C choice.
- D-07 (confirm): `av` minted as integer only; verifiers (shared `bliss-authz`) reject `2.0`. Nothing missing.
- D-04 (open, config): `audit_append()` is the only write path; whether `provision-audit-roles.sql` ran in prod decides whether direct INSERT is still possible. Not determinable here.
- BW2-03 (open): auth contract ported unchanged (claims, kid, no aud, envelope encryption via `bliss-crypto`); no cutover sign-off.
- D-C1 (open): no date-time crate; timestamps formatted/compared in PostgreSQL (`dbx.rs`) — works only if the SQL renderings (`isoformat`, `iso_z`) match Python byte-for-byte; untested.
- D-10 / Kafka-client ADR deviation (memory note): auth-svc consumer + producer use `rdkafka` (librdkafka) via `bliss-kafka`; blocks cutover of consumers until ruled on.
- New decisions needed (not in register): (1) CAPTCHA renderer (choose crates: `image`/`png` + `ab_glyph`, or keep CAPTCHA on a legacy sidecar, or approve disabling), (2) ops-script/healthcheck cutover plan (F-auth-03), (3) org-slug transliteration (`deunicode`, doc diff #3), (4) acceptance of `EmailStr` rejection-text approximation.

### Audit limitations
- No build, no run, no network, no DB/Redis/Kafka; library behaviour (aiokafka default partitioner = murmur2; axum default 2 MiB body limit; tokio blocking-pool size; sqlx `json` feature need; PyJWT audience rule) is from knowledge, not verified in-repo, and marked where relied on.
- I read the following in full: `security.rs`, `middleware.rs`, `ratelimit.rs`, `keys.rs`(first 260), `events.rs`, `authz_publish.rs`, `redisx.rs`, `captcha.rs`, `password.rs`, `totp.rs`, `jobs.rs`, `archive.rs`, `main.rs`, `routes/mod.rs`, `routes/public.rs`, `routes/super_admin.rs`, login/refresh/logout in `routes/auth.rs`, rotate/refresh in `service.rs`, `audit.rs`(first 200), `adminsrc.rs`(first 200), `routes/internal.rs`(first 120). I did NOT line-read: `admin_reads.rs`, `admin_ops.rs`, `routes/admin*.rs` bodies/SQL, `aeiv.rs` signing/webhook, `invites*.rs`, `members.rs`, `org.rs`, `ownership.rs`, `routing.rs`, `validate.rs`, `pyjson.rs`, `theme.rs`, `error.rs` beyond the header — their parity is asserted only from the header/doc plus route registration.
- Legacy-vs-Rust response-shape equality (JSON field order, 422 bodies, cookie attributes) not checked.
- The production checkout's modified `sticky-svc/app/auth.py` is outside this entry.
- Scratch files in `.../scratchpad/tmp/` (lock check script, route diff) are mine; nothing outside the scratchpad was written.

---

## 2 billing-svc
### Classification: FULLY_IMPLEMENTED_UNVALIDATED
All 24 legacy routes, the Razorpay webhook, the three internal-token routes, the outbox publisher, the two CLI jobs and the 3-phase order state machine exist in source and track the legacy code statement for statement (SQL predicates, error bodies, ordering of body-decode/auth/validation). Nothing returns 501/todo/unimplemented. It has never been compiled (`Cargo.toml:9` "written without a compiler"), has zero HTTP-level tests, 5 `#[ignore]`d Postgres tests that were never run, and no differential run. D-01 (tenant isolation) is unresolved by design: the Rust service is app-predicates-only exactly like legacy; it does NOT implement RLS. Not "COMPILED_UNTESTED": no compile evidence exists.

### Surface inventory
| Item | Legacy | Rust |
|---|---|---|
| Routes (method+path) | 24: `/healthz /metrics /readyz`; `/api/v1/billing/` balance, ledger, balance/reconcile, packages (GET,POST), packages/{id} (GET,PATCH), pricing (GET), pricing/{key} (PUT), purchases/quote, purchases (POST), purchases/{id} (GET), retry, confirm, donations (POST), donations/{id} (GET), donations/{id}/confirm; `/webhooks/razorpay`; `/internal/v1/billing/orgs/{org}/init` (PUT), `.../memberships/{user}` (POST, DELETE) | 24, identical set (`src/app.rs:37-87`) plus legacy 404/405 `{"detail"}` bodies. `/docs`,`/redoc`,`/openapi.json` (served by FastAPI outside production, `main.py:41-45`) not reproduced (app.rs header) |
| Kafka producers | 1 (outbox poller, `billing.events.v1`, `billing.pricing_changed.v1`) | 1 (`bliss_outbox_worker`, `main.rs:124-140`) |
| Kafka consumers | 0 | 0 |
| Workers/CLIs | outbox poller; `python -m app.jobs.run_renewals`, `run_reconciliation` | outbox worker; `billing-svc run-renewals|run-reconciliation|healthcheck` (`main.rs:160-247`) |
| Migrations | 10 (`services/billing-svc/migrations/*.sql`) | reuses the same 10 (`Dockerfile` copies them); runner key `billing-svc:migrations` (config.rs MIGRATION_LOCK_KEY; main.rs:93) |
| LOC | 5,291 py (+ ~2,000 tests, ~175 test funcs) | 8,770 rs incl. tests (25 top-level modules + store/ + routes/) |
| Workspace / Dockerfile / CI | n/a | member: yes (workspace Cargo.toml). `billing-svc/Dockerfile`: yes (never built). CI job: none beyond workspace clippy/test |

### Parity table
| Area | Verdict | Reason |
|---|---|---|
| API/routes | MATCH (source) | all 24 present; auth deps per route match legacy (`balance.py:18,26,62`; `purchases.py:47,72,172`; `pricing.py:36,46`; `packages.py:29,45,65,95`; Rust `routes/*.rs` `auth::principal/org_admin/platform_operator`). One routing nuance: `GET /purchases/quote` is 405 in Rust (static route has POST only, `app.rs:57`); legacy Starlette falls through to `GET /purchases/{id}` with id=`quote` (no 405). NOT VERIFIED, reasoning from Starlette partial-match semantics |
| business logic | MATCH (source) / NOT_VERIFIED (behaviour) | quote math `pricing.rs` vs `pricing_quote.py:55-111`; settlement `settlement.rs:49-84` vs `purchase_settlement.py:101-124`; 3-phase order `orders.rs` vs `purchase_order_orchestration.py`; renewals `renewal.rs` vs `renewal.py`; reconciliation `reconciliation.rs` vs `reconciliation.py`. Same function inventory; no differential run |
| database/RLS | PARTIAL, by design | no RLS, no org predicates added (see Security). `Db::connect` Refuse policy is new (main.rs:63-72) |
| Kafka | MATCH (source) / NOT_VERIFIED | topics, lock key `taskboard:billing:outbox-drain` (`store/outbox.rs:19`, legacy `outbox_poller.py:140`), murmur2 partitioner (`main.rs:136`). Producer idempotence+`acks=all` vs aiokafka `acks=all` (kafka_lazy_producer.py:60) |
| Redis | MATCH | only the authz guard (`RearmOnReject`, `main.rs:104-108`) as legacy `guard_from_env("billing-svc")` (`auth.py:~38`) |
| workers/jobs | PARTIAL | CLIs ported; scheduling not wired (legacy had none for renewals; staging-only unit for reconciliation). Ops wrappers still call `python -m ...` (F-billing-03) |
| external integrations | MATCH (source) | Razorpay (`razorpay.rs`), FX (`fx.rs`), auth-svc exemptions fail-open 2 s (`exemptions.rs`) |
| observability/OTel | PARTIAL | legacy had no HTTP metrics and OTel only as Kafka `inject_headers()` in the poller; Rust adds RED metrics (`app.rs` `bliss_http_metrics::instrument`) and sends no trace headers (shared `KafkaPublisher::publish` has no headers param) |

### Findings
F-billing-01 | High | security (D-01) | Tenant isolation = application predicates only; RLS NOT implemented | `store/mod.rs:3-24`, `main.rs:10` (`require_forced_rls` deliberately not called), `Cargo.toml:15-17`; legacy `db.py` (no `app.org_id`), `migrations/*.sql` (no policy; confirmed by grep: no `ROW LEVEL`/`POLICY` in `services/billing-svc/migrations` or `app`) | `Db::begin(Tenant)` executes `set_config('app.org_id', .., true)` (`bliss-db/src/tx.rs:64`) and `Scope::System` sets `app.bypass_rls` (`tx.rs:79`), but no billing policy reads either. The statements classed `I` (by id only, reachable after an org-scoped check) and `S` (system-wide) have no org predicate: `store/purchases.rs:103,114,196,215,232,250,265`; `store/donations.rs:110,120,141,153,165,175`; `store/attempts.rs:54,66,77,87,98,109,121,132`; `store/ledger.rs:193-218` (`before` cursor subselect without org). All preserved from legacy. | A single missed predicate in any future change is a cross-tenant read/write with no database backstop (same as legacy). The doc's "D-01 boundary" is a code-organisation device, not a control. | read source
F-billing-02 | Medium | ops/data | `Db::connect` refuses superuser/BYPASSRLS outside `TB_ENV=development`; staging harness uses the bootstrap superuser | `main.rs:63-72`, `bliss-db/src/pool.rs:64-95`; `docker-compose.billing-staging.yml:115` (`TB_ENV: staging`), `:94` (`POSTGRES_USER` bootstrap) | The Rust billing-svc cannot start in the only existing billing staging stack, and the refusal buys no security today because no table has a policy (F-01). Production role `billing_user` is created in `infra/postgres/init/02-create-roles.sh:77` and `scripts/create-billing-db.sh:141` as `NOSUPERUSER ... ` (live attributes NOT VERIFIED; no DB access). CLI jobs (`main.rs:160`) are refused the same way. | read source
F-billing-03 | Medium | ops | Deployment/ops wrappers are still Python-shaped | `docker-compose.prod.yml` billing-svc healthcheck (~line 1076: `python -I -S -c ...` socket probe; Rust image has no python); `scripts/run-billing-reconciliation.sh:56` (`python -m app.jobs.run_reconciliation`), `infra/systemd/blisswork-billing-reconciliation-staging.*`; Rust equivalents are `/app/billing-svc healthcheck` / `billing-svc run-reconciliation` (`Dockerfile` HEALTHCHECK, `main.rs`) | Swapping the image without editing compose/scripts leaves the container permanently unhealthy and the reconciliation timer failing. `scripts/run-billing-reconciliation.sh:24-37` also still says billing-svc is "not yet a service in docker-compose.prod.yml" (stale; it is at prod compose :1059). | read source
F-billing-04 | Medium | test | No HTTP-level, differential or security tests; Postgres tests never run | `tests/postgres.rs` (5 tests, all `#[ignore]`), 50 unit tests in `src/`; legacy has ~175 test functions incl. `tests/integration/test_purchases.py` (44), `test_renewal.py` (14), `test_reconciliation.py` (16), `test_api.py`, `test_internal_api.py`. Cargo.toml has no `tower`/`http-body-util` dev-deps (comment in REQUESTS.md:20-23) | Webhook HMAC, auth ordering, error envelopes, internal-token routes, advisory-lock behaviour, outbox publishing and the 24-route contract are untested in Rust. | read source
F-billing-05 | Low | parity | Advisory-lock model changed from session lock on a dedicated connection to a transaction lock on a long-lived open `Tx` | `store/mod.rs:112-150` vs `purchase_order_orchestration.py:34-67`, `routes/donations.py:53-80` | Same key space (`hashtext('purchase_order:{id}')`), so it interlocks with a still-running Python replica (reasoning: session and transaction advisory locks conflict on the same key). But the Rust connection sits "idle in transaction" across the Razorpay HTTP call (10 s timeout, up to two calls); an `idle_in_transaction_session_timeout` on the role/db (not checked, no DB access) would silently drop the lock. Pool size 10 equals legacy 5+5, so the same exhaustion shape applies as legacy (a lock-holder needs a second connection for phases 1 and 3). | read source
F-billing-06 | Low | parity | `Dec` is i128-coefficient, not Python's 28-digit context | `dec.rs:1-18`; legacy `pricing_quote.py:43-47,103-117`, `purchase_settlement.py:113-124`, `schemas.py:109-117` | For every in-bound input (credits <= 1e6, rate <= ~17 digits, percentages) results are exact and identical (rounding is ROUND_HALF_UP via `quantize_half_up`, `dec.rs:150-180`; division by 100 is exact; `str()` rendering reproduces `to-scientific-string`, `dec.rs:206-245`). Divergence only for operands > 28 significant digits (e.g. an operator-set `credit_uplift_pct` row in `billing_pricing`; I did not verify whether `PUT /pricing/{key}` bounds digits): Python rounds/raises `InvalidOperation`; Rust computes exactly or returns `None` (500). Python-accepted inputs `Decimal("1_0")` and non-ASCII digits are rejected by `Dec::parse`. | read source
F-billing-07 | Low | security | Legacy weaknesses preserved | no JWT `aud` check (`auth.rs:5`); `/metrics` unauthenticated; webhook has no event-id/timestamp replay record (idempotent only by purchase/donation state: `routes/webhook.rs:107-231`); `/internal/*` token is service-wide with org taken from the URL (`routes/internal.rs:5-9`; D-01 q7); no rate limiting anywhere | Not regressions; owner decisions. Webhook HMAC itself is sound (see Claim verification). | read source
F-billing-08 | Low | build/docs | Stale "not a workspace member / no Cargo.lock entry" statements | `Cargo.toml:10`, `Dockerfile:1`, `REQUESTS.md:7` vs workspace members and lock:311 | Misleading status text; the lock entry is hand-written (cross-cutting). | read source
F-billing-09 | Low | parity | Outbox publish is sequential per row and carries no trace headers; NULL `kafka_key` would publish with an empty key (random partition in aiokafka, fixed partition in Rust) | `crates/bliss-outbox-worker/src/lib.rs:88-110,253`; legacy `outbox_poller.py:197-203` | Billing always sets a key (`store/outbox.rs:25-30`, legacy `outbox_helpers.py`), so the key case is theoretical. Loss of `traceparent` is an OTel gap. | read source
F-billing-10 | Info | parity | sslmode semantics differ for non-production | `config.rs` `sqlx_database_url`; legacy `config.py:111-136` (any non-`disable` sslmode -> verifying context) vs sqlx `require` (no verification) | Production requires `verify-full` (config.rs prod problems list, mirrors `config.py:33-43`), so only staging/dev differ. | read source

### Security & tenant isolation notes
* Authn: bearer JWT through `bliss_auth::Authenticator` (EdDSA only, issuer checked, `sub/exp/iat` required, 30 s leeway, any truthy `aud` rejected: `crates/bliss-auth/src/jwt.rs:134-178,205`) + stale-authorization guard with `RearmOnReject`. Equivalent to PyJWT call at `auth.py:75-84`. Rust requires `org_id` claim to be a UUID (`org_scope`, `store/mod.rs`): a non-UUID `org_id` is a 500 on every JWT route (also an unhandled driver error in legacy). `org_admin` = JWT role; `platform_operator` = row in `platform_operators` (`auth.rs:50-59` vs `platform_authz.py:15-34`).
* Webhook: HMAC-SHA256 over the raw body, hex, constant-time compare, fail-closed when the secret or signature is empty (`razorpay.rs:225-234`; legacy `razorpay.py` webhook verify). Org is never read from the payload; settlement uses the stored purchase row.
* Internal routes: `X-Internal-Token` via `bliss_internal_auth::matches` (constant time, fail-closed on empty expected/provided: `crates/bliss-internal-auth/src/lib.rs:25-35`); order of checks (body decode -> 401) reproduced (`routes/internal.rs:35-60`).
* Tenant isolation in effect: purchases/donations/ledger/memberships are filtered by `org_id` (and `user_id` for donations) on the first lookup, then by id (legacy). IDOR check: `GET /purchases/{id}` -> `fetch_for_org(id, org)` (`store/purchases.rs:91`), `retry/confirm` -> `fetch_for_org` then lock-by-id, donation get/confirm -> `id AND user_id AND org_id` (`store/donations.rs:97`). No regression found; no hardening added.
* Secrets: `razorpay_key_secret/webhook_secret/internal_token` are plain `String` in `Settings` (Debug derive on Settings not checked for redaction: NOT VERIFIED).
* Non-superuser role requirement is new and only meaningful once policies exist (F-01/F-02).

### Build-readiness static findings
* All `mod` declarations resolve (script over lib.rs, store/mod.rs, routes/mod.rs: 0 missing). No `use <crate>::` of an undeclared dependency (heuristic script over src+tests: 0 findings). All Cargo.toml dependencies exist in Cargo.lock; billing-svc lock entry dependency list matches Cargo.toml (lock:311-340).
* Shared-crate APIs referenced from `main.rs` exist (`AuthzGuard::from_env`, `FailFastPolicy::RearmOnReject`, `migrate::run_with_lock_key`, `spawn_pool_gauges`, `describe_metrics`, `http_metrics::install_recorder/instrument`, `Authenticator::verify_bearer`, `OutboxWorker::new/spawn`, `KafkaPublisher::partitioner`); signatures not type-checked.
* `store/outbox.rs:27` binds a `String` into `CAST($4 AS jsonb)`; `bliss-outbox` needs sqlx `json` feature that the workspace sqlx declaration lacks (REQUESTS.md:25-29 flags it). NOT VERIFIED.
* `clippy` runs with `unwrap_used = warn` + `-D warnings` in CI; lib code uses `Result`; not checked line by line.
* Everything else is NOT VERIFIED, REQUIRES ISOLATED VALIDATION (types, borrows, axum 0.8 `MethodRouter::fallback` with a zero-argument closure returning `Ready<Response>` at `routes/mod.rs:87-90`, handler extractor ordering).

### Test & evidence status
| Category | Status |
|---|---|
| unit | Written-never-run (50 `#[test]` in 19 files) |
| integration/db | Written-never-run (`tests/postgres.rs`, 5 `#[ignore]`; runner script `tests/run-postgres-tests.sh` never executed) |
| rls | Missing (no policies exist; phase0 evidence shows 0 policies) |
| redis | Missing |
| kafka | Missing (no outbox/partitioner test in this crate; shared-crate evidence stale, see cross-cutting) |
| http | Missing |
| ws | n/a |
| security | Missing (no HMAC, internal-token, auth-order test over HTTP) |
| differential | Missing (no billing entry in `tools/parity-runner`/`golden-capture` or `evidence/`) |
| failure/concurrency | Missing (advisory-lock interlock with a Python replica untested) |
| docker/CI | Missing (image never built; no workflow job) |

### Claim verification
* Billing D-01: what exactly is implemented. VERIFIED-IN-SOURCE: app-level predicates only, identical to legacy; transaction-local `app.org_id` set (`bliss-db/src/tx.rs:64`) but read by nothing; `app.bypass_rls` set for system scope (`tx.rs:79`) but read by nothing; no RLS migration, `FORCE`, or `require_forced_rls` call (`main.rs:10`). Doc `OWNER_DECISIONS_REGISTER.md` (section "Merged record: D-01 — Billing tenant isolation and database roles") is consistent with this ("billing is NOT_STARTED" wording at its end is stale: the service is implemented).
* `Db::connect` refusing superuser outside development: VERIFIED-IN-SOURCE (`main.rs:66-69`, `bliss-db/src/pool.rs:85-95`). Billing staging compose uses bootstrap superuser: VERIFIED-IN-SOURCE (`docker-compose.billing-staging.yml:94,115`). Effect: Rust billing would refuse to start there.
* All 24 billing routes: VERIFIED-IN-SOURCE (table above; `app.rs:37-87`).
* Razorpay webhook HMAC: VERIFIED-IN-SOURCE (raw bytes, constant-time, fail-closed): `routes/webhook.rs:81-88`, `razorpay.rs:225-234` (`hmac_hex`, `constant_time_eq` at :60-76 region). Not executed.
* Internal-token routes: VERIFIED-IN-SOURCE (`routes/internal.rs:24-33`).
* Decimal: VERIFIED-IN-SOURCE that `Dec` is i128 coefficient + i32 exponent, no 28-digit context emulation (`dec.rs:1-18,26-30`); equivalence holds for bounded inputs (F-06).
* Advisory locks: VERIFIED-IN-SOURCE. Order locks `hashtext('purchase_order:{id}')` / `donation_order:{id}` as transaction locks (`store/mod.rs:130`); ledger debit lock `hashtext('credit-debit:{org}:{key}')` (`store/ledger.rs:51-58`) identical to `ledger.py:103-108`; migration lock `pg_advisory_xact_lock(hashtext($1)::bigint)` key `billing-svc:migrations` (`bliss-db/src/migrate.rs:69`, `main.rs:93`); outbox drain lock `taskboard:billing:outbox-drain`.
* Renewals/reconciliation, "no production unit existed in legacy": VERIFIED. Renewals: `app/jobs/run_renewals.py` docstring "not yet wired into infra/systemd", `infra/systemd` has no renewals unit, `scripts/` has no `run-billing-renewals.sh` (listing: only billing-sync.sh [auth-svc AEIV job], create-billing-db.sh, run-billing-reconciliation.sh). Reconciliation: staging-only timer/service (`infra/systemd/blisswork-billing-reconciliation-staging.*`) pointing at `docker-compose.billing-staging.yml`. Rust adds no scheduler (`jobs.rs:15`).
* Outbox + partitioner (murmur2 for Python producer): VERIFIED-IN-SOURCE. Legacy producer is `aiokafka==0.12.0` (`requirements.txt`) via `LazyKafkaProducer` with no explicit partitioner (`services/shared/kafka_lazy_producer/kafka_lazy_producer.py:60` sets only `acks="all"`), so aiokafka's default murmur2 partitioner applies. Rust `Partitioner::Murmur2` (`main.rs:136`), implementation `bliss-kafka/src/partitioner.rs:52-91` re-derived by me against Kafka's Java `Utils.murmur2` (seed 0x9747b28c, tail switch, `& 0x7fffffff`, modulo over partition count): matches by reading. Execution/vectors: DOC-ONLY (vectors "verified in an independent Python port").

### Owner decisions touching this entry
* D-01 (open): implemented now = legacy behaviour with a localized `store/` boundary; missing = RLS/FORCE RLS, `org_id` on `credit_purchase_attempts`, outbox event classification, rate limiting, signed internal assertion, role split. Impact: Rust billing is not a security improvement over legacy and adds a startup refusal (F-02).
* Related owner questions not decided: D-01 q7 (internal token trust boundary), q4 (limiter numbers), retention exception.

### Audit limitations
No DB/Docker/network. Live prod role attributes (`rolsuper/rolbypassrls/idle_in_transaction_session_timeout`) not checked. `razorpay.rs` provider-contract caveats (capture hedge, receipt filter) are staging gates inherited from legacy docstrings, not re-verified. `validate.rs` (pydantic/FastAPI error-text reproduction, 492 lines) and `dto.rs` were sampled, not diffed field by field; docs admit approximated `json_invalid`/datetime messages.

======================================================================

---

## 1. Entry #3 doc-converter (Python, stdlib http.server)

### Classification
`PARITY_VALIDATED` at the evidence revision, but it does NOT hold for the current tree as a build. Effective status: **TESTED_PARITY_PENDING (stale; rerun required)**.

- The source files under rust-services/doc-converter/ are byte-identical to the freeze (every file hash matches; no file added or removed).
- The test inventory equals the executed run: the 45 unit-test function names in evidence/phase0/workspace-tests.txt (2026-11-18T06:34Z) all exist in current src (41 `#[test]` + 4 `#[tokio::test]` = 45), plus 10 integration tests.
- But:
  1. The behavioural evidence is dated 2026-11-17 (environment.txt 06:40Z; quality-gates 07:11Z). The evidence contains no per-file hash, so equality of the 11-17 bytes with the freeze bytes is unprovable.
  2. The build inputs it used (`cargo ... --locked` against the 11-17 lock) differ from the current Cargo.lock and workspace Cargo.toml, and the current lock is corrupt (F-X-01). doc-converter depends on `nix`, and the lock has no `nix 0.30.1` package.
  3. Docs agree it is not closed: gate OPEN (doc-converter-migration.md §18, Security and Performance PARTIAL), zip-parser corpus not built. The matrix row (MIGRATION_STATUS.md (section "Merged record: Inventory completion matrix (16 entries)") #3) says SOURCE_COMPLETE_PENDING_REVIEW while the migration report says PARITY_VALIDATED. These conflict.

### Surface inventory
| | legacy | Rust |
|---|---|---|
| routes | POST /convert?kind=, GET /healthz, GET /metrics, any other method falls through to http.server 501 | same 3 + 501 fall-through (src/server.rs `handle`/`do_get`/`do_post`) |
| LOC | app 580 py, tests 1000 | src 2722, tests 456 (+ tests/parity 62 scenarios + 7 large) |
| DB/Kafka/Redis/JWT | none | none (no bliss-* deps, by design; Cargo.toml:11-16) |
| CLI | none | `doc-converter healthcheck` (replaces the python urllib healthcheck) |
| workspace | n/a | member in rust-services/Cargo.toml; Dockerfile + deploy overlay present; CI job `doc-converter` in .github/workflows/rust-services.yml (never run on GitHub) |

### Parity table
| area | verdict | reason |
|---|---|---|
| API/routes | MATCH (evidence stale) | 62 scenarios incl. routing, kind selection, framing, magic confusion, hostile inputs; 59 identical + 3 pinned (malformed Content-Length rejected by hyper with 400: rules 032/035/991). Evidence 11-17. |
| business logic | MATCH (evidence stale) | prlimit/soffice argv identical (src/convert.rs:84-125 vs app/convert.py:19-37); CSV/JSON byte parity by 1,100+ vectors from CPython. |
| database/RLS | N/A | no database |
| Kafka / Redis | N/A | none |
| workers/jobs | N/A | none |
| external integrations | MATCH | LibreOffice only; no outbound network; same sandbox profile file (services/doc-converter/profile-template, one copy). |
| observability/OTel | MATCH | hand-rolled Prometheus text + JSON log line; no OTel in legacy either. |

### Findings
- F-DC-01 | Medium | test | PARITY_VALIDATED status claim is stale for the build (see F-X-01). doc-converter-migration.md headline says PARITY_VALIDATED while the same file's §18 says gate OPEN; the master tracker and matrix disagree. Evidence kind: read source + stat/sha.
- F-DC-02 | Medium | security/parity | Zip pre-check parser swap not differential-tested. src/validate.rs:41-45 maps every non-IO `ZipError` to `Unconvertible` (422). Legacy app/validate.py:22-26 catches only `BadZipFile`, so other exceptions end as `internal` (500). Behaviour at the edges of acceptance (prepended data, trailing garbage, zip64, duplicate names, bad EOCD counts, unsupported methods, large comments) is unproven; LibreOffice remains the final authority. Doc admits "zip-parser acceptance corpus to build" (§15.5, §16). NOT VERIFIED, REQUIRES ISOLATED VALIDATION.
- F-DC-03 | Low | security/test | In-image canary tests with positive controls (test_inimage.py: macro/link/formula must not fire, and fire under a permissive profile) are not ported (doc §16). Mitigation: the same profile file is copied into the image and pinned byte-identical by a unit test; scenarios 066-068 show identical outputs for macro/link/formula documents.
- F-DC-04 | Low | parity | Sheet order is a heuristic (mtime, inode, name), inherited unchanged: src/convert.rs:`sheet_files` vs app/convert.py:`_sheet_files`. Wrong order possible on a non-tmpfs filesystem.
- F-DC-05 | Low | ops | Large-file performance table (200-page DOCX, 50 MB XLSX, 96 MB XLS) never re-measured (doc §13). `--scenarios-dir scenarios-large` exists but was not run.

### Security notes (doc-converter)
- Zip: central-directory-only inspection, same limits as legacy (entries 20000, total uncompressed 1 GiB, ratio 200 above 1 MiB, encrypted flag): src/validate.rs:`check_entries` vs app/validate.py:`check_zip`. Ratio compare is integer (`size > ratio*packed` in u128) versus Python float division; same result except float rounding at extreme sizes.
- Magic check precedes everything (`check_magic`); short files simply fail to match.
- Path traversal: the input path is `<jobs_root>/<uuid32>/in/in.<kind>` where `kind` is chosen from the static spec table (src/spec.rs); no client-supplied filename or path component is used. SSRF: no network code (the converter runs on an internal-only network; evidence security-check.txt shows 18/18 incl. no internet/DNS).
- Sandbox: `env_clear` + only PATH/HOME/LANG, own process group killed on timeout and again after exit, prlimit cpu/nofile/fsize, 0700 job dirs, workspace removed (awaited) before the response is written, graceful drain <= 8 s (src/convert.rs:`run_soffice`, `JobDir`; src/server.rs). Match with legacy.
- Limits: `CONVERT_*` env names/defaults identical (src/config.rs vs app/config.py). RLIMIT_AS/NPROC off by default, as legacy.

### Test & evidence status
| category | status |
|---|---|
| unit | Executed OK 2026-11-17/18 (45 pass); same 45 names exist now; build inputs changed since |
| integration (hermetic http) | Executed OK 11-17/18 (10 pass); same caveat |
| http/differential vs Python | Executed OK 11-17 (control 62/62; live 62/62; golden 62/62; original Python suite 15/15) |
| security (container sandbox) | Executed OK 11-17 (18/18) |
| failure/concurrency | busy 503, timeout, output cap scenarios executed 11-17 |
| zip fuzz / canary | Missing |
| docker | image built 11-17 (762 MB); not rebuilt since |
| CI | Written, never run on GitHub |

### Claim verification
- Zip parser acceptance: DOC-ONLY for parity (no corpus); VERIFIED-IN-SOURCE for limits (src/validate.rs:55-78).
- Sandboxing/limits: VERIFIED-IN-SOURCE (src/convert.rs).
- SSRF/path traversal: VERIFIED-IN-SOURCE (no network code; fixed in-path name).
- Evidence: DOC + artifacts present (evidence/doc-converter/, 11-17); revision binding NOT PROVABLE.

### Owner decisions touching this entry
None open. Open validation items: zip differential/fuzz, canary tests, large-file performance, CI run.

### Audit limitations
No build; evidence files carry copy mtimes (2026-11-23 05:33), so only embedded timestamps were usable.

---

## 4 email-worker
### Classification: IMPLEMENTATION_BLOCKED
The worker logic (invite worker, relay consumer, claim/reaper, DLQ, templates, attachments, presence gate, health heartbeats) is written, but there is NO working SMTP send path: `lettre` is not declared in `email-worker/Cargo.toml`, is absent from `Cargo.lock`, the `smtp-lettre` feature is an empty list (`Cargo.toml:22`), and without that feature `mail::build_transport` returns an error that makes `main` exit non-zero (`mail.rs:228-232` -> `runtime.rs:111` -> `main.rs:21-24`). The Dockerfile builds without the feature (`Dockerfile:3-4,18`), so the produced image cannot start. Enabling the feature as the code stands would not compile (unresolved `lettre`). Beyond the blocker, nothing was compiled or run.

### Surface inventory
| Item | Legacy | Rust |
|---|---|---|
| HTTP routes | 0 (pure consumer) | 0 (no port; `healthcheck` subcommand reads heartbeat files, `health.rs`) |
| Consumers | 2: invite worker (`auth.events`, group `email-worker`, earliest, manual commit), relay (`messaging.events.v1`+`task.events.v1`, group `email-worker-relay`, latest) | same 2 (`worker.rs:~105-135`, `relay.rs:~185-230`, `Consumer::with_offset_reset(.., "latest")` for relay; `Consumer::new` = earliest, `bliss-kafka/src/consumer.rs:45-52`) |
| Producers | DLQ `email-worker-dlq` (aiokafka, keyless) | DLQ via `bliss-kafka` Producer, key = event id, Murmur2 (`dlq.rs:96-101`) |
| Workers | relay reaper (30 s) | `RelayConsumer::reaper_loop` (`relay.rs:269`) |
| Outbound HTTP | auth-svc `/internal/outbox-events/{id}`, user lookup; messaging-svc attachments; integrations-svc provider mail | `clients.rs` (HttpIdentity, HttpAttachments, HttpProviderMail) |
| Redis | `presence:u:<id>` ZCOUNT | ZRANGEBYSCORE emulation (`presence.rs:56-70`) |
| Migrations | 5 | same 5 reused; lock key `taskboard:email-worker:migrations` (`runtime.rs:38`; legacy `migrations.py:13`) |
| LOC | 4,941 py | 6,679 rs incl. `testkit.rs` 691 (cfg(test)) |
| Workspace / Dockerfile / CI | n/a | member yes; Dockerfile yes (no feature); no CI image job |

### Parity table
| Area | Verdict | Reason |
|---|---|---|
| API/routes | MATCH (n/a) | none in either |
| business logic | PARTIAL | decision logic ported, but cannot send mail: `mail.rs:214-233`. Templates are hand-composed (not Jinja): byte equality unverified (doc `email-worker-migration.md:137`) |
| database/RLS | MATCH (source) | same SQL (`pg_store.rs:84-111` vs `worker.py:709-729`), no RLS, global keys, D-02a open |
| Kafka | PARTIAL | 3-state claim, seek-back-on-failure (`kafka_loop.rs:84-95,120-135`), poison threshold (`worker.rs:516-536`, permanent SMTP 5xx -> 1) match legacy; async commit failures unobservable (`bliss-kafka/consumer.rs:149-151`); `recv_batch` error drops already-collected messages (relies on reconnect+uncommitted offsets) |
| Redis | MATCH, fail-open (`presence.rs:60-68`) | |
| workers/jobs | MATCH (source) | reaper deletes only `owner='relay'` pending rows older than `max(OFFLINE_THRESHOLD,180)` and never flips to `sent` (`relay.rs:24-26,281-299` vs `relay_consumer.py:1503-1538`) |
| external integrations | BLOCKED | SMTP missing; provider-mail path exists but process never starts |
| observability/OTel | GAP | `runtime.rs:16-17` "Not ported: OpenTelemetry spans (setup_tracing, Kafka traceparent extract/inject)"; DLQ sends no traceparent (`dlq.rs:20-21`). Heartbeat dir `/tmp/email-worker-health` and 180 s max age preserved (`health.rs:14-16`) |

### Findings
F-email-01 | High | build/ops | No SMTP transport: `lettre` undeclared, not in Cargo.lock; binary refuses to start | `Cargo.toml:18-22` (`smtp-lettre = []`), `Cargo.lock` (no `name = "lettre"`; email-worker lock entry :895-915 lists no lettre), `mail.rs:214-233`, `runtime.rs:111`, `Dockerfile:3-4`; `REQUESTS.md:44-60` | The shipped image exits at startup (fail-closed by design: "refusing to start rather than drop mail"). Also kills the integrations-svc provider-mail path and billing/org notices since the whole process stops before any consumer runs. `impl MailTransport` exists only in `lettre_transport.rs:124` (feature-gated), `mail.rs:313` (test `Scripted`), `testkit.rs:175` (test `FakeMailer`). | read source
F-email-02 | High | build (workspace gate) | CI `clippy --all-features` enables `smtp-lettre`, which compiles `lettre_transport.rs` against a crate that is not a dependency (E0432 `unresolved import lettre`) | `.github/workflows/rust-services.yml:70`; `lib.rs:41-42`; `lettre_transport.rs:19-25`; `Cargo.toml:22` | The CI quality gate for the whole workspace would fail (all services share that step). Reasoning from Cargo feature semantics, not executed. | read source
F-email-03 | Medium | build | `lettre_transport.rs` is written from memory of lettre 0.11, never compiled | file header lines 5-6 (`lettre_transport.rs`); uses `builder_dangerous`, `Tls::{Wrapper,Required,Opportunistic}`, `raw_header(HeaderValue::new(HeaderName::new_from_ascii_str(..)))`, `Attachment::new(..).body(..)`, `e.status()` | Feature names/APIs/TLS root store (rustls vs native) unchecked; adding the crate also needs `cargo deny/audit` clearance (`deny.toml`). aiosmtplib behaviours mapped in the doc (465 implicit TLS, STARTTLS required on 587/`SMTP_STARTTLS`, else opportunistic, auth only with username, 20 s) are the intended mapping, not verified. NOT VERIFIED, REQUIRES ISOLATED VALIDATION | read source
F-email-04 | Medium | ops | Compose healthcheck is `python -m app.healthcheck` | `docker-compose.prod.yml:863` (service email-worker starts :845) | The Rust image (`Dockerfile:30-31`) has no Python; compose override must be changed to `/app/email-worker healthcheck` or the container is permanently unhealthy | read source
F-email-05 | Medium | test | Templates not diffed against Jinja output | `templates.rs:1-12` (one-pass `{{ name }}` substitution + hand-composed `{% if/for %}` with Jinja whitespace rules), `templates_billing.rs`; doc admits goldens never generated (`email-worker-migration.md:137`); legacy tests `test_billing_notice.py`, `test_org_delete_notice.py`, `test_support_request.py`, `test_mail_attachments.py` have no Rust counterparts beyond 8+4 unit tests | Any whitespace/escape difference ships as visibly different mail. Jinja filters actually used are only `length`, inline-if and `loop.last` (legacy `templates.py:353-375`); markupsafe escape reproduced (`templates.rs:17-30`). Dead legacy modules `templates_invite.py/_relay.py/_user_mail.py/_env.py` verified unimported (grep over `app/`, `tests/`: only `templates_billing.py` imports `templates`) | read source
F-email-06 | Medium | security/data | Legacy flaws deliberately preserved | (a) worker DLQ is a deny-list that strips only 5 secret fields; invitee/user `email` and unredacted error text reach Kafka: `dlq.rs:75-82` (+ test asserting it, `dlq.rs:158-165`); (b) non-UUID `eventId` wedges the partition: `pg_store.rs:84-96` binds `$1::text::uuid`, claim error -> `ClaimOutcome::Error` -> never counted toward poison (`worker.rs:214-217`); (c) DLQ publish failure is logged and the offset still advances: `worker.rs:538-545`; (d) hard-coded personal address `siddhant.shende@consultrnr.com` as support-request fallback recipient: `worker.rs:65` (legacy `worker.py:55`); (e) internal-token defaults `dev-internal-token`, refused only in production (`config.rs:154-175`) | (a) PII leak to a Kafka topic, (b) one malformed event blocks the auth.events partition for this group, (c) lost dead-letter, (d) personal email in source and a possible misdirected support request, (e) dev secrets in non-prod. All are owner/product questions (REQUESTS.md:62-70), not regressions | read source
F-email-07 | Low | parity | DLQ key/partitioner differ from legacy (legacy keyless) | `dlq.rs:96-101` | DLQ consumers see different partition assignment; harmless unless a consumer assumes keyless | read source
F-email-08 | Low | ops | Privileged-role refusal is new | `runtime.rs:56-64`; live `email_user` attributes NOT VERIFIED; init script creates it plain (`infra/postgres/init/02-create-roles.sh:57`) | Rust refuses a superuser/BYPASSRLS role outside development; the table has no RLS so this adds only a startup risk | read source
F-email-09 | Low | test | 77 unit tests (24 are `testkit.rs` scenario tests with fakes) vs ~214 legacy test functions; 4 `#[ignore]` PG tests | `tests/postgres.rs`, `testkit.rs` | Claim/reaper/DLQ/presence logic is exercised only against in-memory fakes, not Postgres/Kafka/Redis/SMTP; none executed | read source
F-email-10 | Low | parity | Presence uses `ZRANGEBYSCORE` + emptiness instead of `ZCOUNT` (transfers members) | `presence.rs:56-70`, REQUESTS.md:20-22 | Same answer, extra bytes for large sets | read source
F-email-11 | Info | ops | Migrations run once up front instead of from the relay consumer only | `runtime.rs:118-123` | Removes a window; shares the legacy lock key so mixed replicas are safe by design | read source

### Security & tenant isolation notes
* D-02a: `email_consumed` / `mail_transport` have no `org_id`; every statement is a global coordination-key query run under `begin_system(CrossOrgWorker)` (sets `app.bypass_rls`, read by nothing) (`pg_store.rs:1-17`). Same as legacy.
* The tenant barrier for relayed mail is an application cross-check: event `orgId` must equal the recipient's `orgId` fetched from auth-svc (`relay.rs:442-449`; legacy `relay_consumer.py:1272-1281`); for `mail.outbound` the sender's org must equal the event org (`relay.rs:487` vs `:1318`). Preserved.
* Secrets: single-use URLs never travel on Kafka; fetched from auth-svc by `outboxId` (`worker.rs:246-262`), stripped from the DLQ envelope (`dlq.rs:30,75-82`); relay DLQ is an allow-list with envelope hashed (`dlq.rs:34-72`). Header injection: `safe_header`/`safe_filename` ported (`logsafe.rs`, `mail.rs` header sanitising). Attachment budget and fetch go through messaging-svc with the internal token (`clients.rs`). No SSRF surface found (bases come from env).
* Presence gate fails open on Redis error (skip mail; same as legacy).
* Timeouts: Redis 2 s (redis-py had none, `presence.rs:42-46`); auth/messaging/integrations clients carry the internal tokens in headers only.

### Build-readiness static findings
* `lettre` undeclared (F-email-01/02). All other `use` roots are declared (heuristic script). All `mod` files exist. `[lib]`/`[[bin]]` paths exist. `bliss-redis` APIs used exist (`RedisConfig{url,connect_timeout,response_timeout}` at `bliss-redis/src/lib.rs:52-56`, `zrangebyscore` :226).
* `Cargo.toml:18-22` feature comment instructs a manual edit (`smtp-lettre = ["dep:lettre"]` + `[dependencies] lettre`) that would also require a new lock entry plus transitive crates (hundreds of lines) which cannot be hand-written reliably. NOT VERIFIED.
* `testkit.rs` is `#[cfg(test)] pub mod` (`lib.rs:38-39`): fine.

### Test & evidence status
| Category | Status |
|---|---|
| unit | Written-never-run (77) |
| integration/db | Written-never-run (`tests/postgres.rs`, 4 `#[ignore]`) |
| rls | n/a (no policies; migration apply evidence only, 2026-11-17, phase0) |
| redis / kafka / smtp | Missing (fakes only) |
| http | n/a |
| security | Partial unit (DLQ scrub, header safety) never run |
| differential | Missing (templates, claim semantics) |
| docker/CI | Missing; image would fail at start |

### Claim verification
* `lettre` declared in Cargo.toml? NOT-FOUND (only a comment and an empty feature). Present in Cargo.lock? NOT-FOUND. Binary refuses to start? VERIFIED-IN-SOURCE (`mail.rs:228-232`, `runtime.rs:111`, `main.rs:21-24`). ANY working send path? NOT-FOUND (only feature-gated adapter that cannot compile and test fakes).
* SMTP implementation: VERIFIED-IN-SOURCE that a lettre adapter exists (`lettre_transport.rs`, 134 lines) and retry/classification logic around it exists (`mail.rs` MAX_ATTEMPTS 5, 0.5 s doubling to 8 s, permanent 5xx classification); unusable until the crate is added.
* Invite worker + relay consumer: VERIFIED-IN-SOURCE (above).
* DLQ (3 failures / 1 for SMTP 5xx): VERIFIED-IN-SOURCE (`worker.rs:~296-300,516-536`, legacy `worker.py:307,632`).
* Claim/reaper: VERIFIED-IN-SOURCE (`pg_store.rs:78-96`, `relay.rs:269-299`).
* Templates (Jinja -> Rust): VERIFIED-IN-SOURCE as hand-written placeholder substitution + Rust-composed control flow; byte equality NOT VERIFIED.
* D-02a: VERIFIED-IN-SOURCE as "implemented as legacy, global, no org column, no policy" (`pg_store.rs:1-17`).

### Owner decisions touching this entry
D-02a (open): implemented = legacy global-key behaviour; missing = any RLS/org column/grant redesign, retention/org-delete policy. Open questions in `REQUESTS.md:62-70` (DLQ content allow-list, non-UUID wedge, privileged role, sslmode). Decision to add `lettre` (new dependency, cargo-deny review) is a prerequisite not recorded as an owner decision. Impact: email-worker cannot replace legacy regardless of D-02a.

### Audit limitations
`relay.rs` (919 lines vs 1,583 legacy) and `worker.rs` were read for structure and the specific claims; I did not diff every handler (message.created gate arithmetic, `mail.outbound` provider-copy decision, attachment budgeting). `clients.rs` HTTP clients not checked for timeouts/redirect policy line by line.

======================================================================

---

## 5 graph-gw (Node/TypeScript, retained)

### Classification: RETAINED_NON_RUST (approval status: NOT APPROVED IN WRITING — agent recommendation only)
The service is untouched legacy Node/TS, deployed (2 replicas) in the production compose. No Rust work exists or is planned in this wave. The docs label it `RETAINED_NON_RUST_APPROVED` (`MIGRATION_STATUS.md (section "Merged record: Inventory completion matrix (16 entries)"):17`, `MIGRATION_STATUS.md:11`, `mixed_fleet_and_rollback_strategy.md (section "Merged record: graph-gw: retained Node/TypeScript (inventory entry 5)"):3`). That label is **stronger than the evidence**: the only "approval" is (1) an architecture-phase *proposal* and (2) the migration programme's own tracker sentence. No owner signature exists anywhere.

### Approval-record search (what exists, exactly)
| Source | What it says | Signed owner approval? |
|---|---|---|
| `mixed_fleet_and_rollback_strategy.md` (section "Merged record: GraphQL Gateway Disposition") (§2 "Decision: retain as Node/TS by default, not migrate in this wave"; present in $W and untracked in PROD at `PROD/docs/architecture/rust-target/`) | Agent-authored evaluation (Phase-1 audit citations, "AUDIT-VERIFIED"). Calls it a "Decision" but is an architecture recommendation. | NO |
| `target_architecture.md (section "Merged record: Architecture Decision Records"):82-84` ADR-16 | `Status: PROPOSED`. Not ACCEPTED. (Contrast ADR-17 DEFERRED and ADR-18 DEFERRED, both explicitly "requires OWNER-DECISION".) | NO — status is PROPOSED |
| `MIGRATION_STATUS.md (section "Merged record: BlissWork Rust Migration Master Tracker"):45` | "`graph-gw` is retained Node/TypeScript by current owner posture unless a later decision changes it." Unattributed, undated, no link to a message/record. Rows 26, 76, 99, 110 repeat it. | NO — assertion of a "posture", no record |
| `mixed_fleet_and_rollback_strategy.md (section "Merged record: graph-gw: retained Node/TypeScript (inventory entry 5)"):3-6` | Itself admits: "**No separately signed owner record exists in the repository**; if one is required, the owner should countersign this file." | NO (self-declared) |
| `docs/migration/rust/OWNER_DECISIONS_REGISTER.md:82` Q-GRAPHGW | "Provide the signed approval for retaining graph-gw as Node/TS (none located)". Status: open. | NO |
| `MIGRATION_STATUS.md (section "Merged record: BlissWork Rust Migration Status Audit"):19,47` (work copy and PROD root) | "Retained / OUT OF MIGRATION ... documented as retain-by-default". | NO |
| Handoff snapshot `/home/blisswork/handoff/blisswork-rust-handoff-20261123T053325Z/04-COMPLETE-16-ENTRY-INVENTORY.md:17` | "Retained Node/TypeScript | none by decision". `02-FINAL-SOURCE-MANIFEST.md`/`05-EXCLUDED-FILES-REPORT.md` only list the file. | NO |
| `git -C PROD log -- Bliss-Work/services/graph-gw` | Only ordinary feature/dev commits (672a2ce1, 5719031d, fa24441e, d6a8c810, aca2fa2d, ...). No commit message about retention. `git log --all -S"graphql_gateway_disposition"` returns only "Agent host session ... baseline checkpoint" snapshot commits; `PROD/docs/architecture/rust-target/` and `docs/migration/` are **untracked** (`git status` `??`), so the disposition docs were never committed or reviewed. | NO |
| `mixed_fleet_and_rollback_strategy.md` (section "Merged record: GraphQL Gateway Disposition") anywhere else under /home/blisswork | Only $W and PROD copies (identical path); no duplicates with a signature. | NO |

**Conclusion:** retention is an *agent recommendation* (ADR-16 PROPOSED) plus an unsourced "owner posture" sentence. It is a safe default (no code change = no risk) but cannot be reported as an owner-approved decision. Impact if the owner disagrees: a Rust port of graph-gw would be needed (async-graphql not in `Cargo.lock`); today nothing depends on that choice.

### Surface inventory (legacy; Rust = none)
- Legacy: `$W/services/graph-gw/src/*.ts` 1,866 lines total (config, context, depthLimit, index, loaders, logging, metrics, persisted, resolvers, routeLabels, schema, server, tracing, upstream + 4 vitest files + `test/*.node.mjs`), 13 `it()/test()` cases in `src/*.test.ts`. Dockerfile present. Prod compose: `PROD/docker-compose.prod.yml:1321-1352` (`replicas: 2`, `AUTH_BASE: http://auth-svc:8001`, `MESSAGING_BASE: http://messaging-svc:8004`), routed at `/graphql` in `PROD/infra/caddy/Caddyfile.internal:210,344`.
- **GraphQL operations (enumerated now from `services/graph-gw/src/schema.ts:68-81`):** 2 queries (`users(ids: [ID!]!)`, `inboxPeers(kinds: [InboxItemKind!])`); `grep Mutation|Subscription` in schema.ts = no matches, so 0 mutations, 0 subscriptions. This closes two "open" items in `mixed_fleet_and_rollback_strategy.md` (section "Merged record: GraphQL Gateway Disposition") §1/§3 (operation enumeration "never done"; "no write path ... not exhaustively confirmed") — the whole schema is 2 read-only queries.
- Rust: none (`ls $W/rust-services` has no graph-gw). CI: not in `.github/workflows/rust-services.yml`.

### Upstream contract verification (Rust source only; NOT compiled/run)
graph-gw calls:
1. `GET {AUTH_BASE}/auth/users?ids=<csv>` (`services/graph-gw/src/loaders.ts:72-77`), chunked at `MAX_USER_LOOKUP_ROWS`=200 (`packages/shared/src/api/responseLimits.ts:15`), parses with `UserDTO` (`packages/shared/src/types/domain.ts:23-56`), rejects if >chunk rows or any `roles.length > 2` (`loaders.ts:78-91`). Relies on: forwarded `Authorization` bearer, org scoping (absent ids omitted), array response.
2. `GET {MESSAGING_BASE}/api/v1/inbox/peers[?kinds=A,B]` (`resolvers.ts:62-70`), parsed with `InboxPeerDTO` (`domain.ts:813-821`: `peerId uuid, username|null, displayName|null, lastEventAt string, unreadCount int>=0, itemCount int>=0`), cap `MAX_INBOX_PEERS`=500 (`responseLimits.ts:3`).

| Check | Rust evidence | Verdict |
|---|---|---|
| auth-svc route exists | `rust-services/auth-svc/src/routes/mod.rs:129` `.route("/auth/users", get(auth::users_by_ids))`; handler `routes/auth.rs:587-594` | VERIFIED-IN-SOURCE |
| `ids` parsing / cap | `routes/auth.rs:536` `MAX_BATCH_IDS=200` equals legacy `services/auth-svc/app/routes/directory_service.py:21`; csv split, trim, dedupe, UUID-check, 400 on empty/invalid/over-cap (`auth.rs:565-585`) | MATCH (static) |
| org isolation / omission of foreign ids | `service.rs:309-321` `WHERE u.org_id = $1 AND u.id = ANY(...) ORDER BY u.username` inside `dbx::begin_org_str` tx (`auth.rs:590`) | MATCH (static) |
| response keys graph-gw/zod reads | `service.rs:54-84` `UserDto` serde renames: `id, orgId, orgName, username, displayName, email, roles, emailVerified, status, plan, avatarUrl, mfaEnrolled, orgRequireMfaForAdmins, orgMfaGracePeriodEndsAt, themePrefs, customTheme, customThemeRevision` ⊇ every key `UserDTO` requires (`id, orgId, username, displayName, email, roles` + defaults) | MATCH (static) — `emailVerified` always bool (legacy optional; zod accepts) |
| messaging route exists | `messaging-svc/src/app.rs:145` `.route("/inbox/peers", get(api::list_inbox_peers))`, nested under `/api/v1` (`app.rs:279`) behind the JWT verifier layer (`app.rs:99`) | VERIFIED-IN-SOURCE |
| `kinds` param | `api.rs:1346-1356` upper-cases, drops unknown, empty-after-filter => 400 (`api.rs:1400`); graph-gw only sends a validated subset (`resolvers.ts:62-63`) | MATCH for graph-gw's usage |
| response keys | `store/inbox.rs:395-410` `InboxPeerDto` renames `peerId, username, displayName, lastEventAt, unreadCount, itemCount`; unit test pins JSON at `inbox.rs:669`; SQL cap `MAX_INBOX_PEERS` bound at `inbox.rs:557` | MATCH (static) |
| error envelope (`ApiErrorBody`, `upstream.ts:331`) and `X-Request-Id`/`traceparent` pass-through | not checked field-by-field here | NOT_VERIFIED — REQUIRES ISOLATED VALIDATION |

No differential/contract test was executed for either route against graph-gw; both Rust services are written-never-compiled (see their own parts). So "preserved" = **source-level key match only**.

### Parity table
| Area | Status |
|---|---|
| API/routes | N/A (retained) — upstream contracts MATCH statically (above) |
| business logic / DB / Kafka / Redis / workers / integrations | N/A — graph-gw owns no state; no Kafka/Redis/DB |
| observability | retained legacy (`src/metrics.ts`, `tracing.ts`) |

### Findings
- **F-graphgw-01 | Medium | ops/governance | "RETAINED_NON_RUST_APPROVED" label overstated.** Locations: `MIGRATION_STATUS.md (section "Merged record: Inventory completion matrix (16 entries)"):17`, `MIGRATION_STATUS.md:11`, `mixed_fleet_and_rollback_strategy.md (section "Merged record: graph-gw: retained Node/TypeScript (inventory entry 5)"):3`; underlying ADR-16 `Status: PROPOSED` (`target_architecture.md (section "Merged record: Architecture Decision Records"):84`). Consequence: a reader sees "approved" when no owner record exists. Evidence: read source/docs. (Rated by the docs themselves as "with caveat"; the headline word should be `RETAINED_NON_RUST (approval pending: Q-GRAPHGW)`.)
- **F-graphgw-02 | Info | docs | Operation-enumeration "open item" is closable**: schema has exactly 2 read-only queries (`schema.ts:68-81`).
- **F-graphgw-03 | Low | test | Upstream contract coverage**: `MASTER_MIGRATION_AUDIT.md` (section "Merged record: Cross-service contract audit (source level)") lists the two routes, but no Rust test runs graph-gw against Rust auth-svc/messaging-svc; only the messaging DTO key unit test (`inbox.rs:669`) and auth `parse_user_ids` tests (`auth.rs:630-636`) exist (written-never-run).

### Owner decisions touching this entry
Q-GRAPHGW only (signed approval to retain). Without it: retained as-is, no work blocked. Cannot conclude "approved".

### Audit limitations
Did not execute graph-gw tests or any HTTP; did not diff error bodies; Node dependency tree not present (`node_modules` absent).

---

---

## 4. Entry #6 integrations-svc (Python/FastAPI)

### Classification
**FULLY_IMPLEMENTED_UNVALIDATED**, with one entry-level blocker (KMS KEK) and a hard compile blocker (Cargo.lock).

Decisive evidence: all 9 legacy business routes, the 3 infra routes, the outbox poller, refresh worker, org.deleted consumer and prune CLI exist in Rust source. A live differential against the legacy exists (evidence/integrations-svc/differential/summary.txt: 16 scenarios, 215 steps, 210 identical, 26 accepted differences, 0 unexpected, 28 DB sections compared), but (a) providers were mocks (`fake_provider.py`), (b) it ran 2026-11-20 05:44-05:46Z, (c) eight source files changed after the freeze (app.rs 64 lines, config.rs 37, main.rs 37, middleware.rs 19, refresh.rs 5, workers.rs 65, lib.rs 3, Cargo.toml 1) and `legacy_exact.rs`, `trace.rs`, `structlog_layer.rs`, REQUESTS.md are new, all uncompiled. Plus D-I6 hard refusal.

### Surface inventory
| | legacy | Rust |
|---|---|---|
| routes | GET/PUT/DELETE /api/v1/integrations/app-credentials[/{vendor}] (3); GET /api/v1/integrations; POST /api/v1/integrations/{provider}/connect/start; DELETE /api/v1/integrations/{id} (also catches literal `app-credentials`); GET /ext/{provider}/oauth/callback; POST /internal/messages/send; /healthz, /readyz, /metrics; /docs /redoc /openapi.json non-prod | the same 9 + 3 (src/app.rs:94-123); docs trio -> 404 `{"detail":"Not Found"}` |
| workers | outbox poller, refresh worker (60 s, window 10 min, batch 50, concurrency 5), org.deleted consumer | same constants (refresh.rs:31-37), src/workers.rs |
| CLI | `python -m app.jobs.prune_event_tables [--dry-run]` | `integrations-svc prune-event-tables [--dry-run]`, `healthcheck` |
| migrations | 22 SQL files (0001..0022), lock key `taskboard:migrations` | reuse the legacy dir (/migrations) with the same lock key (main.rs:23) |
| LOC | app 5356 py, tests 4083 | src 7076, tests 2921, differential harness (python) |
| workspace/CI | n/a | member; Dockerfile; overlay; no dedicated CI job |

### Parity table
| area | verdict | reason |
|---|---|---|
| API/routes | PARTIAL (evidence stale) | route set equal; non-prod docs routes 404 (GAP, non-prod only); differential 0 unexpected on pre-edit source. |
| business logic | PARTIAL | OAuth, connect, send claim/resolve, refresh claim all read as equivalent (details below); post-edit code unexecuted. |
| database/RLS | PARTIAL | org-scoped `begin(Tenant)`; callback runs state lookup in `AuthPreContext` system scope then tenant scope (stricter than legacy bypass); startup `require_forced_rls` on 6 tables (main.rs:75). |
| Kafka | PARTIAL | outbox: murmur2 selected (workers.rs:83), idempotence on (as legacy `enable_idempotence=True`); consumer: group, topic, manual commit; see F-IS-04. |
| Redis | PARTIAL | authz guard + rate limit (D-06 open). |
| workers/jobs | PARTIAL | same constants; consumer purge tables identical (7, org_keys last). |
| external integrations | PARTIAL | Slack/Google/Microsoft endpoints hard-coded (provider/http.rs:`Endpoints::default`); mock-only evidence. |
| observability/OTel | GAP | no OTel; no size summaries; env-gated traceparent only. |

### Findings
- F-IS-01 | High | parity/ops | D-I6 premise is contradicted by source. OWNER_DECISIONS_REGISTER.md (section "Merged record: D-I1 .. D-I10: integrations-svc accepted differences (decision records)") and REQUESTS.md item 3 say only `DevKekProvider` exists in bliss-crypto and a KMS provider is "needs shared bliss-crypto work". But crates/bliss-crypto/src/vault.rs (`VaultTransitKekProvider`, :32-215, exported at lib.rs:39) implements Vault Transit wrap/unwrap with the legacy validation messages ("DATA_KMS_KEY_ID must be set ...", "KMS backend ... not wired", "VAULT_ADDR and VAULT_TOKEN are required ...") and is already wired in auth-svc/src/state.rs and messaging-svc/src/crypto_boundary.rs. integrations-svc hard-wires `DevKekProvider` (src/main.rs:95) and refuses any other provider at startup (src/config.rs:117-121, message "not implemented ... owner decision D-03"). Config does not even read DATA_KMS_BACKEND/DATA_KMS_KEY_ID/VAULT_ADDR/VAULT_TOKEN or enforce the https-Vault production check (legacy config.py:128-148). If production runs `kms`, the Rust service cannot start (loud, safe) and cutover is blocked by wiring work, not by missing crypto. Committed compose files do not set DATA_KEK_PROVIDER (value may come from an env_file, not read per audit rules). vault.rs only has mock-server tests; Vault interop never run.
- F-IS-02 | High | test | Differential evidence predates the current source (see classification) and used mock providers only; `unexpected: 0` applies to the pre-edit binary. 26 accepted differences (D-I1 headers/body for garbage id, etc.) are all recorded in report.json. Kafka scenario `kafka_integration_events` has 0 steps in rust.json (checked via phase JSON: after_kafka_recovery 3 events, 3 distinct ids, 3 published).
- F-IS-03 | Medium | parity | Outbox record bytes differ from legacy. Legacy `json.dumps(payload)` (default separators `", "`/`": "`, `ensure_ascii=True`; services/integrations-svc/app/outbox.py `value_serializer`) vs Rust `serde_json::Value::to_string()` (compact, raw UTF-8; crates/bliss-outbox/src/lib.rs:125,246). Same JSON value, different bytes; matters only to a byte-level consumer or dedup by hash.
- F-IS-04 | Low | parity | org consumer reconnect delay: legacy fixed 5 s (org_consumer.py), Rust exponential 1-30 s (workers.rs:`backoff`). Offset reset default differs (D-I9, below).
- F-IS-05 | Low | parity | OAuth callback commits the state deletion before the token exchange and before `expires_in`/scope parsing (src/oauth_routes.rs:`tx.commit()` after `config_for`; `expires_in()`/`scopes_of()` errors then return 500 with the state already consumed). Legacy keeps deletion in the transaction that rolls back on an unhandled exception. Edge only; the authorization code is single-use at the provider anyway.
- F-IS-06 | Info | security | Hardening difference: `send_chat_message` rejects chat ids `""`, `"."`, `".."` as a definitive error (src/provider/microsoft.rs:70-72). Legacy `quote(chat_id, safe='')` leaves `..` unencoded and would call `/chats/../messages`. Callers are internal (X-Internal-Token), so low risk either way.
- F-IS-07 | Low | observability | `http_request_size_bytes`/`http_response_size_bytes` not ported (main.rs comment); OTel spans/export absent; `db_pool_*` and RED metrics are ported.
- F-IS-08 | Low | build | integrations-svc/REQUESTS.md items 1 and 3 are stale (murmur2 now implemented; Vault provider exists).
- F-IS-09 | Info | parity | Non-prod docs routes (/docs, /redoc, /openapi.json) 404 in Rust (REQUESTS.md Q2 open). Legacy serves them when `TB_ENV` is not production.

### Security & tenant isolation notes
- Token encryption: bliss-crypto Cryptor (per-org DEK, AES-GCM envelope, blind index) with Python interop evidence (evidence/phase0/crypto-interop.txt, 2026-11-17T10:27Z: Rust consumes Python output, Python verifies 1,746 Rust items, 0 mismatches). All bliss-crypto src files match the freeze. Dev KEK only for this service (F-IS-01). `org_keys` purged last; DEK cache purged on org.deleted (workers.rs:`purge_org`).
- OAuth: state is `secrets.token_urlsafe(32)` equivalent (`oauth::random_token(32)`), PKCE verifier/challenge, 10-minute expiry, single-use, browser-session cookie (HttpOnly, SameSite=lax, Path=/ext, Max-Age=600, Secure when redirect_uri is https; app.rs:799-808), cookie name derived from state, provider must match state row, snapshot of client id/secret encrypted at start, reconnect by a teammate refused (ON CONFLICT ... WHERE owner_user_id = EXCLUDED.owner_user_id). Return target is a mode (`desktop` or fixed `/app/integrations`), never a client URL (finish.rs `DESKTOP_RETURN`, unit test `a_client_supplied_return_value_can_never_become_a_redirect_target`). Matches legacy.
- Enterprise plan gate and `org_admin` gate for token-paste providers preserved (app.rs:553-575).
- Webhook signature validation: legacy has NO webhook receiver (main.py mounts only router, internal_router, oauth_router; no hmac/signature code under app/; `receives_webhooks=False`, providers/base.py:42,61); Rust has none either; every `/ext/*/webhook*` path 404. Nothing to compare; `webhook_token` is still generated for slack token-paste connections (app.rs:695), as legacy.
- SSRF: provider base URLs are compile-time constants (provider/http.rs `Endpoints::default()`, only tests substitute); redirects disabled (`Policy::none()`), 10 s/15 s phase timeouts, user-supplied values only appear percent-encoded in URL paths (`quote`) or JSON bodies. Same as legacy httpx (follow_redirects off by default). No user-supplied URL is ever fetched.
- Internal send: validation precedes token check (FastAPI order), 1 MiB cap, idempotency claim table `message_send_attempts`, ambiguous outcome stays `sending` -> 409.
- Rate limit: 600/min per user/IP, fail-open on Redis errors (middleware.rs:34-40), key `integrations-svc:ratelimit:<bucket>:<window>` (D-06 open).
- No `.env` files read; no secrets logged in the code paths read.

### D-I1..D-I10: constants and actual default behaviour
| ID | constant / location | default today | verdict |
|---|---|---|---|
| D-I1 | `legacy_exact::D_I1_NON_UUID_CONNECTION_ID_IS_500 = false` (legacy_exact.rs:16), used app.rs:866-872 | 404 `connection not found` | VERIFIED-IN-SOURCE; legacy 500 observed in differential (report.json shows legacy `internal_error` vs rust `not_found`, plus CSP/permissions/referrer headers missing on the legacy 500) |
| D-I2 | `D_I2_RETRY_AFTER_ON_SUCCESS = false` (legacy_exact.rs:21), used middleware.rs:156-165 | `Retry-After: 60` only on 429 (middleware.rs:145); `X-RateLimit-*` on success | VERIFIED-IN-SOURCE; legacy slowapi behaviour DOC-ONLY |
| D-I3 | none | `JoinSet` under `Semaphore(5)` (refresh.rs:123-124) | VERIFIED-IN-SOURCE |
| D-I4 | none | limiter returns `None` on Redis error (`.await.ok()`, middleware.rs:34-40) so health is 200 with Redis down | VERIFIED-IN-SOURCE; legacy 500 DOC-ONLY |
| D-I5 | none | hyper rejects malformed Content-Length before middleware; `body_size_middleware` 400 branch unreachable for non-numeric | DOC-ONLY (hyper behaviour) |
| D-I6 | none; config.rs:117-121 | startup refusal for any provider but `dev` | refusal VERIFIED; "only DevKekProvider exists in bliss-crypto / needs shared work" CONTRADICTED (F-IS-01) |
| D-I7 | `D_I7_INVALID_CLAIM_UUID_IS_500 = false` (legacy_exact.rs:24), used app.rs:262-277 | 401 `missing claims` | VERIFIED-IN-SOURCE |
| D-I8 | trace.rs:`enabled`; config.rs:190; workers.rs:62,96 | no header unless `OTEL_EXPORTER_OTLP_ENDPOINT` set; then fresh valid traceparent; no spans | VERIFIED-IN-SOURCE; Cargo.lock has 0 opentelemetry packages |
| D-I9 | `ORG_CONSUMER_LEGACY_OFFSET_RESET = false` (workers.rs:277), `org_offset_reset()` :279-284, used :400 | `earliest` (legacy `latest`, org_consumer.py:127) | VERIFIED-IN-SOURCE |
| D-I10 | n/a | no webhook receiver; legacy also none | VERIFIED-IN-SOURCE both sides |

All four compile-time constants are `false` as the decision doc says; there is no environment switch.

### Build-readiness static findings
- `mod` declarations in lib.rs (25 modules incl. `legacy_exact`, `trace`, `structlog_layer`) resolve to files. `provider/mod.rs` has gmail, http, microsoft, oauth, slack.
- Cargo.toml dependencies are in the lock's package entry (incl. chrono 0.4.45, present), but the entry lists `base64 0.22.1` and `getrandom 0.3.4`, which have no package (F-X-01).
- `use crate::internal as internal_routes` pattern: app.rs references `internal_routes::internal_send` (app.rs:116); module `internal` exists (internal.rs) - confirm the alias exists in app.rs imports (not re-verified; compile needed).
- Dockerfile: cmake installed, `--locked`, copies legacy migrations to /migrations.

### Test & evidence status
| category | status |
|---|---|
| unit (src) | Written-never-run for post-freeze edits (about 40 unit tests across modules) |
| postgres/lifecycle/delivery/oauth_flow (tests/*.rs, 33 `#[ignore]`d) | Written; earlier execution DOC-ONLY (no artifact) |
| differential vs legacy | Executed OK 2026-11-20 (mock providers, 215 steps, 0 unexpected); stale vs current source |
| security/webhook | N/A (no webhooks) |
| real-provider (Google/Microsoft/Slack) | Missing |
| KMS/Vault | Written (mock) in shared crate; never run against Vault; not wired here |
| CI | no integrations job |

### Owner decisions touching this entry
D-I1..D-I10 all open (recommendations: accept Rust for I1-I5, I7, I8, I10; I6 depends on D-03; I9 owner choice). D-03 (production KEK backend) open. D-06 open. D-C1 chrono policy open (chrono used in finish.rs for the cookie expiry).

### Audit limitations
No build/run, no DB. Not re-verified: `internal_routes` alias and other cross-module imports; full pin/connection SQL equivalence for app-credentials routes (read selectively); real provider behaviour.

---

## 7 messaging-svc

### Classification: PARTIALLY_IMPLEMENTED

Decisive evidence. (1) Source-only: no compile/test/run artifact exists anywhere for this crate: `docs/migration/rust/evidence/` has only `doc-converter`, `integrations-svc`, `sticky-relay`, `phase0`; `grep -rli messaging` over it hits only doc-converter text; `R/tests/contract.rs` is 56 lines; there are 168 inline `#[test]`s, 0 PostgreSQL/Redis/Kafka/HTTP-integration tests (legacy: 887 `Test*` funcs, 102 `*_db_test.go`). Every module header says "written without a compiler; never compiled or executed". (2) Functional holes that remain even if it compiled: 4 legacy routes have no Rust route (call recording x3, signed `/recordings/{id}`); recurring meetings, EVERY series edit (incl. title-only) and the series top-up are permanently 501/skipped because `main.rs` never installs a `TimeZoneResolver` (only `UnconfiguredResolver` exists); `RECORDINGS_ENABLED=true` and `MEDIA_BACKEND=s3` are refused at boot (`R/src/config.rs:271-294`); fleet-wide `rl:*` limiter, `messaging_consumer_lag`, OTel tracing, read replica, `GetMail` cache are not ported; the outbox poller has no per-row rejection handling. (3) Classification is not FULLY_IMPLEMENTED_UNVALIDATED because of (2). It is not COMPILED_UNTESTED / TESTED_PARITY_PENDING because nothing was ever compiled (docs: `MIGRATION_STATUS.md (section "Merged record: Unvalidated source changes"):8` "lock has never been verified by Cargo"; `Cargo.lock` entry for messaging-svc is hand-written, `Cargo.lock:1736`).

Amount of the legacy surface that IS present is large: 137 of 141 legacy route entries mapped, all 13 internal routes, both Kafka consumers, the outbox poller, both call sweepers, LiveKit token+webhook+room-delete, all 4 CLIs, org purge (28+3 tables identical to legacy).

### Surface inventory

| Item | Legacy (Go) | Rust |
|---|---|---|
| LOC | 77,317 Go lines in 335 files (40,682 non-test; 176 test files, 887 Test funcs, 102 `*_db_test.go`) | 26,154 lines, 66 files (`wc` over `R/src`+`R/tests`) |
| Binaries | `cmd/server`, `cmd/gc-attachments`, `cmd/prune-event-tables`, `cmd/redrive-dead-letters`, `cmd/backfill-threads` (5) | `messaging-svc`, `gc-attachments`, `redrive-dead-letters`, `backfill-threads`, `prune-event-tables` (5; `R/Cargo.toml:18-34`; all 5 files exist) |
| HTTP route entries (method+path) | 141 (incl. healthz/readyz/metrics, 13 `/internal`, `/media/{id}`+`/preview`, `/recordings/{id}`, `/livekit/webhook`) | 137 (all except the 4 below) |
| Routes missing in Rust | | `GET /api/v1/calls/{id}/recording`, `POST /api/v1/calls/{id}/recording/start`, `POST /api/v1/calls/{id}/recording/stop`, `GET /recordings/{id}` (app.rs has no such route; confirmed by script diff) |
| Kafka consumers | `auth.events` group `messaging-svc`; `task.events.v1` group `messaging-svc-inbox-tasks` | same two (`consumer.rs:36`, `task_projector.rs:48`) |
| Kafka producer | outbox -> `messaging.events.v1` (kafka-go `Writer`, `Balancer: &kafka.Hash{}` = FNV-1a, `RequireAll`, `G/internal/kafka/outbox.go:103-115`) | outbox poller via `bliss_kafka::Producer` (explicit FNV-1a partition, acks=all, idempotent) |
| Workers | outbox poller, `RunCallSweeper` 30 s (incl. `TopUpDueSeries`), `RunRingSweeper` 2 s, backlog/lag gauges, pool gauges | outbox poller, both sweepers (`calls_sweeper.rs`; top-up gated on resolver), backlog gauges (no lag gauge) |
| Migrations | 49 `.sql` files (0001-0045, duplicate numbers 0014/0022/0029/0034) + `embed.go` | reuses legacy dir (`COPY services/messaging-svc/migrations /migrations`, `R/Dockerfile:12,36`); runner is the shared `bliss_db::migrate` with the same lock key and ledger |
| Workspace | n/a | member `messaging-svc` at `rust-services/Cargo.toml:35`; `Cargo.lock:1736` hand-written entry (deps listed match `R/Cargo.toml`) |
| Dockerfile / compose / CI | `G/Dockerfile` (alpine + wget healthcheck) | `R/Dockerfile` (debian-slim, no wget, `HEALTHCHECK ... messaging-svc healthcheck`), `R/deploy/docker-compose.rust.yml` (overlay: build+image only); CI `.github/workflows/rust-services.yml` runs workspace-wide clippy `-D warnings` and `cargo test --workspace` (no messaging-specific job, no DB services; never executed for this crate) |

### Parity table

| Area | Status | Reason (path:line) |
|---|---|---|
| API / routes | PARTIAL | 137/141 mapped; 4 recording routes absent (`R/src/app.rs`, no route; legacy `G/internal/api/api.go` recordings group, `/recordings/{id}` at ~line 296). Recurring meeting create + all series PATCH answer 501 (see F-MSG-01). `POST /inbox/items/MAIL/{id}/read` and conference calls: doc text in `messaging-svc-migration.md:1.1` still says 501 but source implements both (stale doc, F-MSG-17) |
| Business logic | NOT_VERIFIED | Large hand port; no executed test. Spot-checked parity (read-only): `callToken` (`G/internal/api/calls_token.go:90-175` vs `R/src/calls_api.rs:394-470`) MATCH incl. modes, 202 lobby, grant (publish+screenshare true, admin=host), 15 min TTL; idempotency gate set (12 routes) MATCH (`app.rs:103-122` vs `api.go:452-472`); internal-token check MATCH (`bliss_internal_auth::matches` == `internalauth.Matches`); signed media grant wire format MATCH (`R/src/media.rs:46-70` vs `G/internal/media/sign.go:72-76`) |
| Database / RLS | PARTIAL | Same schema/migrations. RLS: many Rust paths run under `begin_bypass()` = `begin_system(CrossOrgWorker)` (`R/src/store/mod.rs:122-127`, 70+ call sites); two-transaction deviation for calls (F-MSG-09). Migration runner semantics differ from Go (F-MSG-12). `require_forced_rls` startup check on 14 tables (`main.rs:34-49`) is Rust-only and stricter |
| Kafka | PARTIAL | Topics/groups/dedup/retry semantics ported; FNV partitioner MATCH (see claim table); per-row rejection/backoff NOT ported (F-MSG-04); lag gauge missing (F-MSG-08); no trace headers on produce/consume |
| Redis | PARTIAL | `mc:up:{org}:{user}` cache ported (`store/users.rs:33`); `mc:mail:*` read cache not read and NOT invalidated (F-MSG-14); `rl:*` token bucket not ported (F-MSG-05); cache uses first URL only (legacy: cluster client for comma-separated URLs, `ratelimit_shared.go:~110-130`) |
| Workers / jobs | PARTIAL | Sweepers faithful (5 rules + ring sweeper; `calls_sweeper.rs`); series top-up skipped (`calls_sweeper.rs:53`); recording start/stop in sweeper are no-ops; CLIs ported (4/4) |
| External integrations | PARTIAL | LiveKit token/webhook/DeleteRoom ported (`livekit.rs`); Egress recording absent; S3 blob backend absent; doc-converter client and map providers ported with buffering differences (F-MSG-03) |
| Observability / OTel | PARTIAL | HTTP RED metrics via `bliss_http_metrics::go`; `messaging_outbox_*`, `messaging_consumer_*`, `messaging_call_*` ported; `messaging_db_pool_*` renamed to `db_pool_*` so alerts at `infra/observability/prometheus/rules/saturation.yml:98,117` go blind (F-MSG-10); no OTel tracing (`main.rs` header); no `messaging_consumer_lag` |

### Findings

Severity | category | title | location | detail | consequence | evidence

- **F-MSG-01 | High | parity | Recurring meetings, series edit and top-up are hard 501 / skipped, with no way to enable**
  Rust: `R/src/store/mod.rs:102` (`Store::new` always installs `UnconfiguredResolver`), `R/src/main.rs:164-169` (only a warning; no `with_time_zones` call anywhere), `R/src/recurrence.rs:56-90` (trait + `UnconfiguredResolver`: `is_configured()==false`, every call `Err(Unavailable)`), `R/src/store/calls_meetings.rs:86-100` (`recurrence_failure` / `unavailable()` -> `StoreError::NotImplemented`), `R/src/apierror.rs:310-314` (-> HTTP `501 {"code":"not_implemented"}`).
  Exact handlers: `POST /api/v1/meetings` with a `recurrence` object -> `calls_api.rs:850-923` calls `Schedule::new(zones, ...)` (`:880`) -> 501; store `schedule_meeting` branch `(Some(input), Some(start))` `calls_meetings.rs:755` and `(Some(_), None)` `:780`. `PATCH /api/v1/meeting-series/{id}` -> `calls_api.rs:933-980` -> `Store::update_series` `calls_meetings.rs:576-596`: `Schedule::new` is called on EVERY edit (`:594`), so even a title-only or invitee-only patch returns 501 (body validation "nothing to change"/ids runs first and answers normally). Series top-up: `calls_sweeper.rs:53` skips `top_up_due_series` entirely; the store fn (`calls_meetings.rs:906`) would 501 anyway. NOT 501: `GET /meeting-series/{id}` (`calls_api.rs:914`) and `DELETE /meeting-series/{id}` (cancel, `:970`, no `Schedule::new`), and one-off `POST /meetings`.
  Legacy: `G/internal/api/meeting_series.go`, `G/internal/store/meeting_series*.go`, sweep step `G/internal/api/calls_sweepers.go:62` (`TopUpDueSeries`).
  Consequence: the DB is shared with Go. Every recurring series already created by the Go service stops being extended after its materialisation horizon once Rust replaces Go (silent: only a startup warning), cannot be renamed/re-invited/cancel-and-recreate-free edited, and new recurring creates fail with 501 (clients treat 501 as an error). Not a data-corruption risk (nothing created wrongly) but a user-visible functional regression. The register scopes D-T1 to task-svc and telemetry-svc only (`OWNER_DECISIONS_REGISTER.md:19`: "12 task-svc, 13 telemetry-svc"): messaging-svc is not listed as an affected service, and D-T1's option C (PostgreSQL `AT TIME ZONE`) resolves ambiguous times to the SECOND occurrence (`:52`) while the Rust recurrence engine assumes fold=0 first occurrence, so the task-svc decision cannot be adopted unchanged. Also the Rust engine's claim that Go `time.Date` gap/overlap behaviour equals fold=0 is explicitly unverified (`recurrence.rs:7-9`). | read source.

- **F-MSG-02 | High | parity/ops | Recordings and S3 media are boot-time refusals; recording routes absent; Egress/recording webhook branch absent**
  `R/src/config.rs:271-294`: `MEDIA_BACKEND=s3` returns `Err("... not implemented ...")` after validating the S3 vars; `RECORDINGS_ENABLED` true returns `Err` (config.rs:286-293). No route for `/calls/{id}/recording*` or `/recordings/{id}` (app.rs). `calls_api.rs:575-594` webhook handles only `participant_joined/left` and `room_finished`; egress events are dropped ("recordings are refused"). `R/src/media.rs:BlobStore` is filesystem only (`main.rs:121`). `ended_effects` (`calls_sweeper.rs:48`) does not stop recordings.
  Consequence: any deployment with `RECORDINGS_ENABLED=true` or `MEDIA_BACKEND=s3` crash-loops the Rust container at boot (documented fail-safe, not silent). In the production compose file no `MEDIA_BACKEND`/`RECORDINGS_ENABLED` appears in the messaging-svc block (`/home/blisswork/projects/Bliss-Work/Bliss-Work/docker-compose.prod.yml:~934-975`, env comes from `.env.prod` which was not read), so effective prod values are NOT VERIFIED. A call recorded by Go before cutover (rows in `call_recordings`, bytes under the media volume or S3) becomes undownloadable (`GET /recordings/{id}` gone). `docker-compose.recording.yml` overlay exists in the repo (opt-in). | read source.

- **F-MSG-03 | High | security/ops | Uploads and downloads are fully memory-buffered; per-request memory is a multiple of `MEDIA_MAX_BYTES` against a 384 MB container limit**
  Upload: `R/src/media_api.rs:93-110`: `read_capped(body, cap)` (`middleware.rs:386-388`: `axum::body::to_bytes(...).to_vec()` = two live copies at peak), then `parse_multipart` (`media.rs:496-535`) copies the part again (`body[data_start..data_end].to_vec()`) while the full body is still alive, then `blobs.write(&[u8])` (`media.rs:351-375`) hashes and writes. Peak about 2x (100 MiB + 64 KiB) per upload (cap = `MEDIA_MAX_BYTES` default 100 MiB, `config.rs` MediaConfig). Legacy streams with `MultipartReader` + `io.Copy(io.MultiWriter(tmp, sha), io.LimitReader)` (`G/internal/api/attachments.go:81-90`, `G/internal/blob/fs.go:175`). Download: `download_media` (`media_api.rs:298`) and `internal_mail_attachment` (`:342`) call `blobs.read()` = `tokio::fs::read` of the whole blob into RAM (up to 100 MiB) per request and slice for Range, where Go uses `http.ServeContent` on an open file (`G/internal/api/attachments_media.go:162-164`). Previews also buffer (`preview.rs:396`, doc at migration doc "Previews").
  Consequence: prod compose limits messaging-svc to 384M per replica (`docker-compose.prod.yml:~975` `memory: 384M`, replicas 2). One 100 MiB upload peaks near 200 MiB; two concurrent uploads from one authenticated user (user write limiter 120/min per pod, per-org 5 GiB/day check happens before the read and is TOCTOU) OOM-kills the replica; concurrent downloads of large files via signed links (per-IP 300/min) do the same. Authenticated-member (uploads) and link-holder (downloads) memory DoS that the Go design explicitly avoided. The doc acknowledges buffering (`messaging-svc-migration.md` s4 "Uploads are buffered in memory") but not the container limit. | read source + prod compose.

- **F-MSG-04 | High | parity/ops | Outbox poller has no per-row broker-rejection handling: one rejected row stalls the whole outbox**
  `R/src/outbox_poller.rs:134-246` + `bliss_kafka::Producer::publish` (`crates/bliss-kafka/src/producer.rs:143-166`) return only batch success/first error. On any error the poller rolls back the claim, records `publish_attempts+1` for ALL 500 rows (`:231-246`), and re-claims the same rows `ORDER BY created_at` next tick. Legacy classifies broker rejections per row (`G/internal/kafka/outbox.go:233-300` `isTopicRejection`, migrations 0042/0043 `next_attempt_at` backoff + `row_rejections`), so one poison row is deferred while the rest drain. Doc admits it (`outbox_poller.rs:20-23`, REQUESTS.md request 2). The `publish` loop also keeps sending after the first failure (`producer.rs:150-166`), so a retry after partial success re-sends already-acked records (duplicates; consumers dedup on eventId) AND can reorder a key (a later record for the same key can land before an earlier failed one is retried). Sends are awaited one at a time (`producer.send(...).await` per message): up to 500 sequential round trips inside one 10 s `PUBLISH_TIMEOUT`; `fetch_metadata` (blocking librdkafka call) runs on the async worker thread (`producer.rs:117-139`).
  Consequence: a single unpublishable event under the 1 MiB-16 KiB size gate (e.g. broker `UnknownTopicOrPartition`/authorization, or a record > broker `message.max.bytes` lower than the gate) wedges `messaging.events.v1` for the whole service: ws-gateway delivery, email relay, notification all starve; `messaging_outbox_oldest_pending_age_seconds` rises (gauge exists) but nothing self-heals. | read source.

- **F-MSG-05 | Medium | security | Fleet-wide `rl:*` rate limiter not ported; limits are per pod, with 2 prod replicas = 2x allowance**
  Legacy `G/internal/middleware/ratelimit_shared.go` (Redis Lua token bucket, key `rl:<bucket>`, Redis `TIME`, 100 ms timeout, fall-through to in-process bucket) wired in `G/cmd/server/main.go:140-163`. Rust: `R/src/middleware.rs:1-10` (per-pod only), `R/src/main.rs:127-130` logs a warning on every boot. Constants match (per-IP 300/min, user reads 600, writes 120, internal 6000, livekit 3000: `middleware.rs:178-184` vs `api.go:45,54`, `ratelimit.go:44-46`); client-IP rule (last-N-from-right XFF) ported (`middleware.rs:304-321`).
  Consequence: prod compose runs `replicas: 2` (`docker-compose.prod.yml:~973`), so every per-user/per-IP budget doubles and is non-deterministic across the LB; the per-user write cap (the only layer that can see the JWT; the WAF cannot) is the control for DM/mail/upload spam and enumeration of signed-link/IDs. Legacy would degrade to per-pod only if Redis were down; Rust has no shared mode at all. Rust also has no panic recoverer (`middleware.rs:6-8`); workspace profile has no `panic=abort` so a handler panic only kills that connection task, but background tasks (consumers, sweepers, outbox poller, gauges) that panic die silently and permanently (their `JoinHandle`s are only awaited at shutdown, `main.rs:236-245`) - NOT VERIFIED which paths can panic (unwrap/expect/indexing on external input not audited exhaustively). | read source.

- **F-MSG-06 | Medium | security (auth) | JWT verification is a different library with different semantics; equivalence unproven; additional rejections vs Go**
  Go: `jwx` `jwt.ParseString(raw, WithKeySet, WithValidate, WithIssuer, WithAcceptableSkew(30s), WithRequiredClaim("exp"))` + explicit `exp==0` reject (`services/shared/jwtauth/jwtauth.go:76-92`). Rust: `bliss-auth` implements PyJWT 2.13 semantics (`crates/bliss-auth/src/jwt.rs`): requires `sub`,`exp`,`iat` (Go does not require `iat`), rejects any truthy `aud` (`jwt.rs:~165` "Invalid audience"; Go has no audience check), `iss` must be present and equal, `sub`/`jti` must be strings, alg must be exactly `EdDSA`, no `kid` -> resolves only if exactly one active key (`jwks.rs:196-208`), JWKS entries without a `kid` are skipped (`jwks.rs:267-273`). Go jwx `WithKeySet` default key-selection behaviour for kid-less tokens could NOT be verified (module source not available on the host); `auth.rs:1-25` itself lists "kid-less tokens, algorithm set, exp:0, 30 s skew" as unproven. The messaging shim (`R/src/auth.rs:70-135`) collapses every failure to `401 {"error":"invalid token"}`, uses case-sensitive `Bearer ` prefix, keeps the `authdiag` log lines, builds the authz guard with service label `go-http` and `AUTHZ_REDIS_URL`->`REDIS_URL` fallback (`app.rs:92-100`).
  Consequence: tokens minted by auth-svc that carry `iat` and no `aud` verify the same; any token variant outside that (no `iat`, with `aud`) is accepted by Go but rejected by Rust (fail-closed direction, i.e. possible spurious 401s, which is exactly the BW2-03 symptom under investigation). Not a bypass. Status: BW2-03 OPEN. | read source; Go behaviour NOT VERIFIED.

- **F-MSG-07 | Medium | data/security (crypto) | Mixed Go+Rust fleet: DEK advisory-lock hash differs and first-key creation is in the caller's transaction**
  Go: `G/internal/crypto/crypto.go:638,719` `pg_advisory_xact_lock(hashtextextended($1, 0))` on `"org_dek_rotate:"+org` (line 499), first-key creation on its own connection (`commitKey`). Rust: `crates/bliss-crypto/src/pg.rs:74-79` `pg_advisory_xact_lock(hashtext($1))` (32-bit hash, a different lock key and a different keyspace than `hashtextextended(...,0)`), first key created inside the caller's tx, cached only on commit (`crypto_boundary.rs:17-21`). The shared crate comment `pg.rs:6-8` claims "Go ... has its own database, so the two never meet" - wrong for messaging, which shares `messagingdb` between replicas during any rolling cutover/rollback. Envelope itself matches: `0x01 || key_version(u16 BE) || nonce(12) || AES-256-GCM`, AAD = org id UTF-8 (`G/internal/crypto/crypto.go:10-16,356-373,399` vs `crates/bliss-crypto/src/envelope.rs:7,64,115`). AAD identity depends on both sides rendering the org id as the same string (Rust normalises to lowercase canonical UUID text; Go uses whatever string the claim/DB supplies - lowercase in practice).
  Consequence: during a mixed fleet, a Go replica and a Rust replica do not serialise first-DEK creation or rotation; first-key race is benign (both insert version 1 `ON CONFLICT DO NOTHING` then re-read the canonical row), but concurrent rotations can collide on the plain `INSERT` (unique violation -> one rotate request errors; no corruption). Interop corpus not run (`evidence/crypto-interop.txt` is under `phase0`, for bliss-crypto against Python/Go vectors in general; not re-run against this service). Also Rust decrypts inside open read transactions (doc "decrypt inside the read transaction"): a slow Vault Transit unwrap holds a pool connection (pool exhaustion amplification, NOT VERIFIED). | read source.

- **F-MSG-08 | Medium | ops | `messaging_consumer_lag` gauge absent; auth/task consumers sit behind `StuckTracker` only**
  Legacy `G/cmd/server/main.go:392-401` registers `messaging_consumer_lag{consumer="task_projector"}` via kafka-go reader stats. Rust: only a doc note (`R/src/task_projector.rs:19`), no metric. No alert rule in `infra/` references `messaging_consumer_lag` (grep over `infra`, `docs/operations`: none), so no existing alert breaks, but the lag SLI is lost.

- **F-MSG-09 | Medium | security/data | Two-transaction RLS-bypass deviation for calls; `begin_bypass` is one blanket system scope**
  Go widens one tx with `beginBypassGUC/restoreBypassGUC` in `rostersTx` (`G/internal/store/calls.go:1302-1330`), `endCallTx`, `clearLobbyTx` (`calls_lobby.go:89-116`). Rust (`R/src/store/calls.rs:1-14`, `calls_write.rs:280-300,609-613,748-800`): roster reads, end-call, clear-lobby, recipient lookups (`call_recipients`, `call_starter_ids`, `call_for_notify`) each open a SEPARATE `begin_bypass()` (`SystemPurpose::CrossOrgWorker`) transaction after the caller-scoped one has committed. Security: the second transaction has no RLS and runs keyed only on a call id; authorization is whatever the first tx decided, with a TOCTOU window (membership revoked between the two transactions is not re-checked). Meeting series ops run entirely under the system scope with hand-written `org_id`/`created_by` checks instead of RLS (`calls_meetings.rs:576-588,698,807,865,892`; Go also uses `withBypass` for series ops `meeting_series_ops.go:153,195`, but only partly whole-tx). Consistency: Rust DTOs returned from writes are read after commit; a crash/error between the two transactions leaves e.g. an ended call with participants/shares not closed or a LIVE call that only the hostless (grace) / abandoned (12 h, only if nobody ever joined) sweepers handle; rosters and call rows are two snapshots. Every `begin_bypass` use also carries the same purpose label (`CrossOrgWorker`) for both background workers and HTTP request paths, so audit/telemetry cannot tell them apart. Open owner question Q-RLS-WIDEN (`OWNER_DECISIONS_REGISTER.md:72`). | read source.

- **F-MSG-10 | Medium | ops | Prometheus alerts on `messaging_db_pool_*` will never fire after cutover**
  Rules `infra/observability/prometheus/rules/saturation.yml:98` (`messaging_db_pool_acquired_conns / messaging_db_pool_max_conns > 0.9`) and `:117` (`increase(messaging_db_pool_canceled_acquires_total[5m]) > 0`). Rust exports `db_pool_*` via `bliss_db::spawn_pool_gauges` (`main.rs:109`, comment `metrics.rs:8-9`); no `messaging_db_pool_*` series exist -> `absent` series, alert silently inert. | read source.

- **F-MSG-11 | Medium | ops | Rust image is not compatible with the production compose healthcheck (wget missing)**
  Prod compose overrides the healthcheck with `wget -q -O /dev/null http://localhost:8004/readyz` (`docker-compose.prod.yml:~960-964`); `R/Dockerfile:24-29` is `debian:trixie-slim` + `ca-certificates libsasl2-2` only (no wget/curl), so the compose-level healthcheck fails -> container `unhealthy`, `depends_on: service_healthy` consumers and the deploy health gate never pass. The Dockerfile's own `HEALTHCHECK ... messaging-svc healthcheck` is superseded by the compose `healthcheck:` block. The overlay `R/deploy/docker-compose.rust.yml` changes only `build`/`image`. | read source.

- **F-MSG-12 | Medium | data/ops | Migration runner semantics differ from Go (changed file re-runs instead of refusing)**
  Go refuses to start when an applied migration's checksum changed (`G/internal/store/store.go:26-35`, "add a new numbered migration"). Rust (`crates/bliss-db/src/migrate.rs:155-172`) logs a warning and re-executes the changed file against the live database. Checksum basis also differs (Go sha256 of raw bytes `store.go:313`; Rust sha256 of text with universal-newline normalisation, `migrate.rs:12`): for these files identical, because no `\r` and no BOM exist in `G/migrations/*.sql` (checked with grep). Lock key `taskboard:migrations` and `hashtext($1)::bigint` MATCH (`store.go:255` vs `migrate.rs:69`). Consequence: an accidental edit of an applied migration is silently re-applied by Rust; Go would have halted. Also Go's `migrations/embed.go` embeds the files into the binary while Rust reads `/migrations` from the image dir (`MIGRATIONS_DIR`, default `/migrations`, `config.rs`): image/dir drift is possible. | read source.

- **F-MSG-13 | Low | security | Reduced MIME signature table; HTML/XML/SVG content is stored as `text/plain` instead of a downloadable type**
  `R/src/media.rs:152-192` `detect_content_type` knows only png/jpeg/gif/bmp/pdf/ogg/webm/mp3(heuristic)/wav/zip/gzip/rar/7z + a control-byte text test; Go uses full `http.DetectContentType` (HTML, XML, PS, fonts, WOFF, etc.; `G/internal/media/mime.go:56-62`). The inline allow-list is identical (`is_inline_type` `media.rs:110-128` vs `mime.go:34-49`), `ServeAs` / `nosniff` / `Content-Security-Policy: default-src 'none'; sandbox` MATCH (`media_api.rs:306-322`). Net: an HTML or SVG upload is classified `text/plain` (inline-allowed) in Rust where Go stores `text/html`/`text/xml` (served as `application/octet-stream` attachment). With `nosniff` + CSP sandbox it renders as text, so no XSS path was found; it is a behaviour/hardening difference only (and an audio/mp3 heuristic `media.rs:~177` can misclassify `0xFF 0xE?` binary data as `audio/mpeg`, harmless: still inline-safe type). Multipart parser (`media.rs:496-535`) is hand-written: boundary matched case-sensitively (`boundary=`), `name=` lookup can match inside `filename="..."` (`media.rs` `attribute`), headers decoded lossy - confusion only harms the requester. | read source.

- **F-MSG-14 | Low | data | `mc:mail:{org}:{mail}:{reader}` cache not invalidated by Rust writes (mixed fleet staleness)**
  Go `GetMail` caches SENT/RECEIVED reads for `MailTTL = 5m` (`G/internal/readcache/readcache.go:264`; doc says 10 min, wrong) and `Del`s the key only in `MarkMailRead` (`mail_read.go:345`). Rust never reads or deletes `mc:mail:*` (`mail_ops.rs:12`). While both implementations run, a read-state/folder change made on a Rust pod stays invisible to Go pods for up to 5 min. | read source.

- **F-MSG-15 | Low | parity/ops | Consumer in-place retry vs librdkafka `max.poll.interval.ms`**
  Both consumers retry a failing event in place without calling `recv()` (`R/src/consumer.rs:251-287` `process`, `task_projector.rs`), exactly like Go, but kafka-go heartbeats independently of fetches while librdkafka's high-level consumer (`crates/bliss-kafka/src/consumer.rs:60-71`, defaults not overridden: `max.poll.interval.ms` = 300000) can leave the group if the application does not poll for >5 min (an unbounded-retry outage, or a very large `org.deleted` purge). Consequence would be a rebalance and redelivery (dedup / idempotent purge make it safe). NOT VERIFIED (needs a broker run). Commits are `CommitMode::Async`; shutdown can drop the last commit -> redelivery only.

- **F-MSG-16 | Low | parity | Other silent behaviour differences recorded in the doc but worth the owner's eye**
  `GET /inbox` bad cursor -> 500 (Go: not mapped to 400) (doc s4); calendar-impossible dates -> 500 where Go 400 (`/internal/calls/stints`); `GET /channels/open` primary only; read replica ignored (`main.rs:94-100`); statement timeout 30 s default (Go none) can abort long reads/batched purges; UUIDs normalised to lowercase in events/DB (event consumers comparing case-sensitively could see a different spelling for ids that Go echoed verbatim); no `Last-Modified`/`If-Modified-Since` on media; maps `lat/lng` parser differences; call chat/notes timestamp precision. `org_purge` and `consumer_dead_letters`/`idempotency_keys`/`outbox` are not org-purged in either implementation (legacy parity, legacy weakness: `consumer_dead_letters.payload_enc` is org-DEK ciphertext so crypto-shred covers it; `outbox`/`idempotency_keys` have no org_id).

- **F-MSG-17 | Info | docs | Documentation contradicts source in several places**
  `messaging-svc-migration.md` s1.1 says `POST /calls/direct` with `peerIds` answers 501 and s7 says the crate is not in the workspace; source implements conference calls (`calls_api.rs:688 start_conference_call`, reached from `start_direct_call` `:143`) and `Cargo.toml:35` has the member. Module docs stale: `app.rs:12-14` ("every call/meeting/series route NOT mounted", yet they are mounted `app.rs:158-195`; "the other gated routes are not ported yet", yet all 12 gated routes are `app.rs:103-122`), `main.rs:7-9` ("LiveKit, previews, maps, call sweepers not ported", yet wired `main.rs:150-181,193-196`), `consumer.rs:15-16` ("task projector NOT ported", exists), `task_projector.rs:19` ("`cmd/redrive-dead-letters` not ported", exists). Matrix text "`mc:up` name cache only" omits the `mc:mail` gap. Treat docs as unreliable for status; source is authoritative.

- **F-MSG-18 | Info | security | SSRF**: no SSRF surface found. Map/geocode providers are fixed HTTPS hosts (`maps.geoapify.com`, `api.geoapify.com`, `api.maptiler.com`; `R/src/maps.rs:194-199,316-319,422`); user input is only numeric lat/lng (parsed to finite `f64` within range) or an IP validated with global-unicast/private/loopback/link-local checks (`maps.rs:391-398`, Go `geocode.go:134`). There is NO link-preview / URL-unfurl feature in either implementation (grep for `og:`/unfurl/linkPreview: none). Response bodies are size-limited (64 KiB / 2 MiB). `reqwest` follows redirects by default and Go's `http.Client` does too (provider-controlled only). The doc-converter URL is operator config (`CONVERTER_URL`). Maps API key is in the query string (provider contract) and stripped from logged errors (`without_url`).

### Security & tenant isolation notes

- Auth: JWT verification and authz-version guard (`R/src/auth.rs`, `app.rs:92-100`): see F-MSG-06. Every `/api/v1` route is behind per-IP limiter -> verifier -> per-user limiter (`app.rs:228-232`); unauthenticated surfaces are `/healthz`, `/readyz`, `/metrics`, `/internal/*` (token in handler), signed `/media/*`, `/livekit/webhook` - same set as Go. `/metrics` is unauthenticated in both.
- Internal routes: all 13 present; constant-time, fail-closed token (`http.rs:19-26`, `bliss-internal-auth/src/lib.rs`). Body is read (<=1 MiB) before the token is checked in some handlers (same shape as Go: cap applies first).
- Signed media: HMAC link verified before parse, `kind` must be attachment, org-suspension re-checked via the shared guard (`media_api.rs:288`), scope membership re-checked as the granted user on every hit; MATCH Go. Recording grants (`kind=r`) are refused by `download_media` (no recording route exists).
- LiveKit webhook (`livekit.rs:225-290`): HS256 only, `iss` = API key, 120 s skew on exp/nbf/iat, body-SHA-256 claim compared constant-time against any of the four base64 spellings, 401 `forbidden` when LiveKit unconfigured (Go: same, `recordings.go:183-201`). No replay protection (no `jti` store) in either; webhook handlers are idempotent state moves. Differences: Rust does not require `exp`/`nbf` presence (`number("exp").is_some_and`), jwx may; low impact since the body hash binds the payload.
- Tenant isolation: tables protected by RLS; startup `require_forced_rls` for 14 tables; request paths use `begin_org`/`begin_caller`; system-scope paths enumerated in F-MSG-09. Org purge `org.deleted`: table list verified identical to legacy (below).
- DEK handling: dev KEK defaults refused in production (`config.rs`), superuser role `taskboard` refused (`config.rs`), `bliss-db` `PrivilegedRolePolicy::Refuse` in non-development (`main.rs:79-83`) - whether the production role `messaging_user` has `BYPASSRLS` (error text in config says "bypasses Row-Level Security") is NOT VERIFIED; if it does, Rust refuses to boot (`crates/bliss-db/src/pool.rs:86-89`). Owner question Q-BILLING-ROLE covers this class.
- Rate limiting: F-MSG-05. Uploads: per-org daily cap check is not atomic (also legacy). Memory DoS: F-MSG-03.

### Build-readiness static findings

- All `pub mod` in `R/src/lib.rs:7-33` and `R/src/store/mod.rs:11-37` have files; the 4 extra bin targets (`R/Cargo.toml:18-34`) have files; `main.rs` is the `messaging-svc` bin and `lib.rs` crate name `messaging_svc` matches `use messaging_svc::...`.
- Workspace: member present (`rust-services/Cargo.toml:35`); `Cargo.lock:1736` has a `messaging-svc` package whose dependency list equals `R/Cargo.toml` (axum, bliss-{auth,authz,config,crypto,db,http-metrics,internal-auth,kafka,observability,redis}, hmac, metrics, metrics-exporter-prometheus, reqwest, serde, serde_json, sha1, sha2, sqlx, thiserror 2.0.21, tokio, tracing, tracing-subscriber, uuid). The lock entry is hand-written, never verified by Cargo (`MIGRATION_STATUS.md (section "Merged record: Unvalidated source changes"):8`); the Dockerfile builds with `--locked` so any mismatch fails the build.
- Imports vs declared deps: only declared crates are used (`use` scan: axum, serde, serde_json, sqlx, tokio, uuid, sha2, sha1, hmac, bliss_*, metrics_exporter_prometheus); `time::`/`http::` hits are `crate::http`, `std::time`, `tokio::time`, `bliss_observability::time`. `R/Cargo.toml` `[lints] workspace = true` -> clippy `todo`/`unimplemented` deny (`rust-services/Cargo.toml:90-92`); CI uses `-D warnings` so any warning fails.
- Symbol existence spot check (not exhaustive): `Db::require_forced_rls`, `spawn_pool_gauges`, `migrate::run_with_lock_key`, `begin_system`, `PrivilegedRolePolicy`, `StuckTracker::{on_batch_fetched,on_commit,on_shutdown}`, `AuthzGuard::build`, `org_suspended`, `Redis::open`, `RedisConfig`, `Env::{from_process,from_pairs}`, `UtcTime::{rfc3339_millis,rfc3339_nano}`, `CryptoError::is_unavailable`, `Authenticator::verify_bearer`, `bliss_http_metrics::go::{builder,instrument}` all exist in the shared crates. Cargo features: `sqlx` features are `runtime-tokio, tls-rustls-ring-native-roots, postgres, uuid` only (no `json`/`chrono`); the Rust code does not use `sqlx::types::Json`/chrono (grep: none), consistent. `reqwest` has `json` + rustls but not `stream`; code uses `response.chunk()` (`maps.rs:162`, `preview.rs:163`) which is available without `stream`. These are not compile proofs.
- Dockerfile: builds with `--locked -p messaging-svc`, copies migrations to `/migrations`, `useradd --uid 10001` same uid as Go image, `VOLUME /var/lib/blisswork/media`; `Dockerfile.dockerignore` excludes `**/tests`, which is fine for `cargo build`. Healthcheck problem: F-MSG-11. NOT VERIFIED - REQUIRES ISOLATED VALIDATION: that the crate compiles (edition 2024 / rust-version "1.100" in workspace manifest), clippy `-D warnings`, `rdkafka cmake-build`.

### Test & evidence status

| Category | Status |
|---|---|
| unit | Written-never-run: 168 inline `#[test]`/`#[tokio::test]` across 45 files (e.g. `media.rs`, `livekit.rs`, `recurrence.rs`, `events.rs`, `purge.rs`, `consumer.rs`, `config.rs`) + `tests/contract.rs` (3 tests). Zero execution logs. |
| integration / db / rls | Missing: no PostgreSQL-backed tests (doc `messaging-svc-migration.md` s7: "No PostgreSQL-backed (`#[ignore]`) tests were written"); legacy has 102 `*_db_test.go` incl. RLS (`calls_rls_test.go`), concurrency (`rotate_dek_concurrency_db_test.go`), outbox, consumer, idempotency |
| redis | Missing (no Rust redis test for the name cache; `evidence/redis-live-tests.txt` in `phase0` covers shared `bliss-redis`, not this service) |
| kafka | Missing for this service (`evidence/phase0/kafka-broker-tests.txt` is about the shared crate; evidence dated before the 2026-11-23 messaging sources and not for this crate) |
| http | Written-never-run: unit-level handler helpers only; no router-level test |
| ws | n/a |
| security | Missing (no JWT/internal-token/webhook test beyond `livekit.rs` and `auth.rs` unit tests) |
| differential | Missing: legacy-vs-Rust differential for messaging never run (`MIGRATION_STATUS.md (section "Merged record: Remaining implementation gaps"):11`, matrix row 7); `.parity-out` does not exist |
| failure / concurrency | Missing (no outbox-failure, consumer-retry, DEK-race, sweeper-concurrency test) |
| docker | Written-never-built (`R/Dockerfile` header: "written without a build; never built") |
| CI | Configured workspace-wide (`.github/workflows/rust-services.yml`: clippy `-D warnings`, `cargo test --workspace`); no run record for this crate |
| Evidence/source revision | None. Every messaging source file mtime is 2026-11-23 08:31-09:33Z; `Cargo.lock` 09:33:22Z. The newest evidence directories (`doc-converter`, `integrations-svc`, `sticky-relay`, `phase0`) do not cover messaging-svc source and, by mtime ordering, predate or ignore it. Nothing transfers. |

### Claim verification

| Claim | Verdict | Evidence |
|---|---|---|
| recurring meetings / series edit / top-up 501 behind `TimeZoneResolver` | VERIFIED-IN-SOURCE (stronger than doc: unconditional because no resolver impl or wiring exists; title-only PATCH also 501) | `store/mod.rs:102`, `main.rs:164`, `recurrence.rs:56-90`, `calls_meetings.rs:86-100,594,755,780,906`, `calls_api.rs:880,933+`, `calls_sweeper.rs:53`, `apierror.rs:310`; GET and DELETE of a series are not 501 |
| recordings: `RECORDINGS_ENABLED` fails boot | VERIFIED-IN-SOURCE | `config.rs:286-293` (also 3 routes + signed download absent, F-MSG-02) |
| `MEDIA_BACKEND=s3` no crates | VERIFIED-IN-SOURCE (config validates S3 vars then refuses; no S3 client; `BlobStore` fs only) | `config.rs:271-285`, `main.rs:121`, `REQUESTS.md` NEW-CRATES-NEEDED |
| LiveKit token | VERIFIED-IN-SOURCE (parity with Go incl. grant shape and 202 lobby) | `livekit.rs:136-165`, `calls_api.rs:394-470` vs `G/internal/livekit/token.go:165-200`, `G/internal/api/calls_token.go` |
| LiveKit webhook | VERIFIED-IN-SOURCE (participant_joined/left, room_finished; egress events dropped) | `livekit.rs:225-290`, `calls_api.rs:520-595` vs `G/internal/api/recordings.go:150-227` |
| calls sweepers | VERIFIED-IN-SOURCE (30 s: top-up[gated], due, overdue, hostless, abandoned, empty-conference; 2 s ring sweeper; every replica, SKIP LOCKED) | `calls_sweeper.rs:36-215` vs `G/internal/api/calls_sweepers.go`; recording start/stop inside sweeps are no-ops |
| channels/DMs/threads/inbox/mail/attachments route parity | VERIFIED-IN-SOURCE for route presence: 137/141 legacy entries have a Rust route, zero extras, all with the same HTTP methods; the 4 gaps are the recording routes. Handler behaviour parity NOT VERIFIED (no differential) | script diff of `legacy_routes.txt` vs `app.rs`; group counts legacy: channels 28, calls 26, internal 13, conversations 13, messages 9, mail 9, channel-messages 8, threads 5, inbox 5, tasks 3, meeting-series 3, maps 3, attachments 3, users 2, media 2, others singletons |
| internal routes | VERIFIED-IN-SOURCE (13 legacy = 13 Rust: delivered, hydrate, channels/{id}/members GET+POST, channels POST, calls/blocked, calls/stints, mail/inbound, mail/{id}/attachments/{id}, mail/{id}/external-ref, hide-for-owner, read-for-owner, keys/rotate/{orgId}) | `app.rs:239-256` vs `api.go:232-285` |
| Kafka consumers auth.events, task.events.v1 | VERIFIED-IN-SOURCE (groups, earliest, in-place unbounded retry 1-30 s, permanent-error skip, 8-attempt park for task events, `consumed_events` dedup) | `consumer.rs`, `task_projector.rs` vs `G/internal/kafka/consumer.go`, `task_projection.go:111` (`taskProjectorMaxAttempts = 8`) |
| outbox FNV expected for Go producer | VERIFIED: legacy producer config is kafka-go `Hash{}` (no hasher -> FNV-1a 32) `G/internal/kafka/outbox.go:107`, kafka-go v0.4.48 (`G/go.mod:15`); Rust partitions explicitly with FNV-1a 32 + signed-int32 modulo + negate (`crates/bliss-kafka/src/partitioner.rs:1-30`, default `Partitioner::KafkaGoHash`, `producer.rs:57`; messaging poller does not override). Per-key partition mapping matches when the topic's partitions are contiguous 0..n. Note `RequireAll` -> `acks=all` + idempotence (superset) | see F-MSG-04 for the other outbox gaps |
| fleet-wide `rl:*` limiter NOT ported | VERIFIED-IN-SOURCE | `middleware.rs:6-8`, `main.rs:127-130`, F-MSG-05 |
| `messaging_consumer_lag` gauge | VERIFIED-IN-SOURCE (absent; legacy `main.go:392-401`) | no definition in `R/src` (grep) |
| org.deleted purge of 28 tables | VERIFIED-IN-SOURCE: Rust `ORG_PURGE_TABLES` (28) equals Go `orgPurgeTables` (28) element for element and in order (`R/src/store/purge.rs:20-49` vs `G/internal/store/org_purge.go:18-84`), plus the same 3 pre-loop tables (`message_delivery`, `call_participant_stints`, `call_participants`) with identical WHERE clauses, 2000-row ctid batches, `org_keys` last, DEK-cache drop, blob dir removal, same retry-vs-skip classification. Not purged in either: `task_discussions` (cascades via FKs), `consumer_dead_letters`, `consumed_events*`, `outbox`, `idempotency_keys` | |
| RLS bypass two-transaction deviation | VERIFIED-IN-SOURCE (documented and real; see F-MSG-09) | `calls.rs:1-14`, `calls_write.rs:280-300,609-613` |
| BW2-03 auth/crypto: kid-less tokens | NOT VERIFIED (Rust rule known: kid-less resolves only with exactly one active JWKS key; Go jwx default unknown) | `jwks.rs:196-208`, F-MSG-06 |
| hashtext vs hashtextextended | VERIFIED-IN-SOURCE (Go `hashtextextended($1,0)` crypto.go:638,719 and attachments.go:103; Rust bliss-crypto `hashtext($1)` pg.rs:76; Rust messaging attachments use `hashtextextended`, matching Go: `store/attachments.rs:179,436`) | F-MSG-07 |
| ciphertext envelope AAD compatibility with Go | VERIFIED-IN-SOURCE for format (AAD = org id UTF-8, `0x01|ver u16 BE|nonce12|ct+tag`); cross-implementation decrypt NOT VERIFIED (no corpus run for this service) | `envelope.rs:64,115` vs `crypto.go:360,399` |
| in-memory buffered uploads (DoS/limits) | VERIFIED-IN-SOURCE | F-MSG-03 |
| reduced MIME signature table | VERIFIED-IN-SOURCE | `media.rs:152` `detect_content_type` "A reduced http.DetectContentType", F-MSG-13 |
| SSRF in maps proxy/link previews | CONTRADICTED / NOT-FOUND: no user-controlled destination and no link-preview feature in either implementation | F-MSG-18 |

### Owner decisions touching this entry

| Decision | Implemented now | Missing / impact |
|---|---|---|
| BW2-03 (auth/crypto, OPEN) | Verifier and ciphertext envelope ported as-is behind `auth.rs` / `crypto_boundary.rs`; temporary `authdiag` logging kept | 401 root cause unproven, jwx-vs-PyJWT equivalence unproven, no Go<->Rust<->Python corpus run for this service, mixed-fleet lock-key divergence; blocks promoting messaging auth/cutover |
| D-T1 / D-C1 (time zones, chrono) | Recurrence engine written against a trait; no implementation or wiring | recurring meetings/series edit/top-up dead (F-MSG-01). The register's D-T1 row does not list messaging-svc as affected and option C semantics conflict with fold=0 first-occurrence |
| Q-RLS-WIDEN | Two-transaction workaround | consistency/security residue (F-MSG-09); needs `bliss-db` scoped widening or acceptance |
| Q-S3 (S3 + LiveKit-egress clients) | Refused at boot | S3 media and all recordings unavailable on Rust (F-MSG-02) |
| Q-BACKFILL | `backfill-threads` port is encryption-aware | owner to decide retirement; tool differs from Go by design (reads `MESSAGING_DATABASE_URL`) |
| Q-BILLING-ROLE class (privileged-role refusal) | `Refuse` outside development | production `messaging_user` BYPASSRLS status unverified; boot could refuse |
| D-06 (rate limits) | not applicable (token bucket, not slowapi) | shared Redis limiter request (`bliss-redis` EVAL) is still open (REQUESTS.md request 1) |

### Audit limitations

- Static only: nothing compiled or run; Go `jwx` and kafka-go module sources are not on the host, so jwx kid-less key-selection and kafka-go `Hash` internals are taken from repo comments/docs plus well-known behaviour (the Rust partitioner's own comment cites the same algorithm; the Go code only shows `&kafka.Hash{}`).
- `.env*` and `keys/` not read: production values of `MEDIA_BACKEND`, `RECORDINGS_ENABLED`, `LIVEKIT_*`, `REDIS_URL`, `MESSAGING_DATABASE_REPLICA_URL`, `TB_ENV` are unknown.
- Handler-by-handler behavioural parity of the ~2,000-line `api.rs` and the store modules was not diffed exhaustively; route/method presence, the idempotency set, internal routes, calls token/webhook/sweepers, consumers, outbox, purge, media signing, maps/SSRF, config refusals and crypto envelope were verified by reading both sides. Panic-prone unwrap/indexing on external input was not exhaustively audited.
- Evidence timing comparison is by file mtime only (all messaging sources 2026-11-23 08:31-09:33Z).

---

## 8 notification-svc
### Classification: FULLY_IMPLEMENTED_UNVALIDATED
All 11 legacy routes, the 4-topic batched consumer with DLQ/savepoint isolation, the outbox publisher, `org.deleted` purge, FCM push (HTTP v1, RS256 via `ring`), device registration, and the `prune-event-tables` job exist in source and mirror the Go code. Known gaps are explicit and small (OTel, panic recoverer, `ReadHeaderTimeout`). Never compiled (`ring` RSA key API and hand-written lock entry unverified), no tests executed, no differential run.

### Surface inventory
| Item | Legacy (Go) | Rust |
|---|---|---|
| Routes | 11: `/metrics /healthz /readyz`; `/api/v1/notifications` (GET), `/unread-count` (GET), `/read-all`, `/read-by-tasks`, `/read-by-target`, `/{id}/read` (POST), `/api/v1/devices` (POST, DELETE) (`httpapi.go:72-92`) | 11, identical (`api.rs:802-813`), fixed port 8003 |
| Consumers | 1 group `notification-svc` over `task.events.v1, auth.events, messaging.events.v1, billing.events.v1`, `StartOffset: LastOffset`, batch 200 / 25 ms (`consumer.go:81-133`) | 1 (`consumer.rs:48-49`, `with_offset_reset(.., "latest")` at `consumer.rs:802`) |
| Producers | outbox -> `notification.events.v1` keyed (kafka.Hash, `outbox.go:56-66`); DLQ writer `notification.events.v1.dlq` (kafka.Hash, `consumer.go:109-117`) | shared `OutboxWorker` with default `KafkaGoHash` (`main.rs:159-160`), DLQ `Producer::new` default `KafkaGoHash` |
| Workers/CLIs | outbox publisher, push dispatcher (4 workers / 2048 queue), consumer, `cmd/prune-event-tables` | same (`push.rs:46-47`, `prune.rs`, binary also installed as `/app/prune-event-tables`, Dockerfile) |
| Migrations | 7 (`internal/db/migrations/001..007`) | reuses the 7 (Dockerfile COPY), key `taskboard:migrations` |
| LOC | 9,214 go (incl. ~87 test funcs) | 5,212 rs incl. tests |
| Workspace / Dockerfile / CI | n/a | member yes; Dockerfile yes; no CI job beyond workspace |

### Parity table
| Area | Verdict | Reason |
|---|---|---|
| API/routes | MATCH (source) | 11 routes, Go error envelope, HTML-escaped JSON + trailing newline (`gojson.rs`), CORS regexes ported (`api.rs:287-340` vs `httpapi.go:98-125`) |
| business logic | MATCH (source) / NOT_VERIFIED | per-kind projection, text templates, dedup UUIDv5 (see claim), billing notices, org-delete notices |
| database/RLS | PARTIAL, by design | no RLS (D-02b). HTTP uses `Access::User` (sets `app.org_id`+`app.user_id`, read by nothing); consumer/purge/outbox/push use system scope (`access.rs`) |
| Kafka | PARTIAL | batching/DLQ/savepoint isolation ported (`consumer.rs:686-760`). Recovery model differs: legacy calls `c.stop()` and restarts the process on any abandoned batch (`consumer.go:218-221,229-233`); Rust seeks back in-process (`consumer.rs:828-834,862-898`) |
| Redis | MATCH | authz guard only, `go-http` label and `allow_admins` (`main.rs:140-146`) |
| workers/jobs | MATCH (source) | push dispatcher retry-once-after-1 s, unregistered-token delete (`push.rs:~430-625` vs `dispatcher.go:77-122`); prune retention 7 d outbox published / 30 d consumed_events |
| external integrations | MATCH (source) | FCM v1 + OAuth JWT bearer (`push.rs:297-418` vs `fcm.go`), auth-svc org-admins lookup (`orgadmins.rs`) |
| observability/OTel | GAP | OTel server spans + Kafka W3C propagation not ported; panic recoverer not ported; 10 s `ReadHeaderTimeout` not ported (`api.rs:28-30`, doc `notification-svc-migration.md:101-102`); `authdiag` log lines intentionally dropped |

### Findings
F-notif-01 | Medium | security (D-02b) | Cross-org recipient visibility and global device-token reassignment preserved | `repo.rs` `LIST_SQL` (`WHERE recipient_id = $1`, no org predicate), `access.rs:1-14`; legacy `httpapi.go:187,385,451,518,612-624`; `push/store.go:46-60` `ON CONFLICT (token) DO UPDATE SET org_id, user_id, ...` | A user keeps seeing/marking notifications from every org they ever received (intended per the doc). `POST /devices` with an existing token silently moves that row (and its pushes) to the caller, including across orgs and users; protection is only that FCM tokens are secret. There is no RLS on `notifications`, `outbox`, `consumed_events`, `device_tokens`; roles created without BYPASSRLS (`02-create-roles.sh:52`) but nothing for them to enforce. | read source
F-notif-02 | Medium | parity/ops | Consumer failure recovery changed from "restart process" to in-process seek-back; commit failures unobservable | `consumer.rs:828-834,898` (`seek_back`, `commit_offset` with `CommitMode::Async`, `bliss-kafka/src/consumer.rs:140-152`), `recv_batch` error path `consumer.rs:862` (drops already-fetched messages); legacy `consumer.go:195-233` and its long comment explaining why seek-less retry is unsafe | In Rust a lost async commit is invisible (redelivery is absorbed by the dedup claim, so correct but opaque; stuck-consumer tracker is the only signal), and seek failures are only logged (`consumer.rs:828-834`). `librdkafka` seek on a started consumer, and re-read ordering after seek, are unproven (no broker test of this path; phase0 evidence predates it and covers a different loop). NOT VERIFIED, REQUIRES ISOLATED VALIDATION | read source
F-notif-03 | Medium | ops | Missing `ReadHeaderTimeout` and recoverer; no OTel | `api.rs:28-30`; legacy `main.go:~170-176` (`ReadHeaderTimeout: 10 * time.Second`), `httpapi.go:61` (`s.recoverer`) | `axum::serve` has no header-read timeout: slowloris-style connections on 0.0.0.0:8003 are not bounded (legacy: 10 s). A handler panic closes the connection instead of returning a 500 envelope. Service sits behind Caddy in prod, which limits exposure. | read source
F-notif-04 | Medium | ops | Compose healthcheck uses `wget`; Rust image has none | `docker-compose.prod.yml:915` (`wget -q -O /dev/null http://localhost:8003/readyz`), `main.rs:40-41` doc comment ("the image has no wget"), `Dockerfile` HEALTHCHECK `/app/notification-svc healthcheck` | Compose override must change or the container stays unhealthy. The prune wrapper `scripts/prune-event-tables.sh:65` (`notification-svc:/app/prune-event-tables`) works unchanged because the image installs the binary under that name (Dockerfile:25). | read source
F-notif-05 | Low | parity | Migration runner semantics differ: Go refuses a changed checksum; shared Rust runner warns and re-applies | Go `db.go:17-29`; `bliss-db/src/migrate.rs:~150-160` | An edited already-applied migration is silently re-run in Rust (Python-style) instead of failing startup. Checksums are equal for these LF-only files (0 CR bytes), so existing ledgers match. | read source
F-notif-06 | Low | parity | Auth semantics tightened vs Go `jwtauth` | Go `shared/jwtauth/jwtauth.go:77-86` (requires `exp`, issuer; no `iat` requirement, no `aud` rejection, any key-set alg) vs `bliss-auth/src/jwt.rs:134-178,205` (EdDSA only, requires `sub/exp/iat`, rejects any truthy `aud`) | A token without `iat` (or with `aud`) accepted by Go is a 401 in Rust. Python services already enforce this on the same tokens, so low risk; live token shape NOT VERIFIED | read source
F-notif-07 | Low | test | Hand-written UUIDv5 dedup id has no Go reference vector | `consumer.rs:105-120`, test `consumer.rs:911-919` asserts shape only ("no Go-computed reference vector was available") | By reading, the algorithm equals `uuid.NewSHA1(NameSpaceURL, name)` (namespace bytes `6ba7b811-9dad-11d1-80b4-00c04fd430c8`, SHA-1(ns||name), first 16 bytes, version 5, RFC 4122 variant). If wrong, redelivered per-recipient events during a mixed rollout would duplicate notifications. NOT VERIFIED, REQUIRES ISOLATED VALIDATION | read source
F-notif-08 | Low | build | `ring` RSA key API used from memory | `push.rs:~287-293` (`RsaKeyPair::from_pkcs8`, `self.key.public().modulus_len()`, `RSA_PKCS1_SHA256`), `ring` locked 0.17.14 (lock:2572) | Exact method path (`public().modulus_len()` vs `public_modulus_len()`) unverified. `from_pkcs8` also rejects RSA keys < 2048 bits and PKCS#8 v2, which Go's `x509.ParsePKCS8PrivateKey` accepts; Google service-account keys are 2048-bit PKCS#8 v1. | read source
F-notif-09 | Info | parity | Outbox drain now single-replica via advisory lock `taskboard:notification:outbox-drain`; legacy had none (`FOR UPDATE SKIP LOCKED` only) | `main.rs:38-41`; legacy `outbox.go:101-130` | During a mixed Go+Rust rollout the two do not exclude each other, so per-key ordering across implementations is not guaranteed (same as legacy multi-replica). | read source
F-notif-10 | Info | security | Legacy CORS allows `Origin: null`, `app://*`, `file://*` with credentials | `api.rs:287-308`; Go `httpapi.go:98-110` | Bearer-header auth (no cookies), so low impact; preserved | read source

### Security & tenant isolation notes
* Authn via `bliss-auth` + authz guard with `allow_admins` so owners/admins of a SUSPENDED org still read billing notices (`main.rs:140-146` vs `main.go:~86`). `api_auth_layer` returns Go's plain `{"error":...}` bodies and maps only the three guard codes through; all token failures are `invalid token` (`api.rs:343-377`).
* Identity is taken from verified claims only; device registration never reads user/org from the body (`api.rs` register_device; Go `devices.go:25-28`). Unregister is scoped to `user_id` (`repo.rs:375`).
* FCM: key never leaves process; token value never logged (`push.rs` dispatcher comments; Go same). SSRF: FCM base fixed; `token_uri` comes from the service-account JSON (operator-controlled).
* Body limits: device bodies 8 KiB (`api.rs:70`). No rate limiter (none in legacy; none added).
* DB role: `Db::connect` Refuse outside development (`main.rs:85-92`), legacy had no check; live `notification_user` attributes NOT VERIFIED.

### Build-readiness static findings
* All `mod` files exist; all `use` roots declared (heuristic script: 0 findings); every Cargo.toml dependency present in Cargo.lock incl. `ring 0.17.14`, `percent-encoding`, `http-body-util`, `tower` (dev); notification-svc lock entry :1868-1893 matches the manifest.
* `bliss_http_metrics::go::install_recorder` exists (`bliss-http-metrics/src/lib.rs:119,160`).
* `ring::digest::SHA1_FOR_LEGACY_USE_ONLY` used for UUIDv5 (`consumer.rs:~115`); present in ring 0.17 by my knowledge, NOT VERIFIED against the vendored source (no registry access).
* The hand-written lock and un-compiled axum 0.8 layer typing are the main unknowns (UNVALIDATED_SOURCE_CHANGES "highest compile-risk" list omits notification-svc, but ring/RSA and the middleware stack are untested).

### Test & evidence status
| Category | Status |
|---|---|
| unit | Written-never-run (35 `#[test]` in 11 files: api 7, push 5, text 4, gojson 4 ...) |
| integration/db | Written-never-run (`tests/postgres.rs`, 6 `#[ignore]`; common/mod.rs) incl. device-token move, org purge, cross-org read after switch, poison isolation |
| rls | n/a (no policies). Not even in the phase0 migrations evidence |
| kafka | Missing (batch/seek/DLQ loop untested against a broker) |
| http | Partial unit (`api.rs` 7 tests, using `tower`/`http-body-util` dev-deps) never run |
| security | Missing |
| differential | Missing (no notification entry in parity tooling or `evidence/`) |
| docker/CI | Missing |
Legacy: ~87 Go test funcs.

### Claim verification
* D-02a/b `device_tokens` global reassignment + cross-org visibility: VERIFIED-IN-SOURCE (see F-notif-01; `access.rs:1-14`, `repo.rs:346-395`).
* FCM HTTP v1 (ring RS256): VERIFIED-IN-SOURCE (`push.rs:297-418`): JWT header/claims `{iss, scope, aud, iat, exp=iat+3600}` identical to `fcm.go:157-173`, form POST to `token_uri`, token cached with 60 s early refresh, 401 clears cache and is transient, `UNREGISTERED`/`SENDER_ID_MISMATCH`/404/`NOT_FOUND` => unregistered, `INVALID_ARGUMENT` not. Not executed.
* Consumer batches (200 / 25 ms), DLQ, savepoint isolation, seek-back: VERIFIED-IN-SOURCE with the recovery-model difference in F-notif-02.
* FNV partitioner correctness for a Go producer: VERIFIED-IN-SOURCE. Legacy Go config: `Balancer: &kafka.Hash{}` for the outbox writer (`outbox.go:60`) and the DLQ writer (`consumer.go:113`), segmentio/kafka-go v0.4.48 (`go.mod:10`) whose `Hash` default is FNV-1a 32 with `int32(sum) % int32(n)` negated if negative. Rust `bliss-kafka/src/partitioner.rs:1-28` implements exactly that (contiguous `0..n` partition ids). Rust notification wiring leaves the default `KafkaGoHash` (outbox `KafkaPublisher::new(..)` with no `.partitioner`, DLQ `Producer::new`). One edge: Go with a nil key uses round-robin; Rust hashes an empty key to a fixed partition (DLQ messages with no source key only). Execution: only the old `plaintext_publish_lands_on_the_kafka_go_partition_in_order` evidence exists, and it predates the current producer (cross-cutting).
* Cross-org visibility: VERIFIED-IN-SOURCE (no org filter in list/mark-read SQL).
* Purge: VERIFIED-IN-SOURCE: `DELETE notifications WHERE org_id`, unpublished `outbox` rows, `device_tokens` (`repo.rs:324-336`) = Go `purgeOrg` + `push.PurgeOrg`.
* Workers (dispatcher 4/2048, retry-once, drop-on-full; prune 7 d / 30 d): VERIFIED-IN-SOURCE.
* OTel / recoverer / ReadHeaderTimeout gaps: VERIFIED-IN-SOURCE (documented absences; F-notif-03).

### Owner decisions touching this entry
D-02b (open): implemented = legacy semantics behind `access.rs`/`repo.rs`; missing = any RLS policy, decision on cross-org visibility, token reassignment authorisation (if it must stay it needs a narrow operation), retention/org-delete scope per table. Impact: no security improvement; HTTP tenant scope is cosmetic until policies exist.

### Audit limitations
`api.rs` response bodies (Go JSON escaping, cursor base64url paging, RFC3339 formatting in `rfc3339.rs`/`gojson.rs`) and `text.rs` message templates were sampled, not diffed against Go tests. `events.rs` parse rules not compared field by field. `orgadmins.rs` not checked for timeout/retry parity.

---

## 9 region-bridge (Go, no Rust)

### Classification: NOT_IMPLEMENTED, blocked (IMPLEMENTATION_BLOCKED by owner decision + missing NATS dependency). NOT RETIREMENT_PENDING.
Justification: no retirement has been decided or approved, and no retirement change exists to be "pending". There is no Rust code (`ls $W/rust-services` has no `region-bridge`; `find` for `*region-bridge*/*.rs` under work and projects = none; `Cargo.lock`/`Cargo.toml` contain no `async-nats`/`nats*` package). The entry is blocked on (1) the owner migrate-or-retire decision and (2) a NATS JetStream client crate that is not in the lock. Repository evidence strongly indicates it is not deployed in the audited production compose (below), which makes "RETIREMENT_PENDING" a *plausible future outcome*, but classifying it as such would presuppose the owner's decision. Whichever way the owner decides: the Go code remains the only implementation.

### Legacy surface (verified by reading + counts)
- `$W/services/region-bridge/` Go: 2,767 lines, 2 test files only (`internal/bridge/import_test.go`, `internal/health/health_test.go`; `find -name '*_test.go'`). Dockerfile + README present. Docs `docs/CROSS-REGION.md` claim guard/topology/config tests and `NATS_TEST_URL` integration tests that do not exist in tree (doc claim only).
- Behaviour (per `region-bridge-migration.md` §1-6, DOC-ONLY for line-level, consistent with source file layout): per-region sidecar replicating an explicit Kafka topic list over NATS JetStream; default `BRIDGE_TOPICS=routing.events.v1`; DLQ topic `region-bridge-dlq`; export group `region-bridge`; JetStream streams `EVENTS_OUT_<REGION>` / `EVENTS_IN_<REGION>`; durable consumer `bridge-import-<region>`; headers `X-Origin-Region`, `X-Bridge-Hops` (MaxHops=1), `X-Kafka-Topic`, `X-Kafka-Key`, `Nats-Msg-Id=<topic>-<partition>-<offset>`; kafka-go `Hash` (FNV-1a) partitioner on import; `acks=all`; HTTP `/healthz /readyz /status /metrics`; 8 `region_bridge_*` metrics.
- Producer/consumer topic in Kafka: `routing.events.v1` is produced/consumed by auth-svc (legacy `services/auth-svc/app/routing/events.py`; consumer started only when `SITE_ENDPOINT_MAP` set: `services/auth-svc/app/main.py:97-105`).

### Evidence of deployment (all read-only; no docker run)
| Location | Finding | Verdict |
|---|---|---|
| `PROD/docker-compose.prod.yml` | `grep -i "region-bridge\|nats\|crossregion\|BRIDGE_"` = no match (checked incl. uncommitted modifications; `docker-compose.prod.yml` is `M` in git status) | not in prod stack |
| `PROD/docker-compose.yml:414,434` | `nats` + `region-bridge` services, `crossregion` profile (dev opt-in) | dev only |
| `PROD/docker-compose.crossregion.yml:1-25` | header: "OPT-IN OVERLAY, deliberately not part of the running production stack"; safe with no peer (export-only) | opt-in |
| `PROD/docker-compose.crossregion-gateway.yml` | `ls` of `PROD/` compose files: file ABSENT (list: billing-staging, crossregion, prod, recording, registry, base) | absent; peer reachability cannot be proven from repo |
| `PROD/infra/kafka/create-topics.sh:95,101,126` | creates `routing.events.v1` (compacted) and `region-bridge-dlq`; script is prod `kafka-init` entrypoint (`docker-compose.prod.yml` kafka-init `entrypoint: ["bash","/create-topics.sh"]`, ~796) | topics exist in prod Kafka, nothing bridges them |
| `PROD/infra/observability/prometheus/rules/saturation.yml:205-219` | `auth-routing-*` lag excluded: "single-site deployment leaves SITE_ENDPOINT_MAP unset ... capacity reporter keeps producing ~2.9k events/day onto routing.events.v1" | prod is single-site, no routing consumer |
| `PROD/Jenkinsfile:137-141,503`; `.github/workflows/ci.yml`; `.github/dependabot.yml` | CI build + go vet/test + govulncheck only; `deploy-prod.yml`/`rust-services.yml` no match | CI only |
| `PROD/infra/nats/region-{a,b}.conf`, `scripts/gen-nats-certs.sh`, `scripts/render-nats-conf.sh` | configs/scripts exist; no evidence rendered/applied | tooling only |
| `PROD/docs/PERFORMANCE_REMEDIATION_STATUS.md:122,221` | "does not exist in docker-compose.prod.yml ... no running container" (prior audit) — DOC-ONLY | prior live check |
| Rust side: `auth-svc/src/main.rs:126-132`, `routing_workers.rs:3-12` | Rust auth-svc reproduces the routing consumer (only when `SITE_ENDPOINTS` non-empty) and the always-on capacity reporter producing `site.capacity.reported` onto `routing.events.v1` | region-bridge-adjacent functionality IS ported in auth-svc (unvalidated) |

Cannot be proven from the repo (and not checked, by rule): any other host/region, `.env.prod` values, running containers, Kafka consumer-group `region-bridge` membership, topic traffic, firewall for port 7222. So "not deployed" = **audited compose files only**; reachable only via the owner's read-only inventory (`region-bridge-migration.md` §8 items 1-5).

### Surface inventory
Legacy Go 2,767 loc / 2 test files / 1 CLI-less daemon / 0 DB migrations / 0 HTTP business routes (4 ops endpoints) / 2 Kafka topics (`routing.events.v1`, DLQ) + NATS streams. Rust: 0 files, 0 workspace members, no Dockerfile, no CI.

### Parity table
All rows (API, logic, DB, Kafka, Redis, workers, integrations, observability): **NOT_IMPLEMENTED**. Redis and DB: not used by legacy.

### Findings
- **F-region-bridge-01 | Info | scope | No Rust code exists** (by design). Evidence: directory absent; `Cargo.lock` has no NATS package.
- **F-region-bridge-02 | Medium | ops | `routing.events.v1` + `region-bridge-dlq` topics live in prod Kafka with a producer (auth capacity reporter) and no consumer** — retirement must also decide topic ownership/cleanup and the whole multi-site auth feature set (`region-bridge-migration.md` §8). Read source/docs.
- **F-region-bridge-03 | Low | docs | Documented tests/dashboards/alerts that do not exist**: guard/topology/config/NATS integration tests; no `region_bridge_*` alert rules or dashboards in `infra/observability` (`region-bridge-migration.md` §2 note, §6). DOC-ONLY for the absence claim; the two-test-file count verified.
- **F-region-bridge-04 | Low | docs | `docs/CROSS-REGION.md` §4 says the NATS message id is the payload `event_id`; code uses `<topic>-<partition>-<offset>`** (`export.go:375` per the migration doc; DOC-ONLY). A port must match the code.

### Owner decisions touching this entry
Region-bridge migrate-or-retire (see Part B). Without it: nothing may be ported or retired. No other service depends on it (auth-svc's routing consumer is optional).

### Audit limitations
Did not open every Go file line-by-line; behavioural detail relies on `region-bridge-migration.md` (DOC-ONLY) except where listed. No runtime checks.

---

---

## 2. Entry #10 sticky-relay (Go to Rust)

### Classification
`PARITY_VALIDATED` does **not** hold for the current source revision. Effective status: **TESTED_PARITY_PENDING**.

Decisive points:
1. The system-parity evidence is internally dated 2026-11-18T06:22-06:23Z (evidence/sticky-relay/system-parity-plain/rust/logs.jsonl, records.tsv); the 9/9 broker run is 06:13Z; workspace tests 06:34Z.
2. The Rust relay's only Kafka-facing code is the shared `bliss_kafka::producer::Producer`. Its `producer.rs` and `partitioner.rs` have been rewritten since (mtime 2026-11-23 08:25; sha mismatch vs freeze). None of that edit was compiled or run.
3. The evidence directory does not record the Kafka client, its version, librdkafka version or any commit (reports are just PASS lines). The doc claim "revalidated after the replacement of rskafka by rust-rdkafka" (sticky-relay-migration.md "Kafka client: ADR-06") cannot be proven from artifacts; the repo's own docs contradict it: MIGRATION_STATUS.md:119 and OWNER_DECISIONS_REGISTER.md (section "Merged record: Owner decisions the migration needs") D-10 say the evidence "predates the client replacement and must be rerun", INVENTORY_16 row 10 says SOURCE_COMPLETE_PENDING_REVIEW, and doc-converter-migration.md (section "Merged record: doc-converter and sticky-relay: read-only behavioural gap audit (2026-11-23)") item 1 says the same. MIGRATION_STATUS.md (section "Merged record: BlissWork Rust Migration Master Tracker"):115 still shows PARITY_VALIDATED (self-contradictory: its note column says "evidence predates rdkafka replacement").
4. sticky-relay's own src files are hash-identical to the freeze, and the executed test names (legacy_parity 7, sweep_loop 9, lib 17) all exist now. That helps the planner/event-bytes/HTTP-client oracle tests (they do not touch Kafka), but not the producer.
5. Build inputs: Cargo.lock corrupt (F-X-01), workspace manifest changed.

### Surface inventory
| | legacy Go | Rust |
|---|---|---|
| HTTP | GET /healthz, GET /metrics (:8010; ServeMux) | same; plus `sticky-relay healthcheck` subcommand |
| loop | `SWEEP_INTERVAL_S` ticker; `runSweep` with 30 s bound; `pending` list | src/relay.rs (30 s `SWEEP_TIMEOUT`, `pending`) |
| Kafka | producer to `task.events.v1`, key=assignee id | `Emitter` over `bliss_kafka::Producer` (src/emit.rs:81) |
| DB/Redis | none | none |
| LOC | go 786 | src 1569, tests 774 (Go oracle in tests/oracle_go) |
| workspace | n/a | member; Dockerfile (installs cmake etc. for rdkafka, `--locked`), overlay, CI job `sticky-relay` (never run on GitHub) |

### Parity table
| area | verdict | reason |
|---|---|---|
| API/routes | MATCH (11-18) | system parity: healthz, 404, HEAD, POST identical; /metrics identical series. |
| business logic (plan/event bytes) | MATCH (11-18; sources unchanged) | 313 planner pages, 56 events, 1,560 RFC3339 strings vs real Go packages; sha-identical sources. |
| database/RLS | N/A | none |
| Kafka partitioner | MATCH in source; evidence stale | FNV-1a 32 signed-mod-negate (crates/bliss-kafka/src/partitioner.rs:22-27) equals kafka-go `Hash`; sticky-relay uses the default `KafkaGoHash` (emit.rs:81 sets no `.partitioner(...)`). Legacy: `Balancer: &kafka.Hash{}` (services/sticky-relay/internal/emit/producer.go:`New`). 33,852 placements vs real kafka-go v0.4.48 (11-18). Post-edit code unexecuted. |
| Kafka producer config | PARTIAL (new behaviour) | legacy: acks=RequireAll, BatchTimeout 50 ms, kafka-go (no idempotence support). Rust: `acks=all`, `enable.idempotence=true` (producer.rs:50,95), `message.timeout.ms=10000`, client.id `sticky-relay`, compression none. Idempotent producer is NEW; needs `IDEMPOTENT_WRITE`/WRITE ACL on the real cluster: NOT VERIFIED. |
| Redis | N/A | none |
| workers/jobs | MATCH (11-18) | pending-retry/outage exactly-once, 9/9 outage checks. |
| external integrations | MATCH (11-18) | sticky-svc client request shape, 512-byte snippet, no redirects (documented deliberate difference). |
| observability/OTel | MATCH | no OTel in legacy; log lines/metrics byte-compared. |

### Findings
- F-SR-01 | High | test | PARITY_VALIDATED stale: shared producer/partitioner changed after evidence; client identity not recorded in evidence. Locations: crates/bliss-kafka/src/producer.rs (whole file), partitioner.rs; evidence/sticky-relay/system-parity-*/report.txt. Docs conflict (see classification). Evidence kind: sha/stat + read source.
- F-SR-02 | Medium | ops | Idempotent producer is new vs kafka-go; ACL (IDEMPOTENT_WRITE / WRITE on topic) on the production broker unverified (matrix row 10 admits). A refusal would surface as publish failures, with nudges held as `pending`, never lost. NOT VERIFIED, REQUIRES ISOLATED VALIDATION. (Production Kafka incident 2026-11-20 is recorded; do not test on prod.)
- F-SR-03 | Medium | ops | Blocking `fetch_metadata` per publish on a 2-thread runtime (F-X-03).
- F-SR-04 | Low | parity | `bounded()` (src/relay.rs) drops the publish future at the 30 s deadline or on shutdown; records already handed to librdkafka may still be delivered while the relay keeps them as `pending`, so a duplicate nudge is possible. Harmless by design ("safe to repeat"); gap-audit item 3.
- F-SR-05 | Low | test | TLS/SASL_SSL against a real broker never run (SASL PLAIN/SCRAM against a plain listener were, at 11-18).
- F-SR-06 | Info | ops | Resources: Rust image 131 MB vs Go 30 MB, 10.7 MiB vs 4.4 MiB idle (documented).

### Security & tenant isolation notes
- Internal token header to sticky-svc, no redirect following (deliberate hardening, documented). No DB, no tenant data stored. Kafka SASL/TLS parsing verified against the legacy binary for 179 environments (11-18; crates/bliss-kafka/src/security.rs unchanged since freeze).

### Build-readiness static findings
- Cargo.toml deps (bliss-config, bliss-kafka, bliss-observability, bytes, hyper, hyper-util, reqwest, serde_json, tokio, uuid, http-body-util) all appear in the lock's sticky-relay package entry. The lock itself is corrupt (F-X-01) and the Kafka path now needs cmake (Dockerfile installs it). `mod` files all present (lib.rs: config, emit, gotime, health, metrics, pins, relay, sweep).
- tests/data/relay_golden.json present (1.5 MB); the Dockerfile.dockerignore excludes tests, so the build context has no test data (fine).

### Test & evidence status
| category | status |
|---|---|
| unit/oracle (planner, event bytes, partition, RFC3339, HTTP client) | Executed OK 2026-11-18 (17 + 7); sources unchanged since freeze; partition test goes through bliss-kafka `hash_partition` which was edited in the same file |
| sweep loop | Executed OK 11-18 (9) |
| kafka broker (shared crate) | Executed OK 11-18T06:13Z (9/9); producer edited since |
| system parity vs Go | Executed OK 11-18 (26/26 plain, 9/9 outage); client unrecorded |
| TLS/SASL_SSL | Missing |
| CI | Written, never run |
| shadow (`DRY_RUN` cycle) | Missing |

### Claim verification
- FNV Hash partitioner vs legacy kafka-go: VERIFIED-IN-SOURCE (partitioner.rs:22-27; emit.rs; legacy producer.go `Balancer: &kafka.Hash{}`).
- Idempotent producer: VERIFIED-IN-SOURCE (producer.rs:50,95) and NEW vs legacy.
- rdkafka-vs-rskafka: VERIFIED-IN-SOURCE that current code is rdkafka (crates/bliss-kafka/Cargo.toml `rdkafka`; Cargo.lock has no rskafka). The claim that the evidence was produced with rdkafka: DOC-ONLY, unprovable.
- Evidence dir and revision: evidence/sticky-relay/ (2 scenario dirs), internal dates 2026-11-18 06:22Z; covers a Kafka client revision that was later edited.

### Owner decisions touching this entry
D-10 (rdkafka unification) resolved in source; consequence: rerun parity (not done). No other.

### Audit limitations
No build/run. Could not check broker ACLs or Kafka version on the production host.

---

## 3. Entry #11 sticky-svc (Python/FastAPI)

### Classification
**PARTIALLY_IMPLEMENTED -> FULLY_IMPLEMENTED_UNVALIDATED** is the best reading: every legacy route, consumer, outbox and job has Rust source, but 7 of 8 src files were changed after the last (partial) execution evidence and the new code was never compiled. Classification: **FULLY_IMPLEMENTED_UNVALIDATED**.

Decisive evidence: sticky-svc/src/{app,config,domain,lib,main,middleware,workers}.rs and Cargo.toml all differ from the freeze (201/52/7/7/26/142/119 changed lines in app/config/domain/lib/main/middleware/workers); docs.rs, http_size.rs, trace.rs, structlog_layer.rs are new files. sticky-svc-migration.md itself states "never compiled". There is no evidence/sticky-svc directory; the gate tables in the migration doc (cargo check PASS, 316 tests, 7-scenario live matrix, 11/11 JWT parity) are DOC-ONLY with no artifact in the repo.

### Surface inventory
| | legacy | Rust |
|---|---|---|
| routes | GET /api/v1/sticky/pins; POST /api/v1/sticky/pins/{id}/ack-delivery; PUT, DELETE /api/v1/sticky/pins/{id}; GET /internal/pins/undelivered; /healthz; /readyz; /metrics; /docs /redoc /openapi.json (non-prod only) | same 8, plus the docs trio only when not production (src/app.rs:86-102); unknown path 404, trailing-slash 307, JSON 405 with sorted Allow |
| consumers | task.events.v1 + auth.events (org.deleted), group `sticky-svc`, earliest, manual commit, seek-back | src/workers.rs:`consume_loop`; `Consumer::new` earliest (consumer.rs:45-52) |
| producer | outbox poller -> `sticky.pin.changed`, key assignee | src/workers.rs outbox worker, Murmur2 partitioner (workers.rs:232) |
| jobs/CLI | `python -m app.jobs.prune_event_tables [--dry-run]` | `sticky-svc prune-event-tables [--dry-run]` (src/maintenance.rs) |
| migrations | 5 (001..005), lock key `taskboard:sticky:migrations` | same dir copied into image; lock key identical (main.rs:18) |
| LOC | app 2587 py, tests 1832 | src 3369, tests 667 (+ differential scripts); unit tests in src 23, integration 4 (all infra-gated/ignored) |
| workspace | n/a | member; Dockerfile, overlay; no dedicated CI job (only the workspace-wide `checks`) |

### Parity table
| area | verdict | reason |
|---|---|---|
| API/routes | PARTIAL / NOT_VERIFIED | all 5 business + health + metrics + docs routes exist; 405/404/307 shapes ported from integrations (differential-covered there). No sticky-svc differential evidence exists. |
| business logic | PARTIAL | transitions in src/domain.rs, watchdog claim SQL is textually equivalent to app/routes/internal.py (app.rs:482-501); tx-level consumer logic matches workers.rs:`process_message` vs consumer.py:`handle`. Never run since the edits. |
| database/RLS | PARTIAL | tenant `begin(Tenant)` for user routes, `CrossOrgWorker` scope for workers; startup RLS check present (config says non-superuser, forced RLS). Only an earlier isolated PostgreSQL run is claimed (DOC-ONLY). |
| Kafka consumer | PARTIAL | edge cases below; rebalance/outage/TLS never run. |
| Kafka outbox | PARTIAL | Murmur2 selected (workers.rs:232). |
| Redis | PARTIAL | authz guard + rate limit; Rust Redis tests never run. |
| workers/jobs | PARTIAL | prune CLI written; legacy script still invokes Python. |
| external integrations | MATCH | none (no outbound HTTP). |
| observability/OTel | PARTIAL/GAP | traceparent fixed (below); no OTel spans/export; size summaries service-local; stuck-gauge tracker present. |

### Findings
- F-SS-01 | Medium | parity/doc | The legacy `auth.py` question. Both `/home/blisswork/projects/Bliss-Work/Bliss-Work/services/sticky-svc/app/auth.py` and `W/services/sticky-svc/app/auth.py` have sha256 5d7c9845... (identical; they differ from git HEAD 63ecf26b, whose blob sha is 2328eda9...). The uncommitted delta (also in the handoff patch LEGACY_sticky-svc_auth.py_working-tree-vs-HEAD.patch) is only:
  `if not isinstance(sub, str) or not isinstance(org_id, str): raise 401 "missing claims"` (auth.py:129-130). It is a TYPE guard, not UUID validation.
  - sticky-svc-migration.md says "the live Python invalid-UUID-org 500 was fixed by UUID claim validation in app/auth.py" and, later, that the working copy "has no UUID-claim validation". Both statements are CONTRADICTED by the file (the guard exists in the working copy and is type-only).
  - Rust behaviour: crates/bliss-auth/src/authenticate.rs:136-163 only checks Python truthiness, runs the authz guard, then `py_str` stringifies; handler `parse_org`/`parse_user` (sticky-svc/src/app.rs:532-538) answer 401 `missing claims` for a non-UUID string. So: `org_id=7` (int, the case in tests/differential/jwt_probe.py:86 "invalid_org"): patched legacy 401, HEAD legacy 500, Rust 401 (via UUID parse). Non-UUID STRING (`"abc"`): both legacy variants 500 (value reaches Postgres), Rust 401. That is the D-I7 class difference, never explicitly decided for sticky-svc (REQUESTS.md question 4 open).
  - Secondary difference: patched legacy rejects a non-string claim BEFORE the authz guard; Rust runs the guard first (authenticate.rs:144-147), so a non-string org_id can yield guard answers (401 stale/403/503) instead of 401 missing claims.
  - Also: the running production image is built from HEAD and may not contain the guard; the 11/11 JWT parity claim could only pass against a patched legacy. Evidence kind: read source + sha.
- F-SS-02 | Medium | test | No execution evidence for sticky-svc exists in the repo (docs/migration/rust/evidence/ has no sticky-svc dir). All statuses in sticky-svc-migration.md "Rust implementation and evidence" and "Final acceptance matrix" are doc claims. The only run artifacts are shared-crate ones (phase0).
- F-SS-03 | Medium | parity | Rate limiter is not slowapi-compatible (owner decision D-06): one counter per caller across all routes, clock-aligned windows, keys `sticky-svc:ratelimit:<key>:<window>` (src/middleware.rs:17-37,95-160). Key rule matches legacy `client_ip.rate_limit_key` (rightmost-minus-hops X-Forwarded-For, `user:<sub>` first); fail-open on Redis error matches `swallow_errors`. Mixed-fleet counters are not shared.
- F-SS-04 | Low | parity | Offsets committed asynchronously (F-X-04); partitions processed in HashMap order, committed together after the whole batch; seek-back on first transient failure. Legacy identical in shape (consumer.py `_consume_loop`).
- F-SS-05 | Low | parity | OpenAPI/Swagger/ReDoc (src/docs.rs) are hand-written documents never diffed against real FastAPI output; `/docs/oauth2-redirect` not reproduced. Non-production only.
- F-SS-06 | Low | observability | `http_request_size_bytes`/`http_response_size_bytes` are a service-local stop-gap (src/http_size.rs), not the shared crate (crates/bliss-http-metrics/src/size.rs exists but is not wired: no `mod size;` in lib.rs). No `_created` series. Observation uses MatchedPath, so unmatched requests are labelled `none` as legacy. Layering: applied after `instrument` in main.rs:145 (still inside routing, so MatchedPath is present). Never compiled or run.
- F-SS-07 | Low | naming | `PIN_CHANGED_METRIC` constant (workers.rs:30) actually holds `sticky_events_skipped_total`; behaviour right, name misleading.
- F-SS-08 | Info | doc | REQUESTS.md item 3 ("shared Producer always uses FNV; Murmur2 not available") is stale: Murmur2 now exists and sticky-svc uses it (workers.rs:232).

### Security & tenant isolation notes
- JWT verification (shared bliss-auth): EdDSA, kid handling, iss, exp/iat required, 30 s leeway, JWKS breaker, authz guard (Redis). Legacy requires no `aud`; Rust adds none. JWT `aud` decision is open workspace-wide.
- User routes use `Tenant::new(org)` transactions; workers use explicit `CrossOrgWorker`; request input never selects system scope. Internal route compares `X-Internal-Token` with `bliss_internal_auth::matches` (constant time; unset expected token fails closed); 403 `invalid internal token` after query validation, as legacy.
- Docs routes absent in production (`state.production`, app.rs:96), matching legacy `docs_url=None`.

### Claim verification
- OpenTelemetry/trace propagation (W3C traceparent fix): VERIFIED-IN-SOURCE. src/trace.rs: `TraceContext` has `[u8;16]` trace id and `[u8;8]` span id, `header()` formats `00-{32 hex}-{16 hex}-{flags:02x}` (trace.rs:48-55); random ids are non-zero (`random_nonzero`, :58-66); minted flags `01`; unit test asserts length 55 and round-trip parse (`a_minted_header_is_valid_and_fresh`). The old `u128` `{:016x}` formatting is gone (no `u128` in the file; only mentioned in the module doc). Header emitted only when `OTEL_EXPORTER_OTLP_ENDPOINT` is set and non-empty (trace.rs:`enabled`, config.rs:110, workers.rs:243-250), matching legacy (`setup_tracing` early return, `inject_headers` per record). OTel spans/export: NOT IMPLEMENTED (no opentelemetry crate in Cargo.lock: 0 matches); legacy FastAPI/SQLAlchemy/httpx/asyncpg instrumentation absent, a GAP only if tracing is enabled (committed compose files set no OTEL variable). NOT VERIFIED by execution.
- Request/response size summaries: VERIFIED-IN-SOURCE (http_size.rs; HELP strings with trailing space as the instrumentator; count and sum only); never run.
- Consumer edge cases: VERIFIED-IN-SOURCE equivalent for: malformed JSON skip, non-dict skip, required ids by Python truthiness, `uuid.UUID(str(v))` check -> `id_not_a_uuid` skip, `senderId` only when not null, `statusVersion` int-or-0 (bool counts as int), dedup claim in the same transaction, int4 overflow classified `rejected_by_db` only when a write is reached, SQLSTATE 22/23 permanent else transient with whole-batch seek-back, org.deleted purge of `sticky_pins` only (legacy `_TABLES` = sticky_pins) with unparsable id -> `rejected_by_db`. Differences: reconnect/retry backoff base/caps match (1-30 s).
- Outbox murmur2: VERIFIED-IN-SOURCE and re-derived. Legacy producer = aiokafka `LazyKafkaProducer` (acks=all, idempotence on; services/shared/kafka_lazy_producer) with default partitioner = murmur2 & 0x7fffffff % n. Rust `murmur2` (partitioner.rs:52-85) matches Kafka's Java `Utils.murmur2`; I recomputed with an independent Python port: "21" -> -973932308, "foobar" -> -790332482, "abc" -> 479470107, "a-little-bit-long-string" -> -985981536, "a-little-bit-longer-string" -> -1486304829, and the two UUID keys -> partitions 2/11 and 1/1 at n=3/12, all equal to the Rust test vectors. Note the key assumption that partition ids are 0..n-1. Never compiled.
- Legacy auth.py question: see F-SS-01.
- DOC-ONLY: "107 legacy tests pass", "316 workspace tests", all PASS rows in the acceptance matrix.

### Build-readiness static findings
- Cargo.toml deps (axum, bliss-auth/authz/config/observability/db/error/http-metrics/internal-auth/kafka/outbox/redis, form_urlencoded, getrandom, http-body, metrics, metrics-exporter-prometheus, serde, serde_json, sqlx, tokio, tracing, tracing-subscriber, thiserror, uuid; tower dev) equal the lock's sticky-svc dependency list, but the list references `getrandom 0.3.4` which has no package entry (F-X-01).
- `mod` declarations in lib.rs (app, config, docs, domain, http_size, maintenance, middleware, structlog_layer, trace, workers) all resolve to files; `lib.rs` sets `recursion_limit = 1024` for the large `json!` in docs.rs.
- bliss_observability symbols used (`log::Logger::structlog`, `metrics::CONTENT_TYPE`) exist at freeze; `bliss_kafka::partitioner::Partitioner` exists only in the post-freeze edit.
- Dockerfile installs cmake and builds `--locked`; Dockerfile.dockerignore excludes `**/tests`.

### Test & evidence status
| category | status |
|---|---|
| unit (src) | Written-never-run since edits (23 unit tests; earlier "10 pass" claim is pre-change and DOC-ONLY) |
| postgres / rls / kafka / redis (tests/*.rs + run-*.sh) | Written; earlier runs DOC-ONLY; ignored by default |
| http differential (tests/differential) | Written; no artifacts |
| security / failure / concurrency | Missing or DOC-ONLY |
| docker | image build DOC-ONLY (phase-2 era) |
| CI | no sticky-svc job |

### Owner decisions touching this entry
D-06 (rate-limit buckets) open; D-I7-class invalid UUID claim (REQUESTS.md Q4) open; tracing/OTel workspace decision open. Implemented now: legacy-like behaviour behind no switch. Missing: decision on 401-vs-500 for non-UUID claims.

### Audit limitations
No build, no DB/Kafka/Redis; legacy unit tests not run; did not read env files, so production values (OTEL, KEK provider) not known.

---

## 12 task-svc

### Classification
**PARTIALLY_IMPLEMENTED** (uncompiled, untested). All 38 legacy API routes plus `/healthz` `/readyz` `/metrics` are registered in Rust and written, but (a) `POST /tasks` with ANY `recurrence.deadline` deliberately answers 501 (`src/create.rs:386-388`, `src/deferred.rs:538-543`), (b) the only `TimeZoneResolver` wired in `main.rs` is `UnconfiguredResolver` (`src/main.rs:113`), so Python-created series holding `DAYS` / `FIXED_TIME` deadline rules cannot be served (and silently lose occurrences after one hour, F-task-02), and (c) nothing has ever been compiled or run. Not FULLY_IMPLEMENTED_UNVALIDATED because a production-visible feature (recurring task deadlines, offered by the web UI) is refused.

### Surface inventory
| | Legacy (Python/FastAPI) | Rust |
|---|---|---|
| API routes (`/api/v1`) | 38 (availability 3, export 1, comments 4, transitions 4, projects read 3 + write 3, tasks create 1, tasks read 5, reassign 2, review 1, participants 2, schedules 3, analytics 4, internal 2) | 38, one-for-one (`src/app.rs:191-281`) |
| ops routes | `/healthz`, `/readyz` (3 s), `/metrics` (Instrumentator) | same three (`app.rs:191-193`, readyz 3 s `app.rs:289-310`) |
| Kafka consumer | 1 (group `task-svc`, `auth.events` + `messaging.events.v1`, earliest, manual commit) | 1 (`src/consumer.rs`) |
| Kafka producer | outbox poller (aiokafka, idempotent, acks=all) | `bliss-outbox-worker` + `bliss-kafka` (rdkafka, idempotent, acks=all) |
| Background workers | outbox poller, deadline sweeper (2 s), schedule worker (1 s), consumer | all four spawned in `main.rs:145-178` |
| CLIs / jobs | `python -m app.jobs.prune_event_tables [--dry-run]` | `task-svc prune-event-tables [--dry-run]` (`main.rs:253-272`, `maintenance.rs`) |
| Migrations | 22 SQL files (`migrations/001..020`, two `003`, two `014`) | runs the same dir via `bliss_db::migrate::run_with_lock_key(.., "taskboard:migrations")` (same lock key text as legacy `db.py:61`); none added |
| LOC | app 8,790 py (tests 11,717) | src 13,897 rs (tests 2,488) |
| Workspace/Docker/CI | n/a | member of workspace; `task-svc/Dockerfile` (+ `.dockerignore`), `deploy/docker-compose.rust.yml` (non-prod overlay); no CI image/PG/differential job |
| Static tests | 216 legacy unit tests claimed passing (doc) | 99 `#[test]`/`#[tokio::test]` in `src/`; 34 in `tests/` of which 35 `#[ignore]` PG-backed attributes across 10 files |

### Parity table
| Row | Verdict | Reason |
|---|---|---|
| API / routes | MATCH (paths+methods), PARTIAL (behaviour) | 38/38 registered. `recurrence.deadline` -> 501 vs legacy 201 (`create.rs:386`). Field-level response parity of analytics/export NOT_VERIFIED. Axum static-vs-param matching (`/tasks/analytics/overview` vs `/tasks/{task_id}/...`, `/assignees/me/*` vs `/assignees/{id}/*`) NOT VERIFIED — REQUIRES ISOLATED VALIDATION. |
| business logic | PARTIAL | Recurrence maths matches legacy line-for-line on read (`calendar.rs:428-560` vs `schedule_worker.py:49-190`). `resolve_deadline` DAYS/FIXED_TIME unavailable (`deadline_rules.rs:69-78`). Idempotency fingerprint serialization UNVERIFIED (`create.rs:25-29`). |
| database / RLS | MATCH (source) | Same migrations; startup `require_forced_rls` for 6 tables (`main.rs:73-80`); handlers use `Tenant`/system scope. FORCE state of all 11 policies shown for the migration runner in `evidence/phase0/postgres-suites.txt` (older revision of bliss-db, not of this crate). |
| Kafka | MATCH (source) | topics/group/offset/batch/retry/8-attempt give-up identical on read (`consumer.rs:60-75` vs `consumer.py:44-110`); outbox partitioner murmur2 (`main.rs:175`); lock key `taskboard:task:outbox-drain` identical, both via `pg_try_advisory_xact_lock(hashtext(..)::bigint)`. Differences: offset commit is `CommitMode::Async` (`bliss-kafka/src/consumer.rs:149-150`) vs aiokafka awaited commit; no consumer OTel spans. |
| Redis | PARTIAL | Authz guard (shared crate). Rate limiter: same numbers/scope, NOT slowapi buckets (`middleware.rs:17-27`). Fail-open on Redis error kept (`middleware.rs:83`). |
| workers / jobs | PARTIAL | Sweeper and outbox MATCH on read; schedule worker blocked for DAYS/FIXED_TIME rules; prune CLI renamed (ops scripts still call the Python module, F-task-07). |
| external integrations | MATCH (source) | messaging-svc internal client (GET members with `orgId`,`callerId`, `X-Internal-Token`, 2 s connect/5 s total) `messaging.rs:160`; internal routes use constant-time `bliss_internal_auth::matches`, fail closed (`internal.rs:39`). |
| observability / OTel | PARTIAL | RED metrics + stuck-consumer gauges + authz counter wired; `http_request_size/response_size_bytes`, spans, DB/Kafka tracing not ported (observability only). |

### Findings

**F-task-01** | High | parity | `POST /tasks` with any `recurrence.deadline` returns 501
* Rust `src/create.rs:347-388` (`zone_unavailable` -> `deferred::zone_unavailable_error()`), `src/deferred.rs:227-236,466-471,538-543`; legacy `app/schemas.py:35-148` (accepted, zone validated with `ZoneInfo`), `app/routes/tasks_write.py` `_insert_schedule`.
* The 501 fires for RELATIVE minutes/hours too, because the zone-name check itself needs the resolver (`deferred.rs:227` calls `is_known_zone` for every kind). The production web client offers exactly this: `packages/app/src/lib/taskDeadline.ts:99-112` builds `recurrenceDeadline` {RELATIVE|FIXED_TIME, timeZone} for `allocation=RECURRING`, rendered by `features/TaskDeadlineField.tsx`; mobile has `apps/mobile/src/screens/tasks/NewTaskDeadline.tsx`.
* Consequence: user-visible feature regression the moment traffic is switched; no UTC fallback (deliberate). Evidence kind: read source.

**F-task-02** | High | data | Stranded Python-created DAYS/FIXED_TIME series silently skip occurrences after 1 h (the doc says "retried until a resolver exists")
* Rust `src/schedule_worker.rs:313` (grace skip: `run_at < now - RECURRENCE_GRACE_MICROS` -> `update_next_run` + `Outcome::Idle`, "task_schedule_missed_occurrences_skipped") executes BEFORE `resolve_deadline` (`:342`) which fails with `ZoneError::Unavailable` -> rollback -> park 60 s (`:78-80`). Same order in legacy `app/schedule_worker.py:328` (grace skip first), `resolve_deadline` at `:375`.
* Consequence: once a Rust replica is the only schedule worker, any series with a `deadline_kind` of DAYS or FIXED_TIME (rows exist only if created by the Python service) fails for 60 s-retry windows; the first poll after it has been stuck for more than 1 h advances `next_run_at` and drops that occurrence permanently (no task created, no notification). Series with `ON_DATE`/`AFTER_OCCURRENCES` ends can be marked COMPLETED early (`should_end`, `:314-316`). Docs (`task-svc-migration.md:266-268`, `INVENTORY...md:122`) describe only the "parked and retried" half. Whether such rows exist in production is unknown (REQUESTS.md QUESTION 3 asks). Evidence kind: read source (both languages).
* Also: each retry re-runs `resolve_targets` (messaging-svc HTTP, `schedule_worker.rs:326`) every 60 s per stuck schedule before it fails at `:342`, i.e. needless internal HTTP load.

**F-task-03** | Medium | doc/ops | `TimeZoneResolver`: trait exists, NO real implementation anywhere
* `src/deadline_rules.rs:62-66` (trait) / `:69-78` (`UnconfiguredResolver`, every method `Err(Unavailable)`); only other impls are `#[cfg(test)]` fakes (`deadline_rules.rs:195 FakeNewYork`, `deferred.rs:641 UtcOnly`). `src/main.rs:113`: `Arc::new(UnconfiguredResolver)`; passed to `AppState.zones` (`app.rs:95`) and `WorkerDeps.zones` (`main.rs:156`). Confirmed with `grep -rn 'impl TimeZoneResolver for'` over the whole workspace (messaging-svc has its own separate copy, `messaging-svc/src/recurrence.rs:70`).
* Unblock is accurately described by the docs: one `impl` + one line in `main.rs:113`, plus an owner-approved crate (D-T1: none of jiff/chrono-tz is in `Cargo.lock`; chrono is, but only for other crates).

**F-task-04** | Medium | doc contradiction | D-06 document says no limiter was added; a limiter is shipped
* `OWNER_DECISIONS_REGISTER.md` (section "Merged record: D-06 — Rate-limit budgets and bucket compatibility (task-svc first)") ("Until answered: no limiter is added to task-svc"; "task-svc has no limiter at all") vs `src/middleware.rs:55-166` + `main.rs:130-137` (limiter wired, legacy numbers 600/15/60/60). Register item D-06 is `_open_` yet an implementation of the "A" family is already running by default. Behavioural consequence for rollout is exactly what the doc says (separate Rust/Python counters, up to 2x). Also unverified assumptions: (a) decorated route not additionally charged to the 600 default (`middleware.rs:26-27`, REQUESTS.md Q1) — consistent with slowapi's `override_defaults=True` default but slowapi is not in the repo; (b) fixed wall-clock minute window vs `limits` strategy. Evidence kind: read source.

**F-task-05** | Low | parity | 429 body `requestId` differs when the caller sent no `X-Request-Id`
* Rust `middleware.rs:149` uses the resolved request id (a generated uuid4 hex when none inbound); legacy handler `app/rate_limit.py:57-69` uses the INBOUND header or `""`. telemetry-svc ported this correctly (`ratelimit.rs`/`http_layer.rs`, REQUESTS.md "SHARED-CRATE-REQUESTS 2"); task-svc did not. Header `X-Request-Id` is the same in both (outer RequestID middleware overwrites).

**F-task-06** | Low | parity | CORS preflight from a disallowed origin: Rust answers 200 empty; Starlette answers 400 `Disallowed CORS origin`
* Rust `middleware.rs:186-196`; legacy `app/main.py:66-101` (Starlette `CORSMiddleware`). Telemetry's `http_layer.rs` does implement the 400. Browser outcome is the same (no ACAO header) but non-browser probes/tests differ.

**F-task-07** | Low | ops | Ops scripts still invoke the Python job modules
* `/home/blisswork/projects/Bliss-Work/Bliss-Work/scripts/prune-event-tables.sh:66` (`task-svc:python -m app.jobs.prune_event_tables`, uncommitted modification present in the checkout) and `scripts/telemetry-prune.sh:44` (`python -m app.jobs.prune`). Rust binaries expose `task-svc prune-event-tables` / `telemetry-svc prune|rollup`. A cutover that leaves the scripts unchanged silently stops retention (the compose exec fails). Not verified whether the scripts handle the Rust image.

**F-task-08** | Medium | data/security (legacy flaw preserved) | Org purge never deletes `outbox` rows, which hold plaintext event bodies
* Rust `src/purge.rs:30-40` (9 tables) = legacy `app/org_purge.py:25-36`. Legacy `app/jobs/prune_event_tables.py` (docstring) states `outbox.payload` is PLAINTEXT JSON of task titles/descriptions (`task.assigned` events carry decrypted title/description: `events.rs`, `consumer.rs:335-346`); published rows live 7 days, unpublished/dead-lettered rows forever (Rust `maintenance.rs:37-43` identical). After `org.deleted` + crypto-shred the plaintext copy survives. Confirmed table-by-table that nothing else with an `org_id` is missed: `task_comments` and `project_channels` cascade from `tasks`/`projects` (`migrations/019`, `018`), `consumed_events` has no `org_id`. Owner question Q-LEGACY-FLAWS does not list this one.

**F-task-09** | Medium | parity/data | Idempotency request-fingerprint serialization unverified
* `create.rs:25-29` states it. Legacy fingerprint = sha256 of `json.dumps(body.model_dump(mode="json"), sort_keys=True, separators=(",",":"), ensure_ascii=False)` (`tasks_write.py:39-46`). A mismatch makes a client retry that spans the cutover a 409. Needs a captured legacy fingerprint — NOT VERIFIED — REQUIRES ISOLATED VALIDATION.

**F-task-10** | Medium | test | Critical paths have no test at all
* No test of: `CachedAuth` single-verify (grep `CachedAuth|VERIFIED` finds no test), middleware stack over HTTP, schedule worker against PostgreSQL, analytics/export handlers (only `tests/analytics_export.rs` pins range SQL/prepare), reads/projects/create (docs admit), outbox drain against a DB, broker-backed consumer, Redis limiter. All PG tests are `#[ignore]` and gated by `run-postgres-tests.sh` (never executed). Legacy parity differential: none.

**F-task-11** | Low | parity | Minor accepted divergences (documented): invalid-UUID path/cursor -> 500/404 where legacy asyncpg raised; ids echoed canonical-lowercase; FastAPI 307 trailing-slash redirects answered 404; `DATA_DEK_CACHE_TTL_SECONDS` ignored; `DATA_KEK_PROVIDER=kms` refused at startup (`config.rs:131-136`). Production values of these env vars are not in `docker-compose.prod.yml` (come from env files I may not read): whether prod uses `kms` is UNKNOWN — if it does, the Rust binary will not start.

**F-task-12** | Info | build | Hand-edited `Cargo.lock`
* Dependency edges for `task-svc` in `Cargo.lock:3269-3297` match `task-svc/Cargo.toml` exactly (checked name by name, incl. `base64 0.22.1`, `bliss-internal-auth`, `bliss-outbox-worker`, `sha2`, `reqwest`). A real `--locked` build is still the only proof.

### Security & tenant isolation notes
* **Auth.** `bliss-auth` verifies EdDSA only, issuer (not audience — same as legacy `auth.py:~115` which also passes no `audience=`), `exp/iat/sub` required, 30 s leeway, unknown/absent `kid` rules as legacy (`bliss-auth/src/authenticate.rs:95-136`), then the authz-version guard with the request method (`:148-151`). Legacy preserved (no `aud`).
* **Single verification claim (CachedAuth) — VERIFIED-IN-SOURCE, not run.** `middleware.rs:114-129`: the principal middleware verifies once (only when an `Authorization` header is present; `verify_bearer` returns early for no/non-bearer header, `authenticate.rs:95-102`) and scopes the result in a task-local `VERIFIED` tuple `(header, method, result)`. `app.rs:53-69`: `CachedAuth::verify_bearer` returns the cached result when header AND method equal, else re-verifies. I enumerated every `verify_bearer(` call (about 45 handler sites): all go through `state.auth` (`Arc<CachedAuth>`, `app.rs:84`), and each passes the HTTP verb that matches its route (GET reads/analytics/export/comments-GET/schedules-GET, POST creates/transitions/review/reassign/comments-POST/hide, DELETE unhide/withdraw/cancel schedule, PATCH schedule update). Therefore one guard check per authenticated request. Also fixes the legacy double check on a FAILED token (legacy re-verified in `require_principal`; Rust reuses the cached failure). Internal routes (`internal.rs`) never call `verify_bearer`. Caveats: relies on `tokio::task_local!` crossing `Next::run` (same task, no `tokio::spawn` in handlers on this path); NOT VERIFIED — REQUIRES ISOLATED VALIDATION; no test asserts `authz_check_total` increments once.
* **Tenant isolation.** Every handler opens `Db::begin(Tenant::new(org))` with the verified `org_id`; cross-org work (consumer, sweeper, schedule worker, purge, prune, readyz) uses `begin_system(CrossOrgWorker)`. Analytics visibility rules re-read: task analytics = sender or assignee else 404 (`analytics.rs:431-470`), channel analytics = messaging-svc membership check (`:553-563`), project analytics = `authorized_project` predicate else 404 (`:592-625`), overview non-admin row filter + workload restricted to `ta.assignee_id = me` (`:758-762`); matches the legacy docstrings (`tasks_analytics.py:82-130,188-215,303-330,554-600`).
* **Internal token auth** constant-time, fail closed on empty secret (`internal.rs:39`, legacy `shared/internal_auth`).
* **Rate limiting** present (see F-task-04) with the legacy trust model for `X-Forwarded-For` (skip `TRUSTED_PROXY_HOPS` from the right, `middleware.rs:236-253`; unit test pins it). Redis `INCR`+`EXPIRE` is one Lua script (`bliss-redis/src/lib.rs:373-393`), 250 ms timeouts, fails open.
* **Secrets/logging**: prod validators for DATA_* sentinels, DB URL `sslmode=verify-full`, dev KEK only (`config.rs:70-145`). I did not read `.env*`.
* Legacy weaknesses preserved: no `aud` check; outbox plaintext retention (F-task-08); `X-Internal-Token` routes sit behind the public rate limiter keyed by caller IP (telemetry-svc's own address is shared).

### Build-readiness static findings
* All 27 `pub mod` in `src/lib.rs` have a file; `main.rs` bins: `task-svc` only; `[lints] workspace = true`.
* Every external crate used in `src/` and `tests/` is declared in `task-svc/Cargo.toml` (checked axum, base64, bliss_*, reqwest, serde*, sha2, sqlx, tokio, tracing(-subscriber), thiserror, uuid, metrics_exporter_prometheus) and present in `Cargo.lock`. `uuid` features `v4,v7,serde` requested (`Cargo.toml:34`); lock entry lists the needed deps.
* No `unwrap/expect/panic/unreachable` in non-test code (scan of every `src/*.rs` up to its `#[cfg(test)]`), consistent with the workspace clippy denials; `clippy -D warnings` result itself is NOT VERIFIED.
* Rust 2024 let-chains (`if let .. && ..`, e.g. `middleware.rs:146`) require edition 2024 + toolchain 1.100.0 (`Cargo.toml:42-43`, `rust-toolchain.toml`) — consistent on paper only.
* Unchecked axum assumptions the author lists (`MatchedPath` available inside route-layer middleware; matchit priority/backtracking). NOT VERIFIED.
* Dockerfile builds `cargo build --release --locked -p task-svc`, copies `services/task-svc/migrations` to `/migrations` (CWD of Docker context = `Bliss-Work/`), runs as uid 10001, healthcheck binary subcommand. Never built in this tree revision.

### Test & evidence status
| Category | Status |
|---|---|
| unit | Written-never-run (99 in `src/`: calendar, deadline_rules, deferred, validate, middleware, config, create, export, analytics...) |
| integration (PG) | Written-never-run, all `#[ignore]` (postgres, comments, reassign, availability, deadlines, schedules, analytics_export, participants, internal, consumer) via `tests/run-postgres-tests.sh` |
| db / rls | Written-never-run (`tests/postgres.rs` FORCE RLS; comments RLS). Migration-runner FORCE evidence exists for an older bliss-db revision (`evidence/phase0/postgres-suites.txt`) |
| redis | Missing (limiter has an in-process unit test only) |
| kafka | Missing (no broker test; consumer logic tested through PG handler tests only) |
| http (assembled stack) | Missing |
| ws | n/a |
| security | Missing as a category (internal token and cross-org tests exist inside PG tests, unrun) |
| differential / golden / parity runner | Missing for task-svc (tools exist in `rust-services/tools/` but no task-svc fixtures) |
| failure / concurrency | Written-never-run (`deadlines.rs`: four racing sweepers; `reassign.rs`: double click) |
| docker | Missing (image never built at this revision; older image build claimed in docs) |
| CI | Workspace `checks` only, never executed on GitHub |
Evidence date vs source: the only execution evidence is dated 2026-11-17/18 and covers shared crates / the migration runner; every task-svc source file under audit has mtime 2026-11-23 05:33–08:37Z (newer), so none of it transfers.

### Claim verification
| Claim | Verdict | Evidence |
|---|---|---|
| 501 for any `recurrence.deadline` | VERIFIED-IN-SOURCE | `create.rs:386-388`, `deferred.rs:227-236,470,538-543` (also for RELATIVE minutes/hours) |
| `resolve_deadline` RELATIVE+DAYS and FIXED_TIME need the resolver | VERIFIED-IN-SOURCE | `deadline_rules.rs:160-176`; legacy `deadlines.py:89-117` (`_wall_clock_to_utc`, fold=0). RELATIVE MINUTES/HOURS: no zone data needed, result equals legacy (legacy constructs `ZoneInfo(rule.tz)` first which can only fail on an unknown name; creation validated it) |
| any `TimeZoneResolver` implementation wired in `main.rs` | CONTRADICTED (none) | only `UnconfiguredResolver` (`main.rs:113`); see F-task-03 |
| "recurrence maths is not zone-dependent in legacy" | VERIFIED-IN-SOURCE | `schedule_worker.py` `next_occurrence`, `first_occurrence`, `_latest_due_occurrence` use only `timedelta`, `replace`, `.weekday()`, `.date()` on the UTC-aware datetimes read from the DB (no `ZoneInfo` import in that file; `grep ZoneInfo` over `app/` hits only `deadlines.py`, `schemas.py`). The only zone use in the whole service: `deadlines.py:89-117` (resolve) and `schemas.py:55-63,148` (zone-name validation, FIXED_TIME vs start-time check). Rust `calendar.rs:428-560` mirrors them with no zone. The D-T1 packet's "DAILY/WEEKLY/MONTHLY next_run" bullet is therefore wrong, as the doc says. Behavioural note: legacy weekdays/days are UTC, so a local-time series drifts across DST — preserved |
| every legacy route mapped to Rust (analytics x4, export, reassign x2, comments x4, review, availability x3, projects x6, schedules x3) | VERIFIED-IN-SOURCE (registration) | `app.rs:191-281` vs `routes/*.py` decorators; 38 = 38. Per-route behaviour not diffed field by field |
| D-06 rate limits at legacy numbers | VERIFIED-IN-SOURCE (numbers/scope), NOT bucket-compatible | legacy `rate_limit.py` 600/min default + `@limiter.limit` at `tasks_export.py:44` (15), `availability.py:73,107` (60, 60); Rust `middleware.rs:51-67` |
| duplicate bearer verification fixed (one verify per request) | VERIFIED-IN-SOURCE (static) | see Security notes; runtime NOT VERIFIED |
| consumer / outbox / org purge parity | VERIFIED-IN-SOURCE (static) | consumer handlers and SQL identical on read (`consumer.rs:160-370` vs `consumer.py:316-560`); org purge 9 tables same order (`purge.rs:30-40`); outbox lock key and worker constants (`MAX_PUBLISH_ATTEMPTS 600`, `1 MiB`) match `shared/outbox_dlq/outbox_dlq.py:66,71` |
| outbox partitioner is murmur2 (legacy Python) | VERIFIED-IN-SOURCE | Legacy producer is a bare `AIOKafkaProducer(bootstrap_servers, **security, enable_idempotence=True, acks="all")` (`shared/kafka_lazy_producer/kafka_lazy_producer.py:55-66`, no `partitioner=` argument) => aiokafka `DefaultPartitioner` (murmur2 of key bytes, `& 0x7fffffff`, modulo ALL partitions). Rust `main.rs:171-177` sets `Partitioner::Murmur2`; algorithm `bliss-kafka/src/partitioner.rs:50-90` is Kafka's Java `murmur2` (seed `0x9747b28c`, tail handling as Java) with reference-vector unit tests (never run). Key = `outbox.kafka_key` string bytes in both. Default of `KafkaPublisher` remains the Go FNV partitioner (`bliss-outbox-worker/src/lib.rs:74`), so a service that forgets `.partitioner(..)` silently changes partitions |
| `/readyz` 3 s bound, middleware stack present | VERIFIED-IN-SOURCE | `app.rs:289-310`, `main.rs:130-139` (layer order matches legacy: CORS > body size > security headers > request id > principal > rate limit) |

### Owner decisions touching this entry
* **D-T1 (time zones)** — open. Implemented now: SCHEDULED creation, RECURRING without deadline rule, worker for RELATIVE minutes/hours, calendar maths (UTC). Missing: any recurrence deadline on create (501), DAYS/FIXED_TIME resolution in the worker. Impact: F-task-01/02 (feature loss; possible silent occurrence loss if Python-created rule rows exist).
* **D-06 (rate-limit compat)** — open; limiter shipped at legacy numbers (F-task-04). Impact: up to 2x per-caller budget in a mixed rollout, `/tasks/export` (5000-row decrypt) most relevant.
* **D-C1 (chrono)** — open; `calendar.rs` hand-written date arithmetic stands in (720 lines, own unit tests, never run).
* Not on the register but relevant: DATA_KEK_PROVIDER=kms refusal (Q for owner), outbox plaintext purge (F-task-08).

### Audit limitations
No compile/run; `.env*` not read (so production values of `DATA_KEK_PROVIDER`, `TRUSTED_PROXY_HOPS`, `SLOWAPI_STORAGE_URI` unknown); analytics/export/reads/projects/create not diffed field by field against legacy; schedule/recurrence tests in legacy not mapped to Rust cases; no look at `bliss-db`/`bliss-outbox` internals beyond the lock/claim SQL.

---------------------------------------------------------------------------------------------------------------------------------

---

## 13 telemetry-svc

### Classification
**FULLY_IMPLEMENTED_UNVALIDATED** against the legacy tree AS IT IS TODAY (all 10 API routes + 3 ops routes, consumer, sweeper, roller, rollup/prune CLIs, purge), with two caveats that keep it from being a clean pass: only `ROLLUP_TIMEZONE=UTC|Etc/UTC` is accepted (startup refusal, `config.rs:158-165`), and there is no execution evidence of any kind. The "missing" desktop sampler / ingest-token / OTLP-logs functionality is confirmed to be NOT legacy behaviour: it was deliberately removed from legacy on 2026-09-07 (§Claim verification), so its absence from Rust is correct, not a gap.

### Surface inventory
| | Legacy (Python/FastAPI) | Rust |
|---|---|---|
| API routes | 10: `POST /telemetry/beacon`, `POST /telemetry/intervals`, `GET|PUT /telemetry/settings`, `GET /telemetry/members`, `GET /telemetry/members/{id}/timeline`, `.../sessions`, `GET /telemetry/members/{id}/summary`, `GET /telemetry/org/summary`, `GET /telemetry/export` | 10, same paths/methods (`api.rs:242-262`) |
| ops routes | `/healthz`, `/readyz` (3 s), `/metrics` (+ `/docs` `/redoc` `/openapi.json` outside prod) | `/healthz`, `/readyz`, `/metrics` (`main.rs:92-104`); docs routes 404 (documented) |
| ("12 routes" in the docs = 10 API + healthz/readyz) | | |
| Kafka consumer | 1 (group `telemetry-svc`, 5 topics, `latest`, batch 200/250 ms, SQLSTATE 22/23 isolation, `org.deleted` flush-then-purge) | 1 (`consumer.rs`, GROUP/TOPICS/CONTROL_TYPES at `:63-72`, `latest` at `:112`) |
| Producers | none | none |
| Workers | sweeper (60 s), rollup roller (900 s, with meeting-stint pull) | `workers.rs::spawn_sweeper/spawn_roller` |
| CLIs | `python -m app.jobs.rollup [--day/--from/--to]`, `python -m app.jobs.prune [--dry-run]` | `telemetry-svc rollup ...`, `telemetry-svc prune [--dry-run]` (`main.rs:~262-340` (`job()`, prune at 295, rollup at 302)) |
| Migrations | 14 (`0001..0014`) | runs legacy dir unchanged, lock key `taskboard:migrations` (same as legacy `db.py:61`) |
| LOC | app 7,033 py (tests 7,289; 30 top-level modules) | src 11,983 rs (tests 1,275) |
| Workspace/Docker/CI | n/a | workspace member, Dockerfile + `.dockerignore`, `deploy/docker-compose.rust.yml`, `tests/run-{postgres,redis}-tests.sh`; no CI image/PG/Redis job |
| Static tests | n/a | 105 in `src/`, 21 in `tests/` (all PG tests `#[ignore]`) |

### Parity table
| Row | Verdict | Reason |
|---|---|---|
| API / routes | MATCH (registration) / NOT_VERIFIED (behaviour) | 10/10 (`api.rs:242-262`). Pydantic/FastAPI error shapes are re-implemented by hand (`interval_wire.rs`, `validate.rs`) and approximated (documented). HEAD on GET routes answered by axum (legacy 405). |
| business logic | PARTIAL (documented approximations) | derived-id namespaces identical: `intervals.rs:22` = `intervals.py:44` (`0b8f2c6e-...`), `activity.rs:28` = `security_mirror.py:35` (`6f1f5a0e-...`). Interval UUID seed text `"{org}:{user}:{device}:{source}:{client}"` equals legacy `intervals.py:52` for non-null device. Reconcile/anomaly/rollup math NOT diffed here. |
| database / RLS | MATCH (static) | see Security notes and startup RLS list |
| Kafka | MATCH (static) | topics/group/`latest`/batching same as legacy docstring; no DLQ in either |
| Redis | PARTIAL | authz guard + rate-limit store; buckets not slowapi-compatible (D-06) |
| workers / jobs | PARTIAL | written; non-UTC rollup refused; CLI names differ from the Python module commands used by `scripts/telemetry-prune.sh` |
| external integrations | MATCH (static) | task-svc attribution call, auth-svc audit forwards, messaging-svc meeting sync (`meeting_sync.rs`) written; none exercised |
| observability / OTel | PARTIAL | RED metrics, stuck-consumer gauges, `traceparent` propagation gated on `OTEL_EXPORTER_OTLP_ENDPOINT`; no spans, no `http_request_size/response_size` |

### Findings

**F-telem-01** | High | security/data-retention (legacy flaw preserved) | Org purge omits three tables that hold per-person data
* Rust `src/purge.rs:27-40` (12 tables) = legacy `app/org_purge.py:39-58`. Omitted: `meeting_stints` (user_id, call_id, joined/left timestamps, org_id = participant's org), `activity_devices` (user_id, device_id, platform, first/last seen), `activity_ingest_counters` (user_id, per-day accepted/rejected/quota counts) — all created in `migrations/0014_phase8_remediation.sql:15,61,76` with `org_id` and `apply_org_isolation`, none encrypted. The crypto-shred (`org_keys` deletion) therefore protects none of it, and the delete-by-org is the only thing that could remove it.
* Retention does not rescue it: neither legacy `jobs/prune.py` nor Rust `workers.rs:457-500` ever deletes from these tables (prune handles `user_sessions`, `consumed_events`, `beacon_batches`, `client_event_claims`, `activity_sessions`, `activity_intervals` and partitions). So these rows live indefinitely after an organization is deleted. In addition `meeting_sync` can re-insert stints for the deleted org while messaging-svc still serves them (`meeting_sync.py:66-75` / `meeting_sync.rs`).
* Consequence: an erasure/offboarding obligation (see `docs/COMPLIANCE.md`, `docs/TELEMETRY.md` retention statements) is not met for org-deleted tenants; identical in legacy, so no regression, but Rust is the chance to decide. Open as Q-LEGACY-FLAWS. Evidence: read source (both).

**F-telem-02** | Medium | ops/data | `ingest_tokens` table keeps data of a removed feature; stale OTel collector route
* Table + RLS still exist (`0001_init.sql:201`, `0002_rls.sql:111-119`) and the purge still deletes it (`purge.rs:35`), the startup check still requires it FORCE (`main.rs:155`) — correct. Rust adds nothing. Separately `infra/observability/otel-collector.yaml:35-68,124-127` (deployed: `docker-compose.prod.yml:1356-1362`, config last touched 2026-11-05) still exports an "activity" log pipeline to `http://telemetry-svc:8006/telemetry/otlp/logs` with `X-Ingest-Token`; that route does not exist in legacy HEAD nor in Rust (404 JSON in both), and nothing in the repo produces the `blisswork.signal=activity` logs any more. Harmless today; dead config to retire. Evidence: read source + git history.

**F-telem-03** | Medium | build/CI | `tools/dev/audit.sh` will fail: chrono now has direct dependents other than rskafka
* `tools/dev/audit.sh:16-24` requires `chrono`'s only direct dependent to be `rskafka`; `Cargo.lock` has no `rskafka` (`grep -c 'name = "rskafka"'` = 0) and `chrono` is a direct dependency of `telemetry-svc/Cargo.toml:21` and `integrations-svc/Cargo.toml:24`. The CI `checks` job runs `audit.sh` (`.github/workflows/rust-services.yml`), so it exits 1 at that step; the gate text in `deny.toml:13` is equally stale. D-C1 acknowledges the wording is stale (register line 20, "the stale gate is the real defect"). Derived statically; NOT VERIFIED by running `cargo tree`.

**F-telem-04** | Medium | parity | Non-UTC `ROLLUP_TIMEZONE` makes the service refuse to start
* `config.rs:158-165` (only `UTC`/`Etc/UTC`, case-sensitive); legacy default `"UTC"` (`config.py:130`) and used in `intervals.py:326`, `jobs/rollup.py:33,42,120`, `reconcile.py:304,347`, `analytics_dto.py:191-196`, `prune.py:124`, `reconcile_store.py:226-382`. Production value: no `ROLLUP_TIMEZONE` in `docker-compose.prod.yml` (grep), so it is whatever the env files say (not readable under the audit rules) — default UTC if unset. REQUESTS.md Q asks the owner. Also `Z`/`utc` spellings Python might accept are rejected.

**F-telem-05** | Low | parity | Fixed KEK version
* `main.rs:181-185` passes a literal `1` to `DevKekProvider::new`; `DATA_KEK_VERSION` (legacy `config.py:179`, default 1) is ignored (documented in `config.rs:13-16`, but `telemetry-svc-migration.md:128-133` says "every legacy setting is accounted for"). task-svc honours it (`main.rs:97-101`). If production ever bumped `DATA_KEK_VERSION`, new DEK wraps would carry the wrong version label. Production value unknown.

**F-telem-06** | Low | parity | Rate-limit decision recorded; unverified slowapi semantics
* Numbers/scope match legacy (`ratelimit.rs:40-43,57-72` vs `routes/*.py` decorators 120/60/10 and `rate_limit.py` default 600). Route budgets are applied in-handler after validation (`beacon.rs:117`, `api.rs:281`, `analytics.rs:1119`) with the default 600 applied pre-auth in middleware. In-process fallback fails open when its 4096-bucket cap is reached (`ratelimit.rs`, `hit`). Unverified assumptions (REQUESTS.md Q2): (a) decorator replaces default; (b) decorator runs after 401/422; (c) per-route/key buckets; (d) 2xx `Retry-After`.

**F-telem-07** | Low | build | Handler panic is not mapped to the 500 envelope; HEAD on GET answered; `/docs` absent (all documented, `telemetry-svc-migration.md:152-161`).

**F-telem-08** | Medium | test/evidence | No test drives the assembled middleware stack, the rate limiter against Redis in CI, or any differential; all PG/Redis suites are `#[ignore]`-gated and unrun; the startup RLS list has no test (the very bug F-telem-09 shipped in the frozen snapshot).

**F-telem-09** | Info (fixed in working copy) | build | `meeting_sync_state` wrongly required FORCE RLS
* Working copy `main.rs:147-166` (list now omits it, with comment). The frozen snapshot still contains the bug (snapshot `main.rs` line 139). Legacy truth: `migrations/0014_phase8_remediation.sql:34-45` creates `meeting_sync_state` (no `org_id`, "system-owned, read and written under the service's bypass") with NO `apply_org_isolation` / policy. All other listed tables verified to have ENABLE+FORCE in legacy SQL: `activity_events` (0001/0002 + partitions), `user_sessions`, `activity_daily`, `app_usage_daily`, `site_usage_daily`, `ingest_tokens`, `org_keys` (0002 lines 27-129), `activity_sessions` (0005:74), `beacon_batches` (0011:35), `client_event_claims` (0010:15), `activity_intervals` (0013:64), `org_tracking_settings` (0013:86), `meeting_stints`, `activity_devices`, `activity_ingest_counters` (0014:31,72,85) via `apply_org_isolation` (0004:57-93, ENABLE + FORCE). `Db::require_forced_rls` checks `relrowsecurity AND relforcerowsecurity` (`bliss-db/src/pool.rs:101-113`), so the corrected list should pass. Not run.

**F-telem-10** | Info | parity | Orphan legacy tests/infra referencing removed modules (`tests/test_otlp_logs.py`, `tests/integration/test_sessionizer.py`, `tests/test_sessionizer_filtering.py` guarded by `importorskip`; `test_otlp_bridge.py` was already deleted in b2b9d932). Nothing for Rust to port.

### Security & tenant isolation notes
* **Auth**: same `bliss-auth` flow as task-svc (EdDSA, issuer, no `aud`, authz guard with method). The principal middleware pre-verifies and `authenticate()` reuses it (`http_layer.rs:55-62`, `api.rs:344-367`); on a failed pre-verification the handler verifies again (identical to legacy `require_principal`).
* **RLS posture**: all 15 org-bearing tables in the startup check are FORCE RLS in legacy SQL (F-telem-09); background paths (consumer, sweeper, roller, purge, prune, readyz) use `begin_system(CrossOrgWorker)`; request paths use `Tenant`. `consumed_events` and `meeting_sync_state` have no RLS in legacy (by design; the first has no `org_id`). The evidence line "telemetry-svc: 14 migrations applied, 47 RLS policies, all forced" (migration runner against the real SQL) supports that.
* **Fabrication resistance** (client claims bounded, device cap, `source` stored): ported with the legacy constants; not diffed here. Beacon `source` accepts only `web|desktop` (`beacon.rs:620-621` = `schemas.py:91`); org/user always from the token.
* **Data retention/security gaps**: F-telem-01 (purge omissions), `activity_sessions.app_name/domain` plaintext (legacy design, purge covers it), stale `ingest_tokens` hashes.
* **Rate limiting**: user-else-IP key, hop-skipping XFF (`ratelimit.rs` `ip_key`); fail open on store error (legacy).
* **Request-id on 429** correctly uses the inbound header (legacy fidelity; contrast F-task-05).
* **SQL composition**: legacy builds `AT TIME ZONE '{tz}'` with an f-string from config (`jobs/rollup.py:42`, `prune.py:130`) — config-sourced, not user input; Rust accepts only the UTC literal so the point is moot.

### Build-readiness static findings
* All 25 `pub mod` in `src/lib.rs` have a file; manifest vs `use` check clean for axum, base64, bliss_*, chrono, reqwest, serde*, sqlx, tokio, tracing(-subscriber), uuid; `Cargo.lock:3300-3326` edges equal `Cargo.toml`; `uuid` features `serde,v4,v5,v7` (lock entry lists `sha1_smol`, `getrandom`). `new_v5` used at `beacon.rs:434`, `activity.rs:138`, `intervals.rs:463`.
* `chrono` is a direct dependency (D-C1 open; F-telem-03). No `sqlx` `chrono` feature is requested and no `bind(chrono..)` found (timestamps handled as text/SQL), consistent.
* No `unwrap/expect/panic` in non-test code (scan).
* `tests/run-postgres-tests.sh` names `postgres, settings, beacon, analytics, timeline, consumer` — all exist; `run-redis-tests.sh` exists. Never run.
* HTTP layer order (outermost first) CORS > security headers > request id > body cap (413) > principal > rate limit > 404/405 mapper (`http_layer.rs:64-77`) matches legacy `main.py` registration comments; `bliss_http_metrics::instrument` outermost (`main.rs:104`).

### Test & evidence status
| Category | Status |
|---|---|
| unit | Written-never-run (105 in `src/`: trace, ratelimit, http_layer, interval_wire, config, validate, reconcile ...) |
| integration PG | Written-never-run, `#[ignore]` (postgres, settings, beacon, analytics, timeline, consumer) |
| rls | Written-never-run (`tests/postgres.rs`); migration-runner FORCE evidence dated before the current code |
| redis | Written-never-run (limiter test moved into `ratelimit.rs`, `run-redis-tests.sh`) |
| kafka | Missing (consumer test is PG-level only) |
| http (assembled) | Missing — the doc admits it |
| security / differential / golden | Missing |
| failure / concurrency | partial: `tests/consumer.rs` poison-row isolation written, unrun |
| docker / CI | Missing / workspace checks only; audit step expected RED (F-telem-03) |
Earlier compiled slice (intervals ingest, settings read, 60/min limiter; "cargo check, clippy, 5 unit tests, PG/Redis runs passing") is described in `telemetry-svc-migration.md:186-189`; no log of it is in the repo evidence directory and the code has since changed substantially — treat as no evidence.

### Claim verification
| Claim | Verdict | Evidence |
|---|---|---|
| reported startup-check fix: `meeting_sync_state` wrongly required FORCE RLS | VERIFIED-IN-SOURCE | frozen snapshot `main.rs:139` lists it; working copy `main.rs:147-166` omits it with explanation; legacy `0014:34-45` gives it no RLS. Fix post-dates the handoff (working copy mtime 08:23Z, snapshot sha differs) |
| desktop sampler / ingest-token path required vs legacy behaviour | NOT-FOUND in legacy HEAD, and CONFIRMED REMOVED (so nothing to port) | legacy HEAD: only 10 route decorators (`routes/*.py` grep), `app/` has no `agent`, `otlp_bridge`, `otlp_logs`, `sessionizer`; `ingest_tokens` referenced only by `org_purge.py` and DDL. Git: `routes/agent.py` (added fbe20559, 2026-08-13), `routes/otlp_bridge.py`, `otlp_logs.py`, `sessionizer.py` (added a29c78fd, 2026-08-25) were all DELETED by commit `10d17352` "remoing external activity tracking" (2026-09-07), an ancestor of HEAD 63ecf26b (`git merge-base --is-ancestor` true; branch Prod-Sid). That commit (94 files, -8,272 lines) also removed `apps/extension/`, `apps/desktop/src/main/activity-agent.ts`, `packages/app/src/features/{ConnectedAgents,BrowserExtensionProvisioning,DeviceActivitySettings}.tsx` and related policies. In-repo docs say the same: `docs/FEATURE_INVENTORY.md:52` ("apps/extension was removed on 2026-09-07 (commit 10d17352), together with device pairing and the desktop activity agent"), `PHASE_5_DOCUMENTATION_DEPENDENCY_RETIREMENT_REPORT.md (section "Merged record: Documentation closure — dependencies, findings and final consistency audit (Phase 7)"):33` (leftovers: `ingest_tokens`, telemetry `Source` value `extension`). Current clients only call `POST /telemetry/beacon`, `POST /telemetry/intervals`, `GET|PUT /telemetry/settings` (`packages/shared/src/api/client.ts:663,677`); the Windows desktop tracker (`apps/desktop/src/main/activity-tracker.ts`, `activity-outbox.ts`) feeds `/telemetry/intervals`. The only "desktop sampler" surface left is beacon `source:"desktop"` (`schemas.py:91`) and `app.focus`/`os.idle` spans -> `legacy_os` intervals, ported (`beacon.rs`, `intervals.rs`). This resolves owner question Q-TELEM: the production image is built from this tree and the feature is retired. The REQUESTS.md/INVENTORY phrasing "absent in legacy" is true but undersells it; it should say "removed on purpose" |
| 12 routes parity | VERIFIED-IN-SOURCE (registration) | 10 API + healthz/readyz (+metrics) `api.rs:242-262`, `main.rs:92-104` |
| rate limits (default 600, beacon 120, intervals 60, export 10) | VERIFIED-IN-SOURCE (numbers/scope); bucket compat not provided | `ratelimit.rs:40-43,57-72` vs legacy decorators/`rate_limit.py` |
| rollup timezone | VERIFIED-IN-SOURCE: UTC-only, otherwise startup refusal | `config.rs:158-165`; production value not determinable |
| org purge omits `meeting_stints`, `activity_devices`, `activity_ingest_counters` | VERIFIED-IN-SOURCE (legacy and Rust identical) | `org_purge.py:39-58`, `purge.rs:27-40`; not pruned elsewhere either (F-telem-01) |
| consumer parity | VERIFIED-IN-SOURCE (headline settings only) | `consumer.py:44-137` vs `consumer.rs:63-112`; event-to-row mapping (`event_map.py`, `event_mapping.py` vs `event_mapping.rs`) not diffed here |

### Owner decisions touching this entry
* **D-06** open: limiter shipped at legacy numbers (above). **D-C1** open: chrono used directly in 27 places; `audit.sh`/`deny.toml` gate wording stale, CI audit step expected to fail. **D-T1** open: only affects `ROLLUP_TIMEZONE != UTC` (service refuses to start; production value unknown). **Q-TELEM**: answered by the repo itself (feature removed 2026-09-07); the owner should confirm and retire `otel-collector.yaml` activity pipeline, `ingest_tokens`, orphan tests. **Q-LEGACY-FLAWS** (purge omissions): should be decided before cutover because it is a retention/erasure issue (F-telem-01). **Q-OTEL**: tracing spans not exported. No decision currently blocks any of the 10 live routes except D-T1 for non-UTC deployments.

### Audit limitations
No compilation, no DB/Redis/Kafka, `.env*` not read (production `ROLLUP_TIMEZONE`, `DATA_KEK_VERSION`, `DATA_KEK_PROVIDER` unknown). Reconcile/rollup/anomaly/timeline/analytics SQL and the pydantic error-shape reproductions were not diffed line by line; `meeting_sync` re-insert behaviour after org deletion inferred from the legacy design. Git history of the production checkout was read with `git log/show` only.

---

## 14 ws-gateway

### Classification: PARTIALLY_IMPLEMENTED
The gateway-side feature surface is now largely written in source (routes, hello/replay, renewal, presence transitions, signalling, peer push, authz watcher, revoke consumer, broadcast fan-out, ordered per-connection worker). It is classified PARTIAL, not FULLY_IMPLEMENTED, because: (1) the binary hard-refuses `TB_ENV=production` (`R/src/bin/ws-gateway.rs:1269-1275`), so it cannot run in the only environment it is meant to replace; (2) four documented functional gaps remain (Redis Cluster client, HTTP server timeouts, OpenTelemetry, panic recoverer) and I found further ones the docs do not list (no SIGTERM handling F-ws-01, startup fatal/warn differences F-ws-06, missing 1013 close for legacy clients F-ws-07); (3) the working-copy `Cargo.lock` is structurally invalid (F-build-01), so `cargo build --locked` (used by `R/Dockerfile:12` (`cargo build --release --locked`) and CI) cannot succeed; (4) zero execution evidence for any revision of the current source (see Test & evidence).

### Surface inventory
| | Legacy Go (`G`) | Rust (`R`) |
|---|---|---|
| HTTP routes | `/healthz`, `/readyz`, `/metrics`, `/ws`, `/presence`, `/presence/query`, `/turn-credentials`, `/internal/push` (8) | same 8 (`bin/ws-gateway.rs:1216-1238`); `/presence`, `/presence/query`, `/turn-credentials` registered with `any(..)` (method filtered in handler for `/presence/query` only) |
| Middleware | requestID, securityHeaders, recoverer, cors, metrics (`server/server.go:152,194`) | request_id, security_headers, cors, metrics (`1229-1238`); **no recoverer** |
| WS frame types | hello, ping, message.ack, auth.renew, rtc.offer/answer/ice/cancel, typing, call.invite/accept/decline/cancel/end | same set; `_ => {}` ignores the rest (`bin/ws-gateway.rs:748-750`) |
| Kafka consumers | broadcast fan-out (default), session-revoke (`ws-gateway-session-revoke-<nodeId>`) | `fanout.rs` (broadcast, default) and `revoke.rs`; routed mode runs none (`bin:1458-1459`) |
| Kafka producers | `KafkaParker` only (kafka.Hash, RequireAll) | `park::KafkaParker` -> `bliss_kafka::producer::Producer` (kafka-go Hash FNV-1a, acks=all, idempotent) |
| Redis pub/sub | `authz:changed`, `orgsusp:changed` (`shared/authzver/authzver.go:43,48,248-333`) | same channels (`authz_watch.rs:35-36`) |
| LOC | 12,702 non-test + 10,619 test (271 `Test*` funcs) incl. cmd/ | 13,461 total incl. tests; 213 `#[test]/#[tokio::test]` (unit); 2 `#[ignore]` Redis integration tests (`tests/redis.rs:6,92`) |
| Workspace | n/a | member `ws-gateway` in `rust-services/Cargo.toml:29`; bins auto-discovered from `src/bin/*.rs` (no `[[bin]]` stanza needed; names match) |
| Dockerfile / CI | `services/ws-gateway/Dockerfile`; prod compose builds it | `R/Dockerfile` (3 bins, `--locked`); CI `.github/workflows/rust-services.yml` (untracked, workspace-wide `--locked`); non-prod overlay `R/deploy/docker-compose.redrive.yml`; prod compose does NOT reference the Rust image |

### Parity table
| Area | Status | Reason / location |
|---|---|---|
| API/routes | PARTIAL | 8/8 routes present. Body limit: `DefaultBodyLimit::max(8 MiB)` applied to ALL routes (`bin:1227`) so `/presence/query` buffers up to 8 MiB before its own 1 MiB check (`bin:1171`); Go uses `MaxBytesReader(1<<20)` (`presence_http.go:~62`). Push >8 MiB: 413 vs Go 400 (documented). |
| Business logic - hello/replay | MATCH (read) | Redis-read failure: modern client gets `replay.failed{unavailable,retryable,retryAfterMs}`, legacy client keeps socket open, no `replay.done` (`bin:906-923`) == Go `hello.go:88-98` + `replay.go:failReplay(closeLegacy=false)`. Hydrate failure: modern -> `replay.failed`; legacy -> **Go closes with 1013 "replay unavailable"; Rust returns `Err(())` -> `WorkerOut::End` -> `break` with NO close frame** (`bin:941,476-478,763`). See F-ws-07. |
| Business logic - renewal | MATCH (read) | `decide_renewal` (`renew.rs:108-123`) == Go `handleAuthRenew`: identity -> session -> expiry-shorter; authz refusal details `stale_authorization`/`authorization_unavailable` (`renew.rs:127`) exist in `bliss-authz` (`lib.rs:84-86`). Nudge: <=3 per exp, lead floored at 2 pings (`renew.rs:57-87`) == Go `renewNudge`. |
| Business logic - presence transitions | PARTIAL (read) | Batch 200 ms / snapshot TTL 300 ms / grace 5 s present (`presence_service.rs:47-49`); reaches other nodes only via peer push. Not read line-by-line. |
| Signalling / call relay | MATCH (read) | `signalling.rs:~360-480` vs `server/signalframes.go` + `signal/dispatcher.go`: same-org FRESH-presence gate (3 s positive cache), block check (5 s cache, invite uncached, error = unreachable), server-stamped `fromUserId`, `toUserId` cleared, `call.resolved` echo to sender's other devices on accept/decline, `rtc.rate_limited`, `rtc.peer.unreachable{offline}`, same-user/empty-target drops, field-length bounds. |
| Peer push signing | MATCH (read) | role `ws-gateway-peer` (`push.rs:48`); Ed25519 JWT iss `ws-gateway`, aud `["ws-gateway-internal-push"]`, sub=role, jti, iat, exp+30 s, `bh` = base64url SHA-256 of body (`push.rs:~110-135`) == `svcjwt.go:MintPushJWT`; verifier: role = key that verified, sub must equal role, lifetime<=60 s, skew 5 s, body hash constant-time, replay guard 250k fail-closed (`push.rs:~215-330`). Wire compat with Go never exercised. |
| authz_watch | MATCH (read) | Redis pub/sub (NOT Kafka), same channels, same parsers (`rfind(':')`, version>=1; org `:1`/`:0` single char) as `authzver.ParseAnnouncement/ParseOrgAnnouncement`; close only connections with older `av` (== `Hub.CloseUserBelow`), org close only on suspend; reconnect with backoff (Go's `Watch` just returns when the channel closes - Rust is more resilient). |
| Token renewal / expiry | MATCH (read) | ping-tick expiry close "token expired", per-tick `guard.check` close "authorization changed" (`bin:785-804`), `auth.renew` in ordered worker (`bin:487-514`), membership delta presence reconcile. |
| Turn credentials | MATCH (read) | `turn.rs` == `server/turn.go`: `exp:userId`, HMAC-SHA1 base64, ttl 3600, STUN-only degradation, `no-store`; metric `offered/unavailable`. |
| WS auth | MATCH (read, shared lib out of scope) | Bearer header else `?token=` (`bin:1102-1109`) == `presence_http.go:11-18` (token in URL = legacy weakness preserved). Origin: exact scheme+authority, `null`/`file://`/`app://` always, loopback only when configured origin not https, empty Origin rejected (`gateway.rs:335-380`) == `origin.go:isAllowedOrigin`. JWT validation delegated to `bliss-auth` (iss/EdDSA/JWKS) - not audited here. |
| Tenant isolation | MATCH (legacy-equivalent) | No subscribe frame; delivery keyed by `user_id` (Hub), presence keyed by org, signalling gated by same-org presence; `/presence/query` is NOT org-filtered (cross-org online-status oracle for any known user id) - identical to Go (`presence_http.go:~85-92` comment). |
| Frame limits / backpressure | MATCH (read) | read limit 32 KiB (`bin:281-282` == Go coder/websocket default, `relay_fields.go:6`); constants `frames.rs:20-51` == `frames.go:42-101` (ping 256 B, hello 512 B, ack 8 KiB, renew 16 KiB, 250/s burst 500, violation 2/s burst 50, hello 10 s, user hello 0.2/s burst 6, worker queue 32 frames/256 KiB); per-connection queue 64, full => shed (`gateway.rs:7,209-247`) == Go `sendChanCap=64`; write timeout 10 s. |
| Redis / Cluster | GAP (not a current prod regression) | Go: >1 comma-separated `REDIS_URL` => `redis.NewClusterClient` + hash-tagged keys (`store/store.go:93-107`). Rust: refuses at startup (`bin:1244-1250`, `delivery.rs:redis_url_from_env`). **Production uses a single `redis:7.4-alpine` container** (`/home/blisswork/projects/Bliss-Work/Bliss-Work/docker-compose.prod.yml:606-632,695`; REDIS_URL comment `:610`; header note `:88-90` says replicating Redis is a different project; gateway is a singleton `:1215`). So the refusal is a future-scale blocker, not a regression for today's topology. |
| HTTP server timeouts | GAP | Go `ReadHeaderTimeout 10s, Read/Write 15s, Idle 60s` (`cmd/ws-gateway/main.go:~255-275`, `cmd/delivery-svc/main.go:~118-124`). Rust `axum::serve(listener, app)` with none (`bin/ws-gateway.rs:1586`, `bin/delivery-svc.rs:205`). Slowloris exposure on `/internal/push`, `/presence*`, `/readyz` unless Caddy fronts it with its own limits. |
| Observability / OTel | GAP | No `opentelemetry*` crate anywhere in `Cargo.lock`; Go `tracing.Init` + otelhttp (`cmd/ws-gateway/main.go:~50-62,~330-345`) and Kafka header carriers absent. Metrics: ws_*/http_requests_total ported (names spot-checked: all `ws_metrics::`/`metrics::` identifiers used by the bins exist); no `go_*`/`process_*`. |
| Panic recoverer | GAP | none (grep `catch_unwind`/`CatchPanic`: no hits). A panicking background task (fanout, revoke, authz_watch, ack, node_refresh) dies silently; `task.await` results are discarded at shutdown (`bin:1605-1609`). Go: `safego.Go` + `recoverer`. |
| Graceful shutdown | GAP | SIGINT only (`bin:1580-1585`); see F-ws-01. |
| Kafka partitioner | MATCH | Only producer = parker; Go `&kafka.Hash{}` (`durable/park.go:136`) == Rust default `Partitioner::KafkaGoHash` (`bliss-kafka/producer.rs:64`, `partitioner.rs:1-30`), key = eventId else `topic/partition/offset` (`park.rs:98-103`). Rust adds `enable.idempotence=true` (benign). |

### Findings
**F-ws-01 | High | ops | ws-gateway does not handle SIGTERM** - `R/src/bin/ws-gateway.rs:1580-1585` (`tokio::signal::ctrl_c()` only); Go: `signal.NotifyContext(os.Interrupt, SIGTERM)` (`G/cmd/ws-gateway/main.go:~37`). `docker stop`/compose recreate sends SIGTERM; as PID 1 with no handler (Rust image has no init: `R/Dockerfile:27` `ENTRYPOINT ["/app/ws-gateway"]`; prod compose has no `init: true` for ws-gateway) SIGTERM is ignored until SIGKILL after the grace period. Consequence: no close frames to clients, no presence withdrawal (users stay online until the 120 s stale window), `node:<id>` not deleted (30 s TTL), Kafka consumer not left cleanly, final ack drain skipped. delivery-svc DOES handle SIGTERM (`bin/delivery-svc.rs:203-231`) - inconsistent. Evidence: read source.

**F-ws-02 | Medium | security/ops | No HTTP server timeouts** - see parity table. `axum::serve` accepts unbounded header/body read time. Evidence: read source; acknowledged in docs (`ws-gateway-migration.md:339`, INVENTORY 14).

**F-ws-03 | Medium | ops | No panic recoverer / task supervision** - table above; acknowledged.

**F-ws-04 | Medium | parity | Redis Cluster unsupported** - refusal in all three binaries (`bin/ws-gateway.rs:1244-1250`, `delivery.rs:redis_url_from_env`, used by `bin/delivery-svc.rs:96` and `bin/outbox-redrive.rs:101`). Not a regression for current prod (single node, see table). Contradiction with doc: audit finding 9 says the invented `REDIS_CLUSTER_URLS` key was removed from "both binaries" - true for delivery-svc/outbox-redrive, but `bin/ws-gateway.rs:1241` still reads `REDIS_CLUSTER_URLS` first (a variable no legacy code reads; `grep REDIS_CLUSTER_URLS` hits only Rust/docs). Low-risk but it can redirect the Rust gateway to a different Redis than `REDIS_URL` if ever set.

**F-ws-05 | Medium | ops/cutover | Rust gateway refuses to start where prod will run** - `bin/ws-gateway.rs:1269-1275` refuses `TB_ENV` production values (`bliss_config::py::is_production`). Intentional gate; must be removed only after validation (docs agree). Also stricter than Go: a node with `WS_ADVERTISE_ADDR` but no `WS_GATEWAY_PUSH_SIGNING_KEY` and no legacy flag **refuses to start** (`bin:1373-1376`), where Go only logs an error (`cmd/ws-gateway/main.go:checkPushPosture` last-but-one `if`). Prod compose documents `WS_ADVERTISE_ADDR` as set for ws-gateway (`docker-compose.prod.yml:75-77`), so unless signing keys are provisioned the Rust gateway will not boot (arguably safer; behaviour change to record as an owner decision).

**F-ws-06 | Medium | parity | Missing Go startup fatals and extra Rust fatals** - (a) Go exits when `WS_FANOUT_MODE=routed` and no `WS_GATEWAY_PUSH_VERIFY_KEY_DELIVERY_SVC` and not legacy (`checkPushPosture`); Rust only logs info (`bin:1303-1305`), so a routed gateway that rejects every delivery-svc push starts "healthy". (b) Go node registration failure is a warning (`startNodeRegistration`); Rust makes the first `register_node` failure fatal (`bin:1343-1347`) - a Redis blip at boot crashes the pod. (c) `WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH` parsing: Go `strconv.ParseBool`; `env_bool` accepts only `1|true|TRUE` (`bin:1096-1098`) while delivery-svc accepts also `True|t|T` (`bin/delivery-svc.rs:127-130`) - inconsistent between the two Rust binaries. (d) `WS_FANOUT_PARK_AFTER_S=0`: Go and delivery-svc treat 0 as "age rule disabled"; ws-gateway filters `>0` so 0 becomes 900 s (`bin:1477-1481` vs `bin/delivery-svc.rs:158-162`). (e) default `WS_MAX_CONNECTIONS` 12,000 (`bin:1440`) vs Go 50,000 (`G/internal/config/config.go:237`); prod compose comment says 12,000 is the intended deployed value (`docker-compose.prod.yml:1233`) so Rust default equals the intended prod value but silently differs from Go's code default.

**F-ws-07 | Low | parity | Legacy client + failed hydrate: no 1013 close frame** - `bin/ws-gateway.rs:941` returns `Err(())`; caller sends `WorkerOut::End` (`476-478`) which breaks the loop and drops the socket; Go calls `conn.CloseWithReason("replay unavailable")` (`replay.go:failReplay closeLegacy=true`; `hello.go:119`). Old clients see an abnormal closure instead of 1013; their backoff may differ.

**F-ws-08 | Low | security | `/presence/query` cross-org online oracle** - `bin/ws-gateway.rs:1179-1180`; preserved from Go (`presence_http.go` NOTE). Any authenticated user can probe online status of any user id in any org. Legacy weakness preserved, not introduced.

**F-ws-09 | Low | security | Token in query string** - `bin/ws-gateway.rs:1102-1109` (`?token=`), same as Go `extractToken`; tokens land in proxy/access logs. Legacy weakness preserved.

**F-ws-10 | Info | perf | Hub uses one async `Mutex<HashMap>` held while iterating (`gateway.rs:100,191-247,249-283`)** for `deliver_to_user`/`broadcast`/`close_org`; Go uses `RWMutex` with copy-out. `close_org` and `broadcast` are O(all users) under the lock. Not a correctness issue; potential contention at 12k sockets.

**F-ws-11 | Low | ops | Rust image vs prod compose contract** - prod compose healthcheck is `wget -q -O /dev/null http://localhost:8080/readyz` (`docker-compose.prod.yml:1206-1209`) and delivery-svc uses entrypoint `/usr/local/bin/delivery-svc` (`:1276`); the Rust Dockerfile final stage is `debian:trixie-slim` + `ca-certificates libsasl2-2` only (no wget; binaries under `/app/`) (`R/Dockerfile:17-27`). Dropping the Rust image into the prod compose would fail health checks and entrypoint. The bins support none of `wget`; only delivery-svc has a `healthcheck` subcommand (`bin/delivery-svc.rs:54,240`). Cutover work item.

**F-ws-12 | Info | docs** - `ws-gateway-migration.md:116-136` lists `cargo check`/`cargo test`/clippy/docker/container-smoke as PASS ("9 gateway library tests and 5 binary tests"). No artifact exists under `docs/migration/rust/evidence/` (dirs: doc-converter, integrations-svc, phase0, sticky-relay) and the crate now has 213 tests and ~13k lines (most written after); treat as DOC-ONLY and not transferable to the current source. Stale comments: `route_consumer.rs:37-39` says the broadcast consumer "this binary does not implement" (it is in `fanout.rs`); `ws-gateway-migration.md:215` "Broadcast fan-out mode ... not implemented" contradicts the later section (`:233`).

### Security & tenant-isolation notes
- `/internal/push` two-factor (shared token constant-time via `bliss_internal_auth::matches`, then body-bound signed JWT or explicit legacy opt-in) read and consistent with Go; role is derived from the verifying key, never a claim (`push.rs:~215-260`). Replay guard is per-process/per-node (same documented Go limit). Batch authorization by role (`authorize_batch`) not re-read.
- Hub delivery is by user id; there is no cross-user path except `/internal/push` (authenticated) and signalling (same-org presence gate). `broadcast()` filters on connection `org_id` (`gateway.rs:262`).
- Origin allowlist is exact; empty Origin -> 403 (browser-only gateway; non-browser clients without Origin cannot connect, same as Go).
- `unwrap`/`expect`/`panic!` in non-test code of the whole crate: one `expect("inserted above")` (`frames.rs:138`), safe by construction. No `unsafe`.
- JWT/JWKS/authz-guard correctness lives in `bliss-auth`/`bliss-authz` (other auditors). Note: `AuthzGuard::build(&authz_url, ..)` where `authz_url` = `AUTHZ_REDIS_URL` or `REDIS_URL` else **empty string** (`bin:1312-1317`) while the main client defaults to `redis://redis:6379/0` (`bin:1241-1243`) - if neither env var is set the guard is built with an empty URL (behaviour depends on `AuthzGuard::build`; Go `authzver.FromEnv` same env reading). NOT VERIFIED.

### Build-readiness static findings
**F-build-01 | High | build | `rust-services/Cargo.lock` in the working copy is corrupted** - `W/rust-services/Cargo.lock` (mtime 2026-11-23 09:33:22, sha256 `aca12a66...`; the production-checkout lock `/home/blisswork/projects/Bliss-Work/Bliss-Work/rust-services/Cargo.lock` sha `fde785e2...` equals the handoff `SHA256SUMS.txt:129` and has 0 duplicate package entries). In the working copy: 23 `name+version` pairs occur twice (e.g. `base64 0.23.1` at lines 293 and 299 with identical checksum, `thiserror 2.0.21` at 3342/3351, `windows-targets 0.52.6`, `rand 0.10.4`, `syn 3.0.10`, ...); dependents still reference the versions whose package header was overwritten: `ws-gateway` depends on `"base64 0.22.1"` (`Cargo.lock:4143`, 17 other refs) but no `base64 0.22.1` package exists (the original lock has 0.22.1 at line 249 and 0.23.1 at 255), and one package references `"thiserror 1.0.69"` that no longer has an entry. Also hand-added entries (e.g. `auth-svc` block at ~165-208). cargo will reject this lock (duplicate package id / missing dependency) and `--locked` cannot repair it. This blocks `R/Dockerfile:12` (`cargo build --release --locked`) and CI (`rust-services.yml:70-72`) for every workspace member, not only ws-gateway. Evidence: read + diff against production-checkout lock. (Cross-cutting: report to coordinator.)

Other static checks (all by script/grep, not a compiler):
- `lib.rs` declares 28 `pub mod`; `ls src` has exactly 28 matching files; none missing, none undeclared. Bins: `src/bin/{ws-gateway,delivery-svc,outbox-redrive}.rs` all present; Dockerfile `--bin` names match.
- Every `use crate::x::{..}` / `use ws_gateway::x::{..}` item and every inline `ws_gateway::x::y` / `crate::x::y` path (72 distinct) resolves to a `pub` item in the target module (script `scratchpad/chk06.py`, 0 misses). All `ws_metrics::*`, `metrics::*` (`m::`), `renew::*`, `frames::*`, `presence_store::*` identifiers used by the bins exist as `pub`.
- External shared-crate references exist: `bliss_auth::resilience::random_fraction`, `bliss_config::py::is_production`, `bliss_http_metrics::go::{instrument,builder}`, `bliss_internal_auth::{HEADER,matches}`, `bliss_kafka::{consumer::{Consumer::with_offset_reset,recv_batch,commit_offset},producer::{Producer::client_id,publish},stuck::StuckTracker,security}`, `bliss_redis::{Redis::open_with_tls,subscribe,replay_outbox,presence_*,append_outbox_pipeline,zrangebyscore_pipeline,get_pipeline,TlsOptions}`; `Authenticator.guard` is `pub`.
- Duplicate/conflicting definitions across the concurrent-session split: none found (single definition of `Job` per module: `retrier::Job` and `router::Job` are distinct types imported separately; `node_key` exists in both `peer.rs:81` and `bin/ws-gateway.rs:1064` with identical bodies - harmless duplication).
- Cargo.toml deps vs usage: `axum 0.8` (ws/json/http1/tokio; `middleware` default), `base64 "0.22"` (lock mismatch above), `ring 0.17`, `url 2`, `futures-util`, `uuid{v4}`, `serde_json{raw_value}` (required by `RawValue`, present), clap (workspace derive), `tracing-subscriber{env-filter,json}` (both used). `serde` workspace has only `derive` (no `rc`) - handled by `pushclient.rs:35` custom serializer, the only `Arc<RawValue>` serialization.
- Edition 2024 `let ... && let` chains used (e.g. `bin/ws-gateway.rs:208-209,1038-1039`, `pushclient`...) require the workspace `rust-version = "1.100"` (`rust-services/Cargo.toml:43`) - unusual value; confirm toolchain pin (`rust-toolchain.toml`) on the dev host.
- NOT VERIFIED: trait-bound/lifetime correctness of the async-fn-in-trait uses (`PresenceChecker`, `BlockChecker`, `Deliverer`, `RetryHandler`, `SessionCloser`), `redis` 1.x API in `open_with_tls`, ring API signatures; none compiled.

### Test & evidence status
| Category | Status |
|---|---|
| unit | Written-never-run for current source (213 tests; frames 21, signalling 17, contract 18, renew 14, presence_service 13, router 13, push 10, peer 10, ...) |
| integration (Redis) | Written-never-run: `tests/redis.rs` 2 `#[ignore]` tests + `tests/run-redis-tests.sh` (uses docker; not run by me). Doc claims 1/1 PASS for an older revision, no artifact |
| http / ws | Written-never-run: `bin/ws-gateway.rs` tests (8 `#[tokio::test]`, local JWKS + tokio-tungstenite). Doc claims "5 binary tests passed" for an older revision, no artifact |
| db / rls | n/a (no DB) |
| kafka | Missing (no broker test for fanout/revoke/route consumers) |
| security | Partial unit tests (push.rs replay/downgrade, origin) never run |
| differential Go/Rust | Missing (doc admits none) |
| failure/concurrency/docker/CI | Missing; CI workflow untracked and workspace-wide; docker build claim in docs has no artifact |
Evidence dirs searched: `docs/migration/rust/evidence/{doc-converter,integrations-svc,phase0,sticky-relay}` - none mentions ws-gateway/delivery/redrive. Source mtimes: bin and most modules stamped 2026-11-23 05:33:25 (freeze copy time), router/park/contract/metrics/pushclient/fanout/delivery/route_consumer 08:17-08:19, Cargo.lock 09:33. Any older run predates all of these.

### Claim verification (task list)
| Claim | Verdict | Evidence |
|---|---|---|
| Replay Redis-read failure semantics | VERIFIED-IN-SOURCE (+1 deviation F-ws-07 for hydrate) | `bin:906-923` vs Go `hello.go:88-98`, `replay.go:123-135` |
| Redis Cluster: legacy uses cluster client? | VERIFIED | Go `store/store.go:93-107`; Rust refusal `bin:1244-1250`; prod single-node `docker-compose.prod.yml:606-632`; refusal NOT a current-prod regression |
| HTTP server timeouts | NOT-FOUND (gap) | `bin:1586`, `delivery-svc.rs:205` |
| OpenTelemetry | NOT-FOUND (gap) | no otel crate in lock; Go `tracing.Init` |
| Panic recoverer | NOT-FOUND (gap) | |
| Signalling / call relay | VERIFIED-IN-SOURCE | `signalling.rs`, Go `signalframes.go`/`dispatcher.go` |
| Peer push signing | VERIFIED-IN-SOURCE (wire parity by reading only) | `push.rs`, `peer.rs`, `svcjwt.go` |
| authz_watch = Redis pub/sub | VERIFIED-IN-SOURCE (docs correct; brief's "Kafka" is wrong) | `authz_watch.rs:35-36,116-170`, `authzver.go:43,48,248-333` |
| Token renewal | VERIFIED-IN-SOURCE | `renew.rs`, `bin:487-514,785-811` |
| Presence transitions | PARTIALLY VERIFIED (structure/constants only) | `presence_service.rs:35-49` |
| Turn credentials | VERIFIED-IN-SOURCE | `turn.rs`, `turn.go` |
| WS auth: token in query, origin, tenant isolation | VERIFIED-IN-SOURCE (legacy weaknesses preserved) | see notes |
| Frame limits / backpressure | VERIFIED-IN-SOURCE | `frames.rs:20-51`, `gateway.rs:7` |
| Kafka producers' partitioner | VERIFIED (kafka-go Hash both sides) | `park.go:136`, `producer.rs:64`, `partitioner.rs` |

### Owner decisions touching this entry
Not read in full (OWNER_DECISIONS_REGISTER.md not opened); items surfaced by the source that need an owner decision: remove production refusal (`bin:1269`), whether refusing to boot without a push signing key when advertising an address is acceptable (F-ws-05), Redis Cluster client (D-I?/REQUESTS.md #2), OTel (D-I8 per docs), HTTP timeouts/recoverer design. Impact: none can be closed by source reading; gateway stays non-deployable until compile + differential + these.

---------------------------------------------------------------------------------------------------

---

## 15 delivery-svc

### Classification: FULLY_IMPLEMENTED_UNVALIDATED
Every Go `cmd/delivery-svc` + `internal/{router,durable,push,contract}` path is ported in `router.rs`, `route_consumer.rs`, `park.rs`, `pushclient.rs`, `contract.rs`, `delivery.rs`, `bin/delivery-svc.rs` (routed path), and broadcast fan-out lives in `fanout.rs`/`retrier.rs`/`commit_tracker.rs` (used by the gateway bin). I found no missing Go behaviour on the routed path beyond the documented open items; but: never compiled (Cargo.lock invalid, F-build-01), never run, no Go/Rust differential, and several operational deviations below. "Independent audit done" in INVENTORY is a source-reading audit, not a validation.

### Surface inventory
Legacy: `cmd/delivery-svc/main.go` (186 lines) + router (~1,100 incl. tests), durable, push, store/outbox. Rust: `bin/delivery-svc.rs` (250), `delivery.rs` (159), `router.rs` (793), `route_consumer.rs` (450), `park.rs` (334), `pushclient.rs` (190), `contract.rs` (661), `metrics.rs` (152), `ws_metrics.rs` (315, shared recorder). HTTP: `/healthz`, `/readyz`, `/metrics` (3/3). Consumers: 1 (`delivery-svc` group, 5 topics `contract.rs:FANOUT_TOPICS` == Go). Producers: 1 (parker). Redis: `outbox:user:<id>` ZADD/ZREMRANGEBYRANK 0 -101/EXPIRE 86400 in 500-recipient pipelines x4, `presence:u:<id>` ZRANGEBYSCORE now-120 s, `node:<id>` GET. No DB. Dockerfile: shared (`R/Dockerfile`); compose: non-prod overlay `R/deploy/docker-compose.redrive.yml`; prod compose has a `routed`-profile Go delivery-svc (`docker-compose.prod.yml:1264-1295`).

### Parity table
| Area | Status | Reason |
|---|---|---|
| API/routes | PARTIAL | 3/3 routes; no HTTP timeouts (Go 10/15/15/60 s); `/readyz` 3 s ping, plain text OK (`bin/delivery-svc.rs:25-31`) |
| Business logic | MATCH (read) | recipients table identical to `contract.go` (read side by side: `contract.rs:~150-215` vs `contract.go:60-130`); `delivery_payload` byte-compat logic OK (see Claims); compact 33-byte record; score from `occurredAt` else wall clock |
| Database/RLS | n/a | |
| Kafka | PARTIAL | group `delivery-svc`, `latest` for new group, manual commit after durable, serial records (`route_consumer.rs:~134-410`); Go heartbeats independently of processing, Rust consumer must keep polling: >5 min Redis outage => group eviction (finding 19, OPEN, confirmed: `bliss-kafka/consumer.rs:57-72` sets only `session.timeout.ms`, no `max.poll.interval.ms`). Commit via `CommitMode::Async`, errors only logged. Any `recv()` error ends the connection and rebuilds the consumer after 1 s (Go's reader retries in place). |
| Redis | PARTIAL | commands identical to Go `AppendOutboxMulti` (`bliss-redis/lib.rs:403-436`); `ignore_errors` pipeline attributes failures per recipient; no cluster; **Redis TLS options ignored** (F-del-02) |
| Workers/jobs | MATCH (read) | per-node push queues 128/256 workers/30 s idle/3 attempts; stuck gauge ticker; 5 s attempt timeouts; give-up lookups after 30 s |
| External integrations | MATCH (read) | signed push to `/internal/push` (`pushclient.rs`); status!=200 => error; unreadable 200 body => all accepted (as Go) |
| Observability/OTel | PARTIAL | tracing subscriber now installed (`bin/delivery-svc.rs:85-90`); metrics names ported; no OTel spans/traceparent; no Go runtime collectors |

### The seven findings the audit file leaves not-fixed (`ws-gateway-migration.md` (section "Merged record: delivery-svc / outbox-redrive independent audit (inventory entries 15 and 16)"))
The file labels **6 as "open"** (19, 20, 21, 22, 23, 26), **1 "accepted"** (24) and 1 "inherited, not changed" (25); INVENTORY_16 (`MIGRATION_STATUS.md (section "Merged record: Inventory completion matrix (16 entries)"):27,127`) rolls 24 into "7 open/accepted". Status from source:
| # | Doc status | Source verdict |
|---|---|---|
| 19 consumer leaves group after >5 min outage (`max.poll.interval.ms`) | open | CONFIRMED OPEN - `bliss-kafka/src/consumer.rs:57-72` has no override knob; `route_consumer.rs:30-33` documents it |
| 20 refusal classification only WRONGTYPE | open | CONFIRMED OPEN - `bliss-redis/src/lib.rs:45-48` (`wrongtype`/`wrong kind of value` only) vs Go `durable/classify.go:44-66` (also generic `ERR `) |
| 21 no OTel consumer spans/trace propagation | open | CONFIRMED OPEN - `ReceivedMessage::w3c_traceparent` exists in shared crate (`consumer.rs:32`) but unused by `route_consumer.rs`/`fanout.rs` |
| 22 no HTTP timeouts / Go runtime collectors on health listener | open | CONFIRMED OPEN - `bin/delivery-svc.rs:205` |
| 23 `kafka_consumer_oldest_inflight_event_age_seconds` only moves on fetch/commit | open | CONFIRMED OPEN - `bliss-kafka/stuck.rs:76-112`; route consumer refreshes it per record (`route_consumer.rs:338`) but not on a timer |
| 24 case-sensitive JSON keys / top-level `null` | accepted | accepted deviation; `contract.rs:Event` has exact-case `rename` |
| 25 per-node batch carries a payload copy per recipient, 8 MiB/50k cap | inherited | `router.rs:group_by_node` (Arc-shared payload in memory, serialized per delivery) - unchanged |
| 26 `deploy/docker-compose.redrive.yml` lacks signing key / legacy flag | open | **STALE - actually fixed in source**: `R/deploy/docker-compose.redrive.yml` delivery-svc env now sets `WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH: "true"` with an explicit comment referencing finding 26. The audit table was not updated. (`ws-gateway` overlay service also sets it.) |
So true not-fixed set from source = 19, 20, 21, 22, 23 (open) + 24 (accepted) + 25 (inherited); 26 is closed.

### Verification of the "fixed" claims (doc says 20 fixed; table has 19 labelled `fixed`: 1-18 and 27 - the "20" in INVENTORY_16:127 and the task is off by one)
| # | Claim | Verdict | Evidence |
|---|---|---|---|
| 1 | tracing subscriber installed in delivery-svc bin | VERIFIED-IN-SOURCE | `bin/delivery-svc.rs:85-90` (`fmt().json().with_env_filter(log_filter(LOG_LEVEL))`, `try_init().ok()`; `tracing-subscriber` has `env-filter`,`json` features `Cargo.toml:30`). Note `EnvFilter::try_from_default_env` means `RUST_LOG` overrides `LOG_LEVEL` |
| 2 | stuck gauge computed on a 1 s ticker, first-failure CAS | VERIFIED | `route_consumer.rs:123-131,495-510` (`compare_exchange(0, since)`, ticker in `spawn`) |
| 3 | `on_commit` no longer per record | VERIFIED | `route_consumer.rs:338,348` (`on_batch_fetched(&batch[index+1..])`, `on_commit` once per batch) |
| 4 | outbox member byte-compat with Go | VERIFIED-IN-SOURCE (logic), NOT executed | `contract.rs:191-262` vs `contract/payload.go:61-83`: keys via `BTreeMap<String, Box<RawValue>>` = byte-order sort == Go's sorted map keys; key re-encoded by `serde_json::to_string` then `go_compact` (escapes `<>&`, U+2028/9 -> `<` etc. lower-case hex as Go); values: `RawValue::get()` verbatim then whitespace stripped outside strings + HTML-escape == `json.Compact(escape=true)`; no `members` => original bytes returned; non-object/invalid => original bytes; duplicate keys last-wins in both. Control chars <0x20 in keys: serde emits `\b \f \n \r \t \u00XX`, Go >=1.22 same. Residual risk: lone-surrogate escapes in `RawValue` validation; never differential-tested |
| 5 | serde `rc` feature / `Arc<RawValue>` | VERIFIED-IN-SOURCE | `pushclient.rs:26-37` `serialize_with`; `rc` still not enabled anywhere (`rust-services/Cargo.toml:serde` = derive only); `raw_value` enabled in `ws-gateway/Cargo.toml:29`; sole `Arc<RawValue>` serialized type. Compile unverified |
| 6 | invalid base64 never written as empty member | VERIFIED-IN-SOURCE | see Entry 16 trace |
| 7 | `-apply`/`-max`/`-topic` flag form | VERIFIED-IN-SOURCE (+gap) | `bin/outbox-redrive.rs:50-63` `normalize_args` + unit test `:73-79`. Gap: `-apply=true`/`-apply=false` (Go bool flag accepts) becomes `--apply=true`, which clap's `SetTrue` rejects; `-help`/`-h` unaffected |
| 8 | mistyped `-topic` exits non-zero | VERIFIED-IN-SOURCE | `bin/outbox-redrive.rs:125-136` (`fetch_metadata` error => exit 2; topic absent => exit 2; `topic_metadata.error()` => exit 2). Zero partitions with no error => exit 0 (== Go). Relies on librdkafka not auto-creating topics for the consumer (default false) - NOT VERIFIED against broker |
| 9 | invented `REDIS_CLUSTER_URLS` removed | PARTIAL | removed in delivery-svc/outbox-redrive (`delivery.rs:redis_url_from_env`), **still read first in ws-gateway** (`bin/ws-gateway.rs:1241`) - F-ws-04 |
| 10 | topic check aborts only on Unknown topic | VERIFIED | `delivery.rs:check_park_topic` (`UnknownTopicOrPartition` or zero partitions => Missing; other errors => Unverified/warn) == `park.go:130-157` |
| 11 | `/readyz` 3 s ping plain text; startup ping warn; protocol logged | VERIFIED | `bin/delivery-svc.rs:25-31,114,144-148` |
| 12 | `ws_redis_op_duration_seconds{purpose}` pre-created | VERIFIED-IN-SOURCE | `metrics.rs:104-112` |
| 13 | partial pipeline failure counted not-ok | VERIFIED | `router.rs:424-428` |
| 14 | AddrCache prune then drop-all | VERIFIED | `router.rs:AddrCache::put` |
| 15 | `null` member element -> `""` | VERIFIED | `contract.rs:54-58` |
| 16 | commit pacing 1 s | VERIFIED | `route_consumer.rs:COMMIT_INTERVAL`, `flush_commits` |
| 17 | broadcast consumer reconnects after Kafka error | VERIFIED-IN-SOURCE | `fanout.rs:482-575` per-connection `stop_tx/stop_rx`; tasks awaited after signal; `spawn` loop sleeps 1 s and rebuilds consumer (`:445-478`). Never run |
| 18 | persist vs park timeouts separated | VERIFIED | `fanout.rs:380-392` (5 s on persist only), Retrier attempt timeout = 5 s + 15 s + 5 s (`:490-496`) |
| 27 | tests/redis.rs pipelined-path test | VERIFIED exists, never run | `tests/redis.rs:91-146` `#[ignore]` |

### Findings
**F-del-01 | Info | ops | Shutdown behaviour is correct but unbounded** - delivery-svc handles SIGTERM (`bin/delivery-svc.rs:203-231`, contrast F-ws-01) but awaits the consumer task with no overall deadline (`:211`); a record in the `persist()` retry loop exits via `wait_for(shutdown)` and a hung Redis call is bounded by the 5 s attempt timeout, so shutdown is ~5 s worst case in practice. Compose grace period is the docker default 10 s. Evidence: read.

**F-del-02 | Medium | parity/ops | delivery-svc and outbox-redrive ignore `REDIS_CA_CERT` / `REDIS_TLS_SKIP_VERIFY`** - they call `Redis::open(config)` (`bin/delivery-svc.rs:104`, `bin/outbox-redrive.rs:109`), only the gateway uses `Redis::open_with_tls` (`bin/ws-gateway.rs:1252-1262`). Go `store.New` applies both to every binary (`G/internal/store/store.go:~50-85`). Current prod Redis is plain `redis://` with `requirepass` (`docker-compose.prod.yml:606-632`, TLS flags commented out `:684-693`) so not live-impacting today; a `rediss://` + private CA deployment would fail delivery-svc/redrive only. The audit doc does not mention it.

**F-del-03 | Low | parity | Parker blocks async workers** - `bliss_kafka::producer::Producer::partitions()` calls `fetch_metadata` (blocking librdkafka call, up to 10 s) inside an `async fn` on every `publish` (`bliss-kafka/producer.rs:112-135,143`), and parking runs inside the single serial consumer task; while parking, one tokio worker thread is blocked. Rare path (parking only), but combined with the serial consumer it can stall a worker for 10 s. `check_park_topic` correctly uses `spawn_blocking` (`delivery.rs:~95`).

**F-del-04 | Low | parity | `parkedAt` precision** - ms RFC3339 vs Go nanoseconds (documented in audit "verified equal" as valid RFC 3339). Readers in Go accept both.

**F-del-05 | Low | ops | Commit semantics** - `commit_offset` is `CommitMode::Async` with only enqueue errors surfaced (`bliss-kafka/consumer.rs:140-152`); a failed async commit is invisible. Consequence bounded to re-reads (idempotent). Go `CommitMessages` is also asynchronous-ish (CommitInterval). Info.

**F-del-06 | Low | docs** - ws-gateway-migration.md (section "Merged record: delivery-svc / outbox-redrive independent audit (inventory entries 15 and 16)") #26 status stale (fixed in `deploy/docker-compose.redrive.yml`), "20 fixed" count off by one, `route_consumer.rs` header says broadcast not implemented (it is, `fanout.rs`). `ws-gateway-migration.md` "ws_route_stuck_seconds is updated on each retry" (line 217) contradicts finding 2 (fixed).

### Security notes
Push client signs over the exact bytes (`pushclient.rs:107-124`), fresh JWT per request; refuses to start without `WS_GATEWAY_PUSH_SIGNING_KEY` unless legacy flag (`bin/delivery-svc.rs:115-142`) == Go `main.go:94-103`. Internal token required non-empty. No secret logging seen (token/keys never in `tracing` fields). Reqwest uses rustls with native roots; no SSRF surface (addresses come from Redis `node:<id>` registry written by gateways - a compromised Redis writer could point pushes anywhere, same as Go; payload is signed + token-authenticated so the receiver is trusted by token). Legacy-auth fallback explicitly opt-in.

### Build-readiness
See F-build-01 (lock). `bin/delivery-svc.rs` locals named `metrics` coexist with the `metrics` crate (`metrics::gauge!` resolves in the type namespace; OK). Imports resolve (script).

### Test & evidence
Unit tests in router (13), park (8), pushclient (3), contract (18), delivery (2), route_consumer (2), fanout (5), retrier (2), commit_tracker (5): Written-never-run. Kafka/rebalance/outage/parking: Missing. Redis pipeline partial-failure: Written-never-run (`tests/redis.rs`). Differential vs Go: Missing. No artifact in `docs/migration/rust/evidence/`.

### Owner decisions
Cluster client, OTel (D-I8), Kafka consumer knob for `max.poll.interval.ms` (REQUESTS.md #1), `is_rejected` classification (REQUESTS.md #3). Impact: dual-run with Go delivery-svc remains unproven (byte-compat claim #4 never executed); until then run Rust in a separate consumer group/Redis namespace only.

---------------------------------------------------------------------------------------------------

---

## 16 outbox-redrive

### Classification: FULLY_IMPLEMENTED_UNVALIDATED
`R/src/bin/outbox-redrive.rs` + `redrive.rs` + `park.rs::decode` reproduce Go `cmd/outbox-redrive` + `durable/redrive.go`/`park.go:Decode` for every branch I traced, and the invalid-base64 data-integrity defect is genuinely closed in source. Never compiled/run; Redis/Kafka behaviour unverified.

### Surface inventory
Legacy: `cmd/outbox-redrive/main.go` (92) + `durable/redrive.go` (216). Rust: `bin/outbox-redrive.rs` (216), `redrive.rs` (137), `park.rs` (decode/encode, 334). One CLI, flags `-apply`, `-max N`, `-topic X`. No routes, no workers. Dockerfile/overlay: `R/Dockerfile` (`/app/outbox-redrive`), `deploy/docker-compose.redrive.yml` service `ws-outbox-redrive`.

### Parity table
| Area | Status | Reason |
|---|---|---|
| CLI | MATCH (+1 gap) | `-apply`, `-max`, `-topic` normalised (`:50-63`); `-apply=true` form unsupported (F-red-01); SIGTERM not handled (only `ctrl_c`, `:163`) vs Go SIGINT+SIGTERM |
| Business logic | MATCH (read) | classify: undecodable / expired (`> 24 h` of `scoreMs`, recipients still counted) / live (`redrive.rs:33-42`) == `redrive.go:80-110`; chunk 500; `would_write` in dry run (`redrive.rs:59-70`) == `main.go:75-82`; `--max` checked before reading (`:161`) == Go |
| Redis | MATCH | per recipient `ZADD key score raw`, `ZREMRANGEBYRANK key 0 -101`, `EXPIRE key 86400` in one non-transactional pipeline per chunk (`bliss-redis/lib.rs:403-436`) == `AppendOutboxMulti`; key `outbox:user:<id>` (unclustered only) |
| Kafka | MATCH | reads each partition from low watermark to the end offset observed at start, assign (no group join), `enable.auto.commit=false`, never commits/produces (`:114-169`) == `KafkaSource` (`redrive.go:130-205`); `group.id=outbox-redrive` is set but unused with `assign` |
| Exit codes | MATCH | 0 ok; 1 write failures or read error/interrupt; 2 config/topic/Kafka-metadata/Redis-open errors (`:42-45,207-215`) == Go 0/1/2 |
| Observability | MATCH | stats line identical; JSON tracing subscriber initialised (`:85`), default level info |

### Empty-entry protection - exact trace (the key claim)
Write path = only `Disposition::Live(record)` branch (`bin/outbox-redrive.rs:181-201`). `Live` is produced only by `redrive::classify` (`redrive.rs:33-42`), which first calls `park::decode(value)` (`park.rs:119-136`):
1. `serde_json::from_slice::<Record>` fails (not JSON, wrong types, `null` for `recipients`/`outbox`) -> `Err` -> `Undecodable` (counted, nothing written, left in topic). Payload-less tombstone: `payload().unwrap_or_default()` -> empty slice -> JSON error -> `Undecodable`.
2. `v != 1` -> `UnsupportedVersion` -> `Undecodable`.
3. `recipients.is_empty() || outbox.is_empty()` -> `Empty` -> `Undecodable`.
4. `STANDARD.decode(record.outbox)`: `Err` (invalid base64, bad padding, embedded newline, non-canonical trailing bits) -> `Encode("... not base64")` -> `Undecodable`; `Ok(bytes)` with `bytes.is_empty()` -> `Empty` -> `Undecodable`; only `Ok(non-empty)` passes (`park.rs:130-134`).
5. `age > 24 h` -> `Expired` (no write; recipients counted).
6. Otherwise `Live(record)`; `record.outbox_bytes()` re-decodes the SAME string with `unwrap_or_default()` (`park.rs:85-89`) - cannot fail after step 4 (identical input, deterministic), so the `unwrap_or_default` fallback to an empty `Vec` is unreachable on this path. It remains a latent footgun: any future caller using `outbox_bytes()` without `decode` would write empty members (the only other caller is the unit test `park.rs:251`).
Every error branch of the write itself: `append_outbox_pipeline` `Ok(per_key)` -> per-recipient failure counted into `stats.failed` (`:194-198`); `Err(_)` (pipeline/connection/timeout/short reply) -> whole chunk counted failed (`:199`); both lead to exit 1 ("run again"); the `Err` case may have partially written (idempotent ZADD, safe). Empty recipient id strings inside a valid record are NOT filtered (would write key `outbox:user:`), identical to Go (`Decode` does not check recipient content).
Go divergence in strictness only: Go `[]byte` JSON decoding ignores `\r\n` in base64 and accepts non-canonical trailing bits; Rust `STANDARD` rejects both => some Go-decodable (never Go-written) records would be `Undecodable` in Rust (kept in topic, safe direction).
Dry-run default: `apply: bool` default false (`:26-27`); in dry run the Redis client is created lazily and **no Redis command is issued** (`:185-188` `continue` before the pipeline), no Kafka commit/produce; `Redis::open` does not connect (not verified in `bliss-redis`; Go also builds the client without pinging). Apply: pipelined writes as above, no deletes, no commits.
Redis commands issued with `--apply`: per recipient `ZADD outbox:user:<id> <score_ms> <raw>`, `ZREMRANGEBYRANK outbox:user:<id> 0 -101`, `EXPIRE outbox:user:<id> 86400`.

### Findings
**F-red-01 | Low | parity | `-apply=true`/`-apply=false` not supported** - `bin/outbox-redrive.rs:50-63` rewrites to `--apply=true`, rejected by clap `SetTrue`; Go bool flags accept `-apply=true`. Runbook form `-apply` works. Evidence: read.
**F-red-02 | Low | ops | SIGTERM not handled; interruption reports exit 1** - `tokio::signal::ctrl_c()` only (`:163`); Go handles SIGTERM. A killed tool under `docker stop` is simply killed (no data risk: idempotent writes).
**F-red-03 | Low | data | `Record::outbox_bytes()` swallows decode errors** (`park.rs:85-89`) - safe today only because `classify` precedes it. Recommend replacing with a `Result` or storing decoded bytes. Evidence: read.
**F-red-04 | Medium | parity | `REDIS_CA_CERT`/`REDIS_TLS_SKIP_VERIFY` ignored** (`bin/outbox-redrive.rs:109`), see F-del-02.
**F-red-05 | Low | ops | Read errors abort the whole run** - any `recv()` error (including transient transport errors librdkafka would retry internally) => exit 1 with partial stats (`:166`); rerunnable. A partition whose final offset is a deleted/compacted/control record never reaches `end-1` => 30 s timeout then exit 1 (`:164-167`); Go would block until killed. Info.
**F-red-06 | Info | docs** - `ws-gateway-migration.md:311-315` and audit say "no missing functionality" - agrees with my trace except items above.

### Security notes
Reads only the configured topic; writes only user-supplied recipient ids from parked records into `outbox:user:<id>` keys. A malicious/corrupt parked record can cause writes for arbitrary user ids (including other tenants) - same trust model as Go (topic is internal, ACL'd by Kafka). Payload bytes are opaque and capped by Kafka message size (<=900 KiB at park time, `park.rs:35`); replay hydrates/validates on the client side.

### Build-readiness
`use ws_gateway::{delivery::park_topic_from_env, redrive::{...}, router::{Keys, OUTBOX_MAX_ENTRIES, OUTBOX_TTL_SECONDS}}` all `pub` and present. `rdkafka` APIs used: `fetch_metadata`, `fetch_watermarks`, `assign`, `recv`, `topic_metadata.error()`, `TopicPartitionList::add_partition_offset` (standard). `tracing_subscriber::fmt().json().try_init()` OK (json feature). F-build-01 applies.

### Test & evidence
Unit: `redrive.rs` 4 tests (classify/report), `park.rs` decode refusal tests incl. invalid base64 (`park.rs:290`), `normalize_args` test. Written-never-run. Integration (real Kafka + Redis redrive, crash recovery, replay order): Missing. Dry-run/apply against real topic: Missing. No artifacts.

### Claim verification
| Claim | Verdict |
|---|---|
| invalid base64 never writes an empty outbox entry | VERIFIED-IN-SOURCE (trace above) |
| dry-run default; apply semantics; exit codes | VERIFIED-IN-SOURCE |
| `-apply` flag form | VERIFIED (except `=true`) |
| `-topic` mistyped exits non-zero | VERIFIED-IN-SOURCE (broker behaviour NOT VERIFIED) |
| Redis commands | `ZADD`, `ZREMRANGEBYRANK 0 -101`, `EXPIRE 86400` per recipient |

---------------------------------------------------------------------------------------------------

---


# Cross-cutting notes recorded by the per-entry auditors

## 0. Cross-cutting findings (affect all four entries)

### F-X-01 | Critical | build | Cargo.lock is internally corrupt; every `cargo build --locked` (all four Dockerfiles, CI) will fail
- Location: rust-services/Cargo.lock (mtime 2026-11-23 09:33:22, the last edit in the tree). Examples: nix 0.32.0 at :1844 and :1856; syn 3.0.10 at :3227 and :3238; thiserror 2.0.21 at :3342 and :3351. doc-converter dependency `"nix 0.30.1"` at :852.
- What is wrong:
  - 23 (name,version) pairs appear as duplicate `[[package]]` entries: base64 0.23.1, cpufeatures 0.3.1, foldhash 0.2.0, getrandom 0.4.3, hashbrown 0.17.1, nix 0.32.0, r-efi 6.0.0, rand 0.10.4, rand_chacha 0.9.0, rand_core 0.10.1, redox_syscall 0.9.5, syn 3.0.10, thiserror 2.0.21, thiserror-impl 2.0.21, windows-sys 0.61.2, windows-targets 0.52.6 and 7 windows_* crates.
  - Dependency lists still reference versions with no package entry: `"nix 0.30.1"` x1 (doc-converter), `"base64 0.22.1"` x17 (integrations-svc and others), `"getrandom 0.3.4"` x7 (sticky-svc, integrations-svc), `"syn 2.0.119"` x8. Package entries for getrandom 0.3.4, base64 0.22.1, nix 0.30.1, syn 2.0.119, thiserror 1.0.69, rand 0.8.8/0.9.5 and hashbrown 0.15.5 are absent (0 entries).
  - Workspace manifests still require the old majors (rust-services/Cargo.toml: `nix = "0.30"`, `getrandom = "0.3"`; integrations-svc/Cargo.toml: `base64 = "0.22"`).
  - The frozen lock (sha fde785e2...) had 396 packages and 0 duplicates; the current one has 401 packages. Five entries were hand-added (auth-svc, billing-svc, email-worker, notification-svc, messaging-svc per MIGRATION_STATUS.md (section "Merged record: Unvalidated source changes")) and the version bumps above appeared on top. No doc mentions the bumps.
- Consequence: cargo rejects duplicate lock entries, and `--locked` cannot reconcile manifest and lock. No Rust build, so no validation, is possible until the lock is regenerated on a dev host. Evidence kind: read source (awk over the lock).

### F-X-02 | High | test/build | Shared bliss-kafka was edited after the last evidence and has never been compiled
- Changed since freeze (sha mismatch): crates/bliss-kafka/src/partitioner.rs (adds `Partitioner` enum, murmur2), crates/bliss-kafka/src/producer.rs (`partitioner` field, :39/:75), crates/bliss-outbox-worker/src/lib.rs, crates/bliss-redis/src/lib.rs and Cargo.toml (new `TlsOptions`/`open_with_tls`), workspace Cargo.toml (members only), Cargo.lock.
- Every other bliss-* source file used by my four entries matches the freeze hashes.
- Evidence for the Kafka producer is older still: crates/bliss-kafka real-broker run 2026-11-18T06:13Z (evidence/phase0/kafka-broker-tests.txt), workspace tests 2026-11-18T06:34Z.

### F-X-03 | Medium | ops | `Producer::publish` does a blocking metadata fetch per call inside async code
- crates/bliss-kafka/src/producer.rs:122 (`fetch_metadata(..., retry_deadline)`), called for every `publish` and `publish_with_headers`. The two outbox pollers (sticky-svc, integrations-svc) publish one record per call, so each record triggers a synchronous Metadata round trip on a tokio worker thread. With the broker down that blocks the thread up to 10 s.
- sticky-relay runs `worker_threads(2)` (sticky-relay/src/main.rs:167), so one blocked worker is half its runtime. The health server stays up, but throughput is bounded.
- The legacy Python producers (aiokafka) and kafka-go cache metadata. Source-only finding, never run.

### F-X-04 | Low | parity | Offset commits are asynchronous
- crates/bliss-kafka/src/consumer.rs:150 uses `CommitMode::Async`; aiokafka `consumer.commit()` awaits the broker. Async commit failures are silent, so shutdown can drop the last commit. The result is redelivery only. Both consumers here (sticky-svc, integrations org consumer) are idempotent.

## 5. Docs vs source contradictions found
1. D-I6 / integrations REQUESTS.md: "only DevKekProvider exists" vs `VaultTransitKekProvider` in bliss-crypto (and used by two other services).
2. sticky-svc-migration.md: "fixed by UUID claim validation in app/auth.py" and "working copy lacks it" vs working copy == production checkout, type-guard only.
3. sticky-relay-migration.md "revalidated after rdkafka" vs MIGRATION_STATUS.md:119, OWNER_DECISIONS_REGISTER.md (section "Merged record: Owner decisions the migration needs") D-10 and the gap audit saying rerun required; master tracker still shows PARITY_VALIDATED.
4. sticky-svc REQUESTS.md / integrations REQUESTS.md: murmur2 "not fixable here" vs implemented at crates/bliss-kafka/src/partitioner.rs:52-96 and wired in both services.
5. doc-converter-migration.md headline PARITY_VALIDATED vs INVENTORY matrix SOURCE_COMPLETE_PENDING_REVIEW and §18 gate OPEN.

## 0. Cross-cutting facts (apply to both entries)

* **The frozen handoff snapshot is NOT the audited tree for these two services.** `SHA256SUMS.txt` (freeze 2026-11-23T05:33:25Z) vs working copy:
  * task-svc: 10 files exist only in the working copy (`analytics.rs`, `calendar.rs`, `deadline_rules.rs`, `deferred.rs`, `export.rs`, `maintenance.rs`, `middleware.rs`, `schedule_worker.rs`, `tests/analytics_export.rs`, `REQUESTS.md`) and 11 files changed after freeze (`app.rs`, `config.rs`, `consumer.rs`, `create.rs`, `deadlines.rs`, `lib.rs`, `main.rs`, `projects.rs`, `reads.rs`, `schedules.rs`, `tests/run-postgres-tests.sh`). Source mtimes 08:20–08:37Z.
  * telemetry-svc: 5 files only in the working copy (`http_layer.rs`, `interval_wire.rs`, `ratelimit.rs`, `trace.rs`, `REQUESTS.md`) and 12 changed (`analytics.rs`, `api.rs`, `audit.rs`, `beacon.rs`, `config.rs`, `consumer.rs`, `lib.rs`, `main.rs`, `meeting_sync.rs`, `settings.rs` ...).
  * Consequence: every claim "added/fixed this pass" (CachedAuth, murmur2, middleware stack, analytics, export, schedule worker, 501 logic, `meeting_sync_state` fix, rate limiters) is absent from the handoff tarball. I extracted the snapshot's `telemetry-svc/src/main.rs` read-only (`tar -xzO`): it still lists `"meeting_sync_state"` in `require_forced_rls` (snapshot line 139); sha256 differs from the working copy.
* **Execution evidence for either service's Rust code: none.** `docs/migration/rust/evidence/` has only `phase0/postgres-suites.txt` lines `task-svc: 22 migrations applied, 11 RLS policies, all forced` and `telemetry-svc: 14 migrations applied, 47 RLS policies, all forced` (bliss-db migration-runner test over the real legacy SQL; run 2026-11-18, file stamped 05:33Z). That covers the migration runner and policy FORCE state only, none of the handler code. `phase0/workspace-tests.txt` and `quality-gates.txt` (2026-11-17) contain no task_svc/telemetry_svc test names. The migration docs' own "History" lines (cargo test 3 passed, PG 2 passed, clippy for task-svc; compiled slice for telemetry) predate the code now in the tree (`telemetry-svc-migration.md:186-189` says so itself). No `.parity-out` exists.
* **Legacy facts the migration docs got right and I confirmed:** telemetry desktop-agent / ingest-token / OTLP code is gone from legacy HEAD (see §B Claim verification: it was deliberately removed 2026-09-07).
* CI (`.github/workflows/rust-services.yml`): only the workspace-level `checks` job (fmt, clippy -D warnings, `cargo test --workspace`, cargo-deny, `audit.sh`) touches these crates. No image build, no PostgreSQL/Redis/Kafka job, no differential job for either service. The workflow says itself it was never executed on GitHub runners (header line 10-11). `audit.sh` will fail (F-telem-03).

---------------------------------------------------------------------------------------------------------------------------------

# Auditor-recorded limitations (ws-gateway/delivery/redrive)

## Audit limitations
- No compilation/execution; all "match" verdicts are by reading; Rust async-trait-in-trait/lifetime/borrow errors cannot be excluded.
- `frames.rs`, `presence_service.rs`, `ack.rs`, `hydrate.rs`, `ws_metrics.rs` bodies and `push.rs` receiver/authorize_batch were not read line by line; `bliss-auth`/`bliss-authz` JWT/guard internals belong to other auditors.
- `.env*` and `keys/` not read; I inferred prod Redis topology (single node, plain/`requirepass`) from `docker-compose.prod.yml` comments and commands only - `REDIS_URL` in `.env.prod` could not be checked. If prod `REDIS_URL` contained commas the cluster refusal would be a regression.
- OWNER_DECISIONS_REGISTER.md and decisions/ not opened (limited time); owner-decision sections list only what the source surfaced.
- Source mtimes in the working copy mostly equal the freeze copy time (05:33:25), so mtime cannot date individual edits; evidence-vs-source ordering rests on the absence of any artifact.

---

## Merged record: LEGACY_TO_RUST_PARITY_REPORT (unique content only)

> **Former file:** `docs/migration/rust/analysis/LEGACY_TO_RUST_PARITY_REPORT.md` (SHA-256 `bd984763e66fee4c…`). Merged on 2026-11-26. About 100% of that report's lines were already present verbatim in the per-entry findings above (it was assembled from the same auditor output), so only its introduction and the lines that do **not** appear elsewhere in this file are kept here, grouped under the original entry headings. The complete original is recoverable from the quarantine copy and git history.

Behavioural comparison of each Rust entry against its legacy implementation, dimension by dimension (API, business logic, database/RLS, Kafka, Redis, workers/jobs, external integrations, observability). Verdict vocabulary: MATCH = read-equivalent in source; PARTIAL; GAP; NOT_VERIFIED = needs a run. **No verdict here means "behaves identically at runtime"** — no differential run exists for the current source of 11 of the 14 Rust-bound entries.

Lead summary of the largest semantic gaps: auth `GET /auth/captcha`; email-worker SMTP; messaging series/recordings/S3 and fleet limiter; task `recurrence.deadline`; integrations/task KMS; ws-gateway lifecycle and cluster; billing RLS (D-01); runner semantics (`app.bypass_rls`, changed-migration re-run); outbox byte serialisation; null-key handling; per-publish metadata fetch.

Provenance: audit 2026-11-24; target `/home/blisswork/work/rust-migration-wc/Bliss-Work/` (source manifest `AUDIT_SOURCE_MANIFEST.sha256`); legacy git HEAD `63ecf26b`. Read-only; nothing compiled or executed. Section text below was produced by independent per-entry auditors and spot-verified by the lead (Cargo.lock, `ssl.minimum.tls.version`, SIGTERM handling, captcha route absence, lettre absence were re-checked directly). Paths are relative to `Bliss-Work/` of the working copy unless absolute. `R/` = `rust-services/<svc>`, `G/` = legacy Go service dir.

---

