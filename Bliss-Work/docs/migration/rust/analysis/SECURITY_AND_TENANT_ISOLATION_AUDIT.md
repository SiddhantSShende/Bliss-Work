# SECURITY_AND_TENANT_ISOLATION_AUDIT

Security and tenant-isolation findings across all entries, ranked, followed by each auditor's detailed security notes. Severity: Critical / High / Medium / Low / Info. "Preserved" = a legacy weakness reproduced for parity (not a regression, but a standing risk the owner should see).

Provenance: audit 2026-11-24; target `/home/blisswork/work/rust-migration-wc/Bliss-Work/` (source manifest `AUDIT_SOURCE_MANIFEST.sha256`); legacy git HEAD `63ecf26b`. Read-only; nothing compiled or executed. Section text below was produced by independent per-entry auditors and spot-verified by the lead (Cargo.lock, `ssl.minimum.tls.version`, SIGTERM handling, captcha route absence, lettre absence were re-checked directly). Paths are relative to `Bliss-Work/` of the working copy unless absolute. `R/` = `rust-services/<svc>`, `G/` = legacy Go service dir.

---
# Consolidated security findings (ranked)

All items are source-reading findings; none was exercised. IDs refer to the per-entry findings in `SERVICE_BY_SERVICE_FINDINGS.md` and the cross-cutting list in `CROSS_SERVICE_ARCHITECTURE_AUDIT.md`.

| # | Sev | Entry/entries | Finding | Location | Nature |
|---|---|---|---|---|---|
| S-01 | High | all Kafka users | `ssl.minimum.tls.version` is not a librdkafka 2.12.1 property (absent from the bundled `CONFIGURATION.md`, re-checked by lead) → any client with `KAFKA_SSL_CA_LOCATION` cannot be created; operators may be pushed toward plaintext | `rust-services/crates/bliss-kafka/src/security.rs:146-150` | regression/availability |
| S-02 | High | 7 messaging | Uploads/downloads fully buffered (≈2× `MEDIA_MAX_BYTES` per upload) vs 384 MB container ⇒ any authenticated member can OOM the pod | F-MSG-03 | DoS |
| S-03 | High | 1 auth | CAPTCHA route absent while required by default for login (non-macOS/iOS) and all sign-ups: either login fails or operators set `CAPTCHA_ENABLED=false`, removing the bot/credential-stuffing control | `auth-svc/src/routes/mod.rs:31-133`, `config.rs:175` | control removal |
| S-04 | High | 2 billing | No RLS: isolation is application predicates only; `app.org_id`/`app.bypass_rls` are set but no policy reads them; `/internal/*` token is service-wide with org from URL; no rate limiting (D-01 open; Python equivalent preserved) | `billing-svc/src/store/mod.rs:3-24`, `routes/internal.rs:5-9` | preserved weakness |
| S-05 | High | 1,2,4,7,8,14 | Ported **purge and ops jobs are not wired**: scripts/healthchecks still call `python -m app.jobs.*`; Rust images have no Python. GDPR `purge-orgs` could silently stop running after an image swap | `scripts/purge-orgs.sh:50`, `docker-compose.prod.yml` healthchecks | operational/compliance |
| S-06 | Medium | 7 messaging | Fleet-wide `rl:*` limiter not ported; 2 prod replicas ⇒ 2× allowance; limiter cache uses first URL only | F-MSG-05, F-X-06 | regression |
| S-07 | Medium | 7 messaging | JWT verification library differs from Go (kid-less tokens, algorithm set, `exp:0`, `iat`/`sub` requirement, truthy `aud` rejection); equivalence unproven (BW2-03) | `messaging-svc` verifier on `bliss-auth/src/jwt.rs:134-178` | unproven equivalence |
| S-08 | Medium | 7 messaging | 70+ call sites use blanket `begin_bypass()` (system scope); Go's one-transaction `app.bypass_rls` widening replaced by two transactions with explicit org/creator checks (non-snapshot) | `messaging-svc/src/store/mod.rs:122-127`, F-MSG-09 | isolation deviation |
| S-09 | Medium | 1 auth | Unbounded Argon2 concurrency (64 MiB each on `spawn_blocking`, no semaphore) vs 512 MB container | `auth-svc/src/password.rs:96-117` | DoS |
| S-10 | Medium | 14 ws-gateway, 8 notification | No HTTP header/read timeouts (slowloris) and no panic recoverer | F-ws-02/03, F-notif-03 | regression |
| S-11 | Medium | 13 telemetry, 12 task | Org-deletion purge leaves per-person data: telemetry omits `meeting_stints`, `activity_devices`, `activity_ingest_counters`; task never deletes `outbox` rows holding plaintext event bodies (both legacy gaps copied) | F-telem-01, F-task-08 | retention/GDPR (preserved) |
| S-12 | Medium | 8 notification | Cross-org recipient visibility and global `device_tokens` reassignment across users/orgs kept (D-02b) | `notification-svc/src/repo.rs` LIST_SQL, `access.rs:1-14` | preserved |
| S-13 | Medium | 4 email-worker | DLQ is a deny-list stripping 5 fields: invitee email and unredacted error text reach Kafka; non-UUID `eventId` wedges a partition; swallowed DLQ failure advances offset | `email-worker/src/dlq.rs:75-82`, `pg_store.rs:84-96`, `worker.rs:214-217,538-545` | preserved |
| S-14 | Medium | 15,16 | delivery-svc/outbox-redrive ignore `REDIS_CA_CERT`/`REDIS_TLS_SKIP_VERIFY` (Go applies them); production `REDIS_URL` scheme unknown (`.env.prod` not read; compose comment says bundled Redis is plain + requirepass) | `ws-gateway/src/bin/delivery-svc.rs:104`, `outbox-redrive.rs:109` | parity |
| S-15 | Medium | all (Rust runner) | Rust migration runner does not set `app.bypass_rls` before migration DML on FORCE-RLS tables; 3 auth migrations (0018, 0029, 0031) affected on restore-then-migrate | `bliss-db/src/migrate.rs:131-160`; legacy `auth-svc/app/db.py:~150` | silent partial backfill |
| S-16 | Medium | 14 ws-gateway | Cannot shut down on SIGTERM (`ctrl_c` only); `docker stop` ⇒ SIGKILL, abrupt WebSocket drops | `ws-gateway/src/bin/ws-gateway.rs:1580-1585` (lead re-checked) | availability |
| S-17 | Low | shared | `tls-rustls-insecure` compiled into every Redis client; JWKS fetch body not size-capped; dual rustls provider (aws-lc + ring) init-order risk | `bliss-redis/Cargo.toml:11`, `bliss-auth/src/jwks.rs` | hardening |
| S-18 | Low | shared | Local in-process rate-limiter copies with no hard bucket cap (task, sticky, integrations); ws-gateway clears all buckets when full | F-X-10 | memory growth/limit reset |
| S-19 | Low | 14 ws-gateway | `/presence/query` lets any authenticated user probe online status of any user id in any org; token accepted in query string (logged by proxies) — both Go behaviours | `bin/ws-gateway.rs:1179-1180,1102-1109` | preserved |
| S-20 | Low/Info | 1 auth | Legacy weaknesses kept: CSRF origin guard permits absent/`null`/localhost; super-admin login has no MFA and 5/min per-IP limit; unauthenticated `/metrics`; hard-coded support recipient; super-admin tokens non-revocable (no `av`/`sid`); `/internal/*` shared secret | F-auth-12 | preserved |
| S-21 | Low | 2 billing | Webhook has no event-id replay record (idempotent only by purchase/donation state); HMAC itself verified sound | `billing-svc/src/routes/webhook.rs:107-231` | preserved |
| S-22 | Info | 1,2,4,6,… | **Rust hardening vs legacy**: refusal to run on superuser/BYPASSRLS roles outside development; startup FORCE-RLS verification on 6–14 tables; Microsoft chat-id `..` rejection; OAuth callback state looked up in a system scope then tenant scope | `bliss-db/src/pool.rs:85-95`, service `main.rs` | improvement (but see billing staging breakage) |

## Question-by-question coverage

* **JWT verification / issuer / audience / expiry / JWKS rotation:** `bliss-auth` is EdDSA-only, requires `exp`,`iat`,`sub`, issuer-checked, leeway 30 s, and **rejects any truthy `aud`** (PyJWT without `audience` does the same, so Python services are equivalent; Go services accepted `aud`-less/`iat`-less tokens, so Go-replacing services are *stricter* — F-notif-06). JWKS: current + previous kid; breaker→503 `auth keys unavailable`. The `aud` policy question (JWT `aud` decision) is open.
* **Service-to-service auth:** constant-time `X-Internal-Token` compare (`bliss-internal-auth`), per-callee in billing, shared secret in auth/messaging; ws-gateway ↔ delivery-svc uses signed peer push (`peer.rs`, no unsigned fallback; refuses to advertise without a signing key).
* **Authorization consistency across surfaces:** authz guard (`bliss-authz`) is wired for HTTP; Kafka consumers/background jobs operate in explicit system scopes (`SystemPurpose`/`CrossOrgWorker`) — messaging/notification/email use blanket system scope for consumers as Go did. WebSocket auth in ws-gateway follows Go (token in query, claims verification, frame admission, `authz:changed` watcher over Redis pub/sub rather than Kafka).
* **Tenant isolation:** RLS-based for auth/task/sticky/telemetry/integrations/messaging via `bliss-db`; **none** for billing (D-01), email-worker (D-02a), notification (D-02b). Redis tenant keys: `authz:*` per-user, `mc:up:{org}:{user}`, `presence:u:<id>` (user-scoped, no org component — cross-org oracle S-19).
* **Encryption:** `bliss-crypto` (AES-GCM envelope, `Dev` and `VaultTransit` KEK providers; interop with Python/Go tested 2026-11-17/18 for the pre-edit crate) — integrations/task refuse `kms`; auth/messaging wire Vault Transit.
* **SSRF:** messaging — no unfurl/link-preview feature, fixed HTTPS provider hosts for maps/geocode; integrations — provider endpoints hard-coded; doc-converter — see its security notes below.
* **Webhook signatures / replay:** Razorpay HMAC (billing) verified; LiveKit webhook (messaging) ported; AEIV webhook (auth) **not line-read** by the auditor; replay protection is state-based only.
* **Audit logging:** auth `audit_append()` is the only write path (advisory lock `audit:<org>`, same hash recipe); admin audit chain direct INSERT is legacy behaviour; D-04 (audit-role provisioning) cannot be determined from source.
* **Secrets handling:** no secret-reading was performed by this audit; auth strips 7 secret event types from outbox payloads (pulled via `/internal/outbox-events/{id}`); messaging `authdiag` temporary logs never log the token.


# Per-entry security notes

## Entry 1 — auth-svc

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


## Entry 2 — billing-svc

### Security & tenant isolation notes
* Authn: bearer JWT through `bliss_auth::Authenticator` (EdDSA only, issuer checked, `sub/exp/iat` required, 30 s leeway, any truthy `aud` rejected: `crates/bliss-auth/src/jwt.rs:134-178,205`) + stale-authorization guard with `RearmOnReject`. Equivalent to PyJWT call at `auth.py:75-84`. Rust requires `org_id` claim to be a UUID (`org_scope`, `store/mod.rs`): a non-UUID `org_id` is a 500 on every JWT route (also an unhandled driver error in legacy). `org_admin` = JWT role; `platform_operator` = row in `platform_operators` (`auth.rs:50-59` vs `platform_authz.py:15-34`).
* Webhook: HMAC-SHA256 over the raw body, hex, constant-time compare, fail-closed when the secret or signature is empty (`razorpay.rs:225-234`; legacy `razorpay.py` webhook verify). Org is never read from the payload; settlement uses the stored purchase row.
* Internal routes: `X-Internal-Token` via `bliss_internal_auth::matches` (constant time, fail-closed on empty expected/provided: `crates/bliss-internal-auth/src/lib.rs:25-35`); order of checks (body decode -> 401) reproduced (`routes/internal.rs:35-60`).
* Tenant isolation in effect: purchases/donations/ledger/memberships are filtered by `org_id` (and `user_id` for donations) on the first lookup, then by id (legacy). IDOR check: `GET /purchases/{id}` -> `fetch_for_org(id, org)` (`store/purchases.rs:91`), `retry/confirm` -> `fetch_for_org` then lock-by-id, donation get/confirm -> `id AND user_id AND org_id` (`store/donations.rs:97`). No regression found; no hardening added.
* Secrets: `razorpay_key_secret/webhook_secret/internal_token` are plain `String` in `Settings` (Debug derive on Settings not checked for redaction: NOT VERIFIED).
* Non-superuser role requirement is new and only meaningful once policies exist (F-01/F-02).


## Entry 3 — Entry #3 doc-converter (Python, stdlib http.server)

### Security notes (doc-converter)
- Zip: central-directory-only inspection, same limits as legacy (entries 20000, total uncompressed 1 GiB, ratio 200 above 1 MiB, encrypted flag): src/validate.rs:`check_entries` vs app/validate.py:`check_zip`. Ratio compare is integer (`size > ratio*packed` in u128) versus Python float division; same result except float rounding at extreme sizes.
- Magic check precedes everything (`check_magic`); short files simply fail to match.
- Path traversal: the input path is `<jobs_root>/<uuid32>/in/in.<kind>` where `kind` is chosen from the static spec table (src/spec.rs); no client-supplied filename or path component is used. SSRF: no network code (the converter runs on an internal-only network; evidence security-check.txt shows 18/18 incl. no internet/DNS).
- Sandbox: `env_clear` + only PATH/HOME/LANG, own process group killed on timeout and again after exit, prlimit cpu/nofile/fsize, 0700 job dirs, workspace removed (awaited) before the response is written, graceful drain <= 8 s (src/convert.rs:`run_soffice`, `JobDir`; src/server.rs). Match with legacy.
- Limits: `CONVERT_*` env names/defaults identical (src/config.rs vs app/config.py). RLIMIT_AS/NPROC off by default, as legacy.


## Entry 4 — email-worker

### Security & tenant isolation notes
* D-02a: `email_consumed` / `mail_transport` have no `org_id`; every statement is a global coordination-key query run under `begin_system(CrossOrgWorker)` (sets `app.bypass_rls`, read by nothing) (`pg_store.rs:1-17`). Same as legacy.
* The tenant barrier for relayed mail is an application cross-check: event `orgId` must equal the recipient's `orgId` fetched from auth-svc (`relay.rs:442-449`; legacy `relay_consumer.py:1272-1281`); for `mail.outbound` the sender's org must equal the event org (`relay.rs:487` vs `:1318`). Preserved.
* Secrets: single-use URLs never travel on Kafka; fetched from auth-svc by `outboxId` (`worker.rs:246-262`), stripped from the DLQ envelope (`dlq.rs:30,75-82`); relay DLQ is an allow-list with envelope hashed (`dlq.rs:34-72`). Header injection: `safe_header`/`safe_filename` ported (`logsafe.rs`, `mail.rs` header sanitising). Attachment budget and fetch go through messaging-svc with the internal token (`clients.rs`). No SSRF surface found (bases come from env).
* Presence gate fails open on Redis error (skip mail; same as legacy).
* Timeouts: Redis 2 s (redis-py had none, `presence.rs:42-46`); auth/messaging/integrations clients carry the internal tokens in headers only.


## Entry 6 — Entry #6 integrations-svc (Python/FastAPI)

### Security & tenant isolation notes
- Token encryption: bliss-crypto Cryptor (per-org DEK, AES-GCM envelope, blind index) with Python interop evidence (evidence/phase0/crypto-interop.txt, 2026-11-17T10:27Z: Rust consumes Python output, Python verifies 1,746 Rust items, 0 mismatches). All bliss-crypto src files match the freeze. Dev KEK only for this service (F-IS-01). `org_keys` purged last; DEK cache purged on org.deleted (workers.rs:`purge_org`).
- OAuth: state is `secrets.token_urlsafe(32)` equivalent (`oauth::random_token(32)`), PKCE verifier/challenge, 10-minute expiry, single-use, browser-session cookie (HttpOnly, SameSite=lax, Path=/ext, Max-Age=600, Secure when redirect_uri is https; app.rs:799-808), cookie name derived from state, provider must match state row, snapshot of client id/secret encrypted at start, reconnect by a teammate refused (ON CONFLICT ... WHERE owner_user_id = EXCLUDED.owner_user_id). Return target is a mode (`desktop` or fixed `/app/integrations`), never a client URL (finish.rs `DESKTOP_RETURN`, unit test `a_client_supplied_return_value_can_never_become_a_redirect_target`). Matches legacy.
- Enterprise plan gate and `org_admin` gate for token-paste providers preserved (app.rs:553-575).
- Webhook signature validation: legacy has NO webhook receiver (main.py mounts only router, internal_router, oauth_router; no hmac/signature code under app/; `receives_webhooks=False`, providers/base.py:42,61); Rust has none either; every `/ext/*/webhook*` path 404. Nothing to compare; `webhook_token` is still generated for slack token-paste connections (app.rs:695), as legacy.
- SSRF: provider base URLs are compile-time constants (provider/http.rs `Endpoints::default()`, only tests substitute); redirects disabled (`Policy::none()`), 10 s/15 s phase timeouts, user-supplied values only appear percent-encoded in URL paths (`quote`) or JSON bodies. Same as legacy httpx (follow_redirects off by default). No user-supplied URL is ever fetched.
- Internal send: validation precedes token check (FastAPI order), 1 MiB cap, idempotency claim table `message_send_attempts`, ambiguous outcome stays `sending` -> 409.
- Rate limit: 600/min per user/IP, fail-open on Redis errors (middleware.rs:34-40), key `integrations-svc:ratelimit:<bucket>:<window>` (D-06 open).
- No `.env` files read; no secrets logged in the code paths read.


## Entry 7 — messaging-svc

### Security & tenant isolation notes

- Auth: JWT verification and authz-version guard (`R/src/auth.rs`, `app.rs:92-100`): see F-MSG-06. Every `/api/v1` route is behind per-IP limiter -> verifier -> per-user limiter (`app.rs:228-232`); unauthenticated surfaces are `/healthz`, `/readyz`, `/metrics`, `/internal/*` (token in handler), signed `/media/*`, `/livekit/webhook` - same set as Go. `/metrics` is unauthenticated in both.
- Internal routes: all 13 present; constant-time, fail-closed token (`http.rs:19-26`, `bliss-internal-auth/src/lib.rs`). Body is read (<=1 MiB) before the token is checked in some handlers (same shape as Go: cap applies first).
- Signed media: HMAC link verified before parse, `kind` must be attachment, org-suspension re-checked via the shared guard (`media_api.rs:288`), scope membership re-checked as the granted user on every hit; MATCH Go. Recording grants (`kind=r`) are refused by `download_media` (no recording route exists).
- LiveKit webhook (`livekit.rs:225-290`): HS256 only, `iss` = API key, 120 s skew on exp/nbf/iat, body-SHA-256 claim compared constant-time against any of the four base64 spellings, 401 `forbidden` when LiveKit unconfigured (Go: same, `recordings.go:183-201`). No replay protection (no `jti` store) in either; webhook handlers are idempotent state moves. Differences: Rust does not require `exp`/`nbf` presence (`number("exp").is_some_and`), jwx may; low impact since the body hash binds the payload.
- Tenant isolation: tables protected by RLS; startup `require_forced_rls` for 14 tables; request paths use `begin_org`/`begin_caller`; system-scope paths enumerated in F-MSG-09. Org purge `org.deleted`: table list verified identical to legacy (below).
- DEK handling: dev KEK defaults refused in production (`config.rs`), superuser role `taskboard` refused (`config.rs`), `bliss-db` `PrivilegedRolePolicy::Refuse` in non-development (`main.rs:79-83`) - whether the production role `messaging_user` has `BYPASSRLS` (error text in config says "bypasses Row-Level Security") is NOT VERIFIED; if it does, Rust refuses to boot (`crates/bliss-db/src/pool.rs:86-89`). Owner question Q-BILLING-ROLE covers this class.
- Rate limiting: F-MSG-05. Uploads: per-org daily cap check is not atomic (also legacy). Memory DoS: F-MSG-03.


## Entry 8 — notification-svc

### Security & tenant isolation notes
* Authn via `bliss-auth` + authz guard with `allow_admins` so owners/admins of a SUSPENDED org still read billing notices (`main.rs:140-146` vs `main.go:~86`). `api_auth_layer` returns Go's plain `{"error":...}` bodies and maps only the three guard codes through; all token failures are `invalid token` (`api.rs:343-377`).
* Identity is taken from verified claims only; device registration never reads user/org from the body (`api.rs` register_device; Go `devices.go:25-28`). Unregister is scoped to `user_id` (`repo.rs:375`).
* FCM: key never leaves process; token value never logged (`push.rs` dispatcher comments; Go same). SSRF: FCM base fixed; `token_uri` comes from the service-account JSON (operator-controlled).
* Body limits: device bodies 8 KiB (`api.rs:70`). No rate limiter (none in legacy; none added).
* DB role: `Db::connect` Refuse outside development (`main.rs:85-92`), legacy had no check; live `notification_user` attributes NOT VERIFIED.


## Entry 10 — Entry #10 sticky-relay (Go to Rust)

### Security & tenant isolation notes
- Internal token header to sticky-svc, no redirect following (deliberate hardening, documented). No DB, no tenant data stored. Kafka SASL/TLS parsing verified against the legacy binary for 179 environments (11-18; crates/bliss-kafka/src/security.rs unchanged since freeze).


## Entry 11 — Entry #11 sticky-svc (Python/FastAPI)

### Security & tenant isolation notes
- JWT verification (shared bliss-auth): EdDSA, kid handling, iss, exp/iat required, 30 s leeway, JWKS breaker, authz guard (Redis). Legacy requires no `aud`; Rust adds none. JWT `aud` decision is open workspace-wide.
- User routes use `Tenant::new(org)` transactions; workers use explicit `CrossOrgWorker`; request input never selects system scope. Internal route compares `X-Internal-Token` with `bliss_internal_auth::matches` (constant time; unset expected token fails closed); 403 `invalid internal token` after query validation, as legacy.
- Docs routes absent in production (`state.production`, app.rs:96), matching legacy `docs_url=None`.


## Entry 12 — task-svc

### Security & tenant isolation notes
* **Auth.** `bliss-auth` verifies EdDSA only, issuer (not audience — same as legacy `auth.py:~115` which also passes no `audience=`), `exp/iat/sub` required, 30 s leeway, unknown/absent `kid` rules as legacy (`bliss-auth/src/authenticate.rs:95-136`), then the authz-version guard with the request method (`:148-151`). Legacy preserved (no `aud`).
* **Single verification claim (CachedAuth) — VERIFIED-IN-SOURCE, not run.** `middleware.rs:114-129`: the principal middleware verifies once (only when an `Authorization` header is present; `verify_bearer` returns early for no/non-bearer header, `authenticate.rs:95-102`) and scopes the result in a task-local `VERIFIED` tuple `(header, method, result)`. `app.rs:53-69`: `CachedAuth::verify_bearer` returns the cached result when header AND method equal, else re-verifies. I enumerated every `verify_bearer(` call (about 45 handler sites): all go through `state.auth` (`Arc<CachedAuth>`, `app.rs:84`), and each passes the HTTP verb that matches its route (GET reads/analytics/export/comments-GET/schedules-GET, POST creates/transitions/review/reassign/comments-POST/hide, DELETE unhide/withdraw/cancel schedule, PATCH schedule update). Therefore one guard check per authenticated request. Also fixes the legacy double check on a FAILED token (legacy re-verified in `require_principal`; Rust reuses the cached failure). Internal routes (`internal.rs`) never call `verify_bearer`. Caveats: relies on `tokio::task_local!` crossing `Next::run` (same task, no `tokio::spawn` in handlers on this path); NOT VERIFIED — REQUIRES ISOLATED VALIDATION; no test asserts `authz_check_total` increments once.
* **Tenant isolation.** Every handler opens `Db::begin(Tenant::new(org))` with the verified `org_id`; cross-org work (consumer, sweeper, schedule worker, purge, prune, readyz) uses `begin_system(CrossOrgWorker)`. Analytics visibility rules re-read: task analytics = sender or assignee else 404 (`analytics.rs:431-470`), channel analytics = messaging-svc membership check (`:553-563`), project analytics = `authorized_project` predicate else 404 (`:592-625`), overview non-admin row filter + workload restricted to `ta.assignee_id = me` (`:758-762`); matches the legacy docstrings (`tasks_analytics.py:82-130,188-215,303-330,554-600`).
* **Internal token auth** constant-time, fail closed on empty secret (`internal.rs:39`, legacy `shared/internal_auth`).
* **Rate limiting** present (see F-task-04) with the legacy trust model for `X-Forwarded-For` (skip `TRUSTED_PROXY_HOPS` from the right, `middleware.rs:236-253`; unit test pins it). Redis `INCR`+`EXPIRE` is one Lua script (`bliss-redis/src/lib.rs:373-393`), 250 ms timeouts, fails open.
* **Secrets/logging**: prod validators for DATA_* sentinels, DB URL `sslmode=verify-full`, dev KEK only (`config.rs:70-145`). I did not read `.env*`.
* Legacy weaknesses preserved: no `aud` check; outbox plaintext retention (F-task-08); `X-Internal-Token` routes sit behind the public rate limiter keyed by caller IP (telemetry-svc's own address is shared).


## Entry 13 — telemetry-svc

### Security & tenant isolation notes
* **Auth**: same `bliss-auth` flow as task-svc (EdDSA, issuer, no `aud`, authz guard with method). The principal middleware pre-verifies and `authenticate()` reuses it (`http_layer.rs:55-62`, `api.rs:344-367`); on a failed pre-verification the handler verifies again (identical to legacy `require_principal`).
* **RLS posture**: all 15 org-bearing tables in the startup check are FORCE RLS in legacy SQL (F-telem-09); background paths (consumer, sweeper, roller, purge, prune, readyz) use `begin_system(CrossOrgWorker)`; request paths use `Tenant`. `consumed_events` and `meeting_sync_state` have no RLS in legacy (by design; the first has no `org_id`). The evidence line "telemetry-svc: 14 migrations applied, 47 RLS policies, all forced" (migration runner against the real SQL) supports that.
* **Fabrication resistance** (client claims bounded, device cap, `source` stored): ported with the legacy constants; not diffed here. Beacon `source` accepts only `web|desktop` (`beacon.rs:620-621` = `schemas.py:91`); org/user always from the token.
* **Data retention/security gaps**: F-telem-01 (purge omissions), `activity_sessions.app_name/domain` plaintext (legacy design, purge covers it), stale `ingest_tokens` hashes.
* **Rate limiting**: user-else-IP key, hop-skipping XFF (`ratelimit.rs` `ip_key`); fail open on store error (legacy).
* **Request-id on 429** correctly uses the inbound header (legacy fidelity; contrast F-task-05).
* **SQL composition**: legacy builds `AT TIME ZONE '{tz}'` with an f-string from config (`jobs/rollup.py:42`, `prune.py:130`) — config-sourced, not user input; Rust accepts only the UTC literal so the point is moot.


## Entry 14 — ws-gateway

### Security & tenant-isolation notes
- `/internal/push` two-factor (shared token constant-time via `bliss_internal_auth::matches`, then body-bound signed JWT or explicit legacy opt-in) read and consistent with Go; role is derived from the verifying key, never a claim (`push.rs:~215-260`). Replay guard is per-process/per-node (same documented Go limit). Batch authorization by role (`authorize_batch`) not re-read.
- Hub delivery is by user id; there is no cross-user path except `/internal/push` (authenticated) and signalling (same-org presence gate). `broadcast()` filters on connection `org_id` (`gateway.rs:262`).
- Origin allowlist is exact; empty Origin -> 403 (browser-only gateway; non-browser clients without Origin cannot connect, same as Go).
- `unwrap`/`expect`/`panic!` in non-test code of the whole crate: one `expect("inserted above")` (`frames.rs:138`), safe by construction. No `unsafe`.
- JWT/JWKS/authz-guard correctness lives in `bliss-auth`/`bliss-authz` (other auditors). Note: `AuthzGuard::build(&authz_url, ..)` where `authz_url` = `AUTHZ_REDIS_URL` or `REDIS_URL` else **empty string** (`bin:1312-1317`) while the main client defaults to `redis://redis:6379/0` (`bin:1241-1243`) - if neither env var is set the guard is built with an empty URL (behaviour depends on `AuthzGuard::build`; Go `authzver.FromEnv` same env reading). NOT VERIFIED.


## Entry 15 — delivery-svc

### Security notes
Push client signs over the exact bytes (`pushclient.rs:107-124`), fresh JWT per request; refuses to start without `WS_GATEWAY_PUSH_SIGNING_KEY` unless legacy flag (`bin/delivery-svc.rs:115-142`) == Go `main.go:94-103`. Internal token required non-empty. No secret logging seen (token/keys never in `tracing` fields). Reqwest uses rustls with native roots; no SSRF surface (addresses come from Redis `node:<id>` registry written by gateways - a compromised Redis writer could point pushes anywhere, same as Go; payload is signed + token-authenticated so the receiver is trusted by token). Legacy-auth fallback explicitly opt-in.


## Entry 16 — outbox-redrive

### Security notes
Reads only the configured topic; writes only user-supplied recipient ids from parked records into `outbox:user:<id>` keys. A malicious/corrupt parked record can cause writes for arbitrary user ids (including other tenants) - same trust model as Go (topic is internal, ACL'd by Kafka). Payload bytes are opaque and capped by Kafka message size (<=900 KiB at park time, `park.rs:35`); replay hydrates/validates on the client side.
