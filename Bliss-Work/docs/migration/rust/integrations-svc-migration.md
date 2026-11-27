# integrations-svc Python-to-Rust migration

> **Consolidated 2026-11-26.** This document now also contains the former files below, each kept verbatim as a "Merged record" section at the end. Their original file names still appear inside the text; use this table to find them. Originals are recoverable from git history and from the quarantine manifest.
>
> | Former file | Section | SHA-256 (first 16) |
> |---|---|---|
> | `rust-services/integrations-svc/REQUESTS.md` | [integrations-svc REQUESTS (for the lead)](#merged-record-integrations-svc-requests-for-the-lead) | `00a94d1a5df23645` |


Status: **IMPLEMENTATION_IN_PROGRESS** (kept there deliberately: parity is not fully demonstrated, see "Remaining parity gaps").

Last updated 2026-11-20. Legacy under test: `services/integrations-svc` at commit `63ecf26b` (image `task-board/integrations-svc:63ecf26b`, the image that is running in production).

## What the legacy service actually does (scope established by reading it and the deployed image)

* Providers: **`slack`** (token-paste: bot token + signing secret), **`gmail`** (OAuth2 code + PKCE), **`teams`** (Microsoft identity platform, OAuth2 code + PKCE). Nothing else.
* **There is no inbound webhook receiver.** `routes/webhooks.py` was deleted with Hub Mentions (commit `7add122b`); `receives_webhooks` is `False` for every provider, so `webhookUrl` is always `null`. WhatsApp was removed in `645535ed`. The deployed image contains no webhook route (`grep -ri webhook /app/app` only finds the dead `webhook_token` column and a stub `_webhook_url`). Webhook signature verification, timestamp validation, replay protection and duplicate-event detection therefore have **no legacy contract to port**. Inventing one would be a new product surface, not a migration, so none was built. What *is* tested: every `/ext/*/webhook*` path answers `404 {"detail":"Not Found"}` in both implementations (differential), and the Rust registry rejects `whatsapp`.
* HTTP surface: `GET/PUT/DELETE /api/v1/integrations/app-credentials[/{vendor}]`, `GET /api/v1/integrations`, `POST /api/v1/integrations/{provider}/connect/start`, `DELETE /api/v1/integrations/{id}`, `GET /ext/{provider}/oauth/callback` (public, state/PKCE/browser-session authenticated), `POST /internal/messages/send` (shared secret), `/healthz`, `/readyz`, `/metrics`.
* Background: OAuth refresh worker (60 s sweep), transactional-outbox publisher (`integration.events.v1`), `org.deleted` consumer (`auth.events`, group `integrations-svc`), retention job `python -m app.jobs.prune_event_tables`.

## Implemented in Rust this iteration (files under `rust-services/integrations-svc/src/`)

| Workflow | File | Notes |
|---|---|---|
| OAuth start: state, PKCE S256, browser-session cookie, credential snapshot, 10 min TTL | `app.rs` (`connect_start_oauth`), `provider/oauth.rs` | enterprise-plan gate (new `bliss-auth` `verify_bearer_with_claims`), `returnTo` is a mode, never a URL |
| OAuth callback: state/cookie/provider validation, single-use consume, expiry, code exchange, identity, token + identity storage, teammate-takeover refusal, cancellation, error redirects | `oauth_routes.rs`, `finish.rs` | system scope only for the state lookup; everything after runs in a tenant-scoped transaction for the state's org (stricter than legacy, which stayed in bypass-RLS) |
| Provider calls: token exchange/refresh/revoke/identity, Slack `auth.test`/`auth.revoke`/`chat.postMessage`, Gmail send + MIME, Graph chat send | `provider/{oauth,slack,gmail,microsoft,http}.rs` | retry/breaker semantics of `services/shared/resilience` (3 attempts, jitter, 5-failure/30 s breaker, non-idempotent calls retried only when provably unsent); 429/Retry-After and Gmail quota-403 classification |
| Token lifecycle: refresh worker, expiry window, claim-based concurrent-refresh protection, backoff, terminal vs transient failure, no resurrection after disconnect/reconnect | `refresh.rs` | claim is a short committed transaction before the network call; result applied only if the ciphertext generation is unchanged |
| Connections: list, token-paste connect (Slack), disconnect with best-effort provider revocation and guarded purge | `app.rs` | fixes divergences found in the earlier slice (webhook URLs advertised for slack/whatsapp, no revocation, wrong error texts and ordering, timestamp format) |
| App credentials: list/put/delete with legacy validation order, server-env fallback (`source: "server"`), read-back | `creds.rs`, `app.rs`, `validate.rs` | pydantic-shaped 422s |
| Outbound send: claim/resolve idempotency (`message_send_attempts`), ambiguous-outcome handling, activity mirror, `integration.activity.created` outbox event | `internal.rs`, `outbound.rs`, `events.rs` | |
| Outbox publisher on `bliss-outbox` + `bliss-kafka`; `org.deleted` consumer + purge; retention CLI `prune-event-tables [--dry-run]` | `workers.rs`, `maintenance.rs`, `main.rs` | no Kafka headers (legacy sends none while tracing is disabled) |
| Middleware: request id, security headers, body cap, CORS, rate limit, JSON 404/405 | `middleware.rs`, `app.rs` | |
| Shared crate change | `crates/bliss-auth/src/authenticate.rs` | additive `verify_bearer_with_claims`; `verify_bearer` is unchanged |

## Tests executed (2026-11-20, local, isolated throwaway containers)

| Suite | Command | Result |
|---|---|---|
| Unit (config, OAuth URL/PKCE/cookie, retry/breaker, provider classification, MIME, outbox classify, CORS `Allow`, pyjson) | `tools/dev/cargo.sh test -p integrations-svc --lib` | **40 passed** |
| Real PostgreSQL 17, FORCE RLS, non-BYPASSRLS app role, real `bliss-crypto` envelope encryption, in-process provider double | `integrations-svc/tests/run-postgres-tests.sh` | **33 passed**: `delivery` 11, `lifecycle` 12, `oauth_flow` 9, `postgres` (cross-tenant isolation) 1 |
| **Live differential**: real legacy image `task-board/integrations-svc:63ecf26b` vs the Rust binary, same scenarios, real PostgreSQL + Redis (authz guard) + Kafka, TLS mock provider on the real provider hostnames, DB rows decrypted with the **real legacy `Cryptor`** | `integrations-svc/tests/differential/run-differential.sh` | 16 scenarios, **215 steps: 210 identical, 26 differences accepted with written reasons (D-I1..D-I5), 0 unexpected**. Kafka `integration.events.v1` records (key, partition, headers, payload) identical; every decrypted DB table identical |
| Infrastructure failures in the same harness | same script, `infra_phases` | Kafka outage: 3 sends return 200, service stays healthy/ready, outbox buffers, publishes **exactly 3 distinct events** after recovery (legacy identical). Redis outage: authenticated calls keep working (guard fails open in development) - Rust keeps `/healthz` 200, legacy answers 500 (D-I4). Graceful shutdown: SIGTERM with a slow send in flight - request completes `sent`, claim `sent`, exit code 0 within 10 s (legacy identical) |
| Evidence | `docs/migration/rust/evidence/integrations-svc/differential/` | transcripts, `report.json`, `summary.txt`, service logs |

### What the tests cover, mapped to the brief

* **OAuth state mismatch / replay / expiry / cross-browser**: unknown state, wrong or missing cookie, wrong provider, replay, expired state (consumed), cancellation (right and wrong browser), hostile `error=` text, desktop vs web return, `returnTo` URL never honoured.
* **PKCE**: the provider double verifies S256; a wrong challenge is rejected and yields `?error=oauth_failed` with the state consumed and nothing stored (Rust tests and differential).
* **Expired / forged / reused authorization code, wrong client secret, invalid provider token (userinfo 401), 5xx and 429 on the token endpoint**: same redirect and same side effects in both implementations; a code exchange is never retried after the request left.
* **Credential rotation mid-consent** (snapshot), **teammate takeover** refused, **same-owner reconnect** updates in place.
* **Concurrent refresh**: three workers sweep one rotating-refresh-token connection while the provider delays; exactly one provider call, connection stays `connected` (Rust integration). Disconnect and reconnect during an in-flight refresh are never overwritten or resurrected.
* **Token expiry handling**: window, backoff 30 s * 2^n (cap 1 h), 429/5xx/timeout transient, `invalid_grant` terminal, app credentials removed -> `error` with an actionable message.
* **Credential encryption interoperability**: every row the Rust service wrote (tokens, refresh tokens, Slack metadata JSON, external ids, identity handles, activity bodies, org app credentials) was decrypted by the real Python `Cryptor` and compared with what the Python service wrote for the same scenario - identical, including blind-index bytes.
* **Cross-organisation denial**: list/disconnect/send/app-credentials/purge across two orgs, an org-admin of another org, and the same user id under another org (Rust integration + differential).
* **Provider timeout and rate limiting**: read timeouts, 429 with/without Retry-After, Gmail quota-403, Graph 503/504 ambiguity, breaker opening after five failures and failing fast.
* **Duplicate delivery / idempotency**: replay returns the recorded outcome without a second provider call; eight racing requests -> one provider call; ambiguous outcomes stay claimed (409) rather than risk a duplicate.
* **Kafka**: outbox ordering, per-key order on failure, only the refused row charged, dead-letter at 600, oversize quarantine, single drainer, outage buffering and recovery on a real broker; `org.deleted` purge on a real broker including noise and redelivery.
* **Graceful shutdown** (above).
* **Not applicable**: webhook signature mismatch / replay / timestamp validation / duplicate webhook delivery - the legacy has no receiver (see scope). `404` parity for every webhook path is tested instead.

### Mutation checks

Four safety properties were deliberately broken one at a time in the Rust source (each rebuilt, run against the real-Postgres suite, then restored from a backup). A test that stays green would be a gap; all four were killed:

| Mutant | Source change | Test that failed |
|---|---|---|
| browser-session binding disabled | callback skips `browser_session_matches` | `state_mismatch_unknown_state_and_browser_binding_are_rejected_without_consuming_the_state` |
| state not consumed | state `DELETE` replaced by a no-op `SELECT` | `state_is_single_use_and_expiry_is_enforced_after_consuming_it` |
| refresh persist unguarded | `AND refresh_token_enc = $5` generation guard dropped | `a_disconnect_or_reconnect_during_a_refresh_is_never_overwritten` |
| send claim ignores prior success | replay of a `sent` claim no longer short-circuits | `a_message_is_sent_once_mirrored_and_announced_and_every_repeat_replays` |

Four mutants is a spot check of the highest-risk properties, not a full mutation-testing run.

## Provider sandbox coverage

**None is real.** No Google, Microsoft or Slack sandbox credentials exist in this environment, and none were requested or used. Every provider interaction in every test above - Rust integration tests (in-process double) and the differential (TLS mock on the real hostnames) - is a **mock** that implements OAuth rules, not the vendors' services. Real-provider parity is therefore **NOT demonstrated** for: Google consent/token/userinfo/revoke and Gmail send; Microsoft token/Graph `me`/chat send (including the `common` tenant path and refresh-token rotation); Slack `auth.test`/`auth.revoke`/`chat.postMessage` payload shapes. Needed to close: a Google OAuth client + test user, an Azure app registration + test tenant user, and a Slack app with a bot token (all test workspaces), supplied by the owner.

## Remaining parity gaps / not done

1. Real-provider sandboxes (above).
2. **Not run: Docker build of the real `rust-services/integrations-svc/Dockerfile`** this session (it compiles a release build inside Docker; the host disk was at 100% earlier, see incident note). The differential ran the debug binary in an equivalent runtime image. `deploy/docker-compose.rust.yml` is unchanged.
3. Prometheus HTTP metrics: **source closed 2026-11-23, never compiled or run.** `bliss_http_metrics::instrument` (outermost layer, so 401/429/413 from the middleware are counted) publishes `http_requests_total{handler,method,status}`, `http_request_duration_seconds`, `http_request_duration_highr_seconds` and `http_requests_inprogress` with the instrumentator's buckets; the `org.deleted` consumer publishes `kafka_consumer_oldest_inflight_event_age_seconds` / `kafka_consumer_last_commit_timestamp_seconds`; `bliss-authz` publishes `authz_check_total`. `http_request_size_bytes` / `http_response_size_bytes` are not ported (no alert reads them). Differential/parity of the series themselves is not yet run.
4. Log format: Rust uses `tracing` JSON, not the byte-exact structlog renderer `bliss-observability` provides; OpenTelemetry tracing and `traceparent` headers are not ported (D-I8).
5. Rate-limit bucket compatibility with slowapi (D-06) and per-route limits: only the 600/min global per-key limit exists in both.
6. KMS KEK provider (D-I6, D-03): Rust refuses `DATA_KEK_PROVIDER=kms`.
7. Multi-replica differential (two replicas of the same implementation racing a refresh) was not run; covered in-process instead (three workers, one database).
8. TLS/SASL Kafka and `rediss://` were not exercised (shared crates carry that gap).
9. GitHub CI has never run (`.github/workflows/rust-services.yml`); nothing here is `CI_VALIDATED`.
10. Legacy quirks deliberately kept: send idempotency key is the Python behaviour (non-UUID ids -> 500), non-object provider `error` bodies are treated as unknown-outcome, `webhookUrl` always null, `webhook_token` still generated and stored.

## Deployment readiness

**Not ready; nothing was deployed or switched.** No production deployment, traffic switch, database change or secret change was made. Status stays **IMPLEMENTATION_IN_PROGRESS**: parity is demonstrated only against mock providers. Prerequisites before any shadow/cutover step: real-provider sandbox runs, the Docker image build + `docker compose` overlay check, owner answers on D-I1..D-I10 (especially D-I6/D-03), and a Prometheus-series decision (gap 3). The Python service and its schema remain the rollback path; the Rust service runs the legacy migrations unchanged.

## Incident note (caused by this work)

At about 04:50 UTC the host's root disk reached 100% because `rust-services/target` had grown to 37 GB. Production Kafka crashed with "No space left on device" and restarted; most consumers recovered, but production Python `integrations-svc-1` and `email-worker-1` kept logging broker name-resolution errors afterwards. I freed 9 GB by deleting only `target/debug/incremental` (rebuildable) and did not touch production containers. The owner should verify those two consumers and consider restarting them. Builds in this session set `CARGO_INCREMENTAL=0`.

## Files changed

`rust-services/integrations-svc/`: `Cargo.toml`, `src/{lib,main,config,app,creds,events,finish,internal,maintenance,middleware,oauth_routes,outbound,pyjson,refresh,validate,workers}.rs`, `src/provider/{mod,http,oauth,slack,gmail,microsoft}.rs`, `tests/{common/mod,common/fake,oauth_flow,lifecycle,delivery}.rs`, `tests/run-postgres-tests.sh`, `tests/differential/{run-differential.sh,driver.py,fake_provider.py,compare.py,migrate.py}`. `rust-services/crates/bliss-auth/src/authenticate.rs` (additive `verify_bearer_with_claims`). `rust-services/Cargo.lock` (new integrations-svc dependencies already in the lock graph). Legacy code untouched.

## Re-audit and source-gap closure, 2026-11-23 (source only; never compiled or executed)

Independent re-read of `app/main.py`, `middleware.py`, `rate_limit.py`, `config.py`, `db.py`, `errors.py`, `events.py`, `org_consumer.py`, `outbox.py`/`outbox_drain.py`/`shared/outbox_dlq`, `refresh_worker.py`, `routes/integrations*.py`, `jobs/prune_event_tables.py` and the shared `org_purge_tables`, `prune_events`, `kafka_lazy_producer` against the Rust source. Routes, refresh phases A/B/C (claim, guarded terminal/persist updates, backoff `min(3600, 30*2^min(n,7))`), outbox drain (advisory lock key, batch 100, oversize quarantine on the same transaction, one charged attempt, 600 attempts), `org.deleted` purge order and DEK-cache purge, and retention targets were found equivalent. Gaps found and closed in source:

| Gap | Change | Files |
|---|---|---|
| `DATA_KEK_VERSION` and `DATA_DEK_CACHE_TTL_SECONDS` ignored (KEK version hard-coded 1, TTL fixed 300 s): a deployment that sets either would wrap/unwrap with the wrong version | read with pydantic semantics (set-but-unparsable fails startup) | `config.rs`, `main.rs` |
| `db_pool_checked_out/idle/max_capacity` gauges never started (alerts read them; sticky-svc did start them) | `db.spawn_pool_gauges(15 s)` | `main.rs` |
| Log format `tracing` default JSON | structlog JSON lines (service-local layer; shared home requested) | `src/structlog_layer.rs`, `main.rs` |
| Kafka headers: legacy adds `traceparent` only when `OTEL_EXPORTER_OTLP_ENDPOINT` is set | env-gated fresh valid header (default none, unchanged) | `src/trace.rs`, `workers.rs`, `config.rs`, `main.rs` |
| `redirect_slashes` (trailing slash on a route => 307) | implemented in the fallback | `app.rs::method_or_not_found` |
| slowapi never limits requests matching no route | limiter skips requests without `MatchedPath` | `middleware.rs` |
| Refresh persist: non-numeric string `expires_in` was silently 0 (legacy `int()` raises, persist retried then backoff) | error | `refresh.rs` |
| D-I1/D-I2/D-I7/D-I9 exact-legacy alternatives | compile-time switches, all `false` (defaults unchanged) | `src/legacy_exact.rs`, `workers.rs::ORG_CONSUMER_LEGACY_OFFSET_RESET` |

Decision records for D-I1..D-I10: [D-I1 .. D-I10: integrations-svc accepted differences (decision records)](OWNER_DECISIONS_REGISTER.md#merged-record-d-i1--d-i10-integrations-svc-accepted-differences-decision-records). None decided.

Not done / found: `/docs`, `/redoc`, `/openapi.json` outside production (legacy serves them; here 404, REQUESTS.md question 2); the shared Kafka producer's FNV-1a partitioner differs from the legacy aiokafka murmur2 (spec in `sticky-svc/REQUESTS.md` item 3; the differential's two keys coincide at 3 partitions, so it never saw it; affects `integration.events.v1` per-key ordering in a mixed rollout); `http_request_size_bytes`/`http_response_size_bytes` (no alert reads them); uvicorn access log lines and Python tracebacks in logs; `X-Forwarded-Proto` scheme rewriting (only affects the 307 URL). Uncompiled new/edited files: `config.rs`, `main.rs`, `app.rs`, `middleware.rs`, `workers.rs`, `refresh.rs`, `lib.rs`, `Cargo.toml`, `src/{legacy_exact,trace,structlog_layer}.rs`. The "40 unit / 33 postgres / 215-step differential" evidence above predates this pass and was not rerun.


---

## Merged record: integrations-svc REQUESTS (for the lead)

> **Former file:** `rust-services/integrations-svc/REQUESTS.md` (last modified 2026-11-25, SHA-256 `00a94d1a5df23645…`). Merged into this document on 2026-11-26; the text below is the original, verbatim apart from heading levels (+1) and relative link targets. File names and statements inside it describe the state at its original date.

Nothing below was compiled. Shared crates, `Cargo.toml` (workspace) and `Cargo.lock` were not edited.

### LOCK-EDITS

Package `integrations-svc` (`rust-services/integrations-svc/Cargo.toml` already edited):

* added normal dependency: `bliss-observability` (path crate)
* removed: none (`getrandom` and `tracing-subscriber` were already dependencies; `tracing-subscriber`'s `json`/`env-filter` features are now unused by this crate but still enabled)

In `Cargo.lock`, the `integrations-svc` package `dependencies` list gains `bliss-observability`.

### SHARED-CRATE-REQUESTS

1. **`bliss-kafka::producer` partitioner** (cross-service, high importance): the outbox producer here replaces an aiokafka producer (murmur2) with the shared kafka-go-`Hash` (FNV-1a) one; keys map to different partitions in a mixed rollout. Full spec, reference algorithm and vectors are in `rust-services/sticky-svc/REQUESTS.md` item 3. Applies to `integration.events.v1` (key: recipient id).
2. **`bliss-observability` tracing layer**: same as `sticky-svc/REQUESTS.md` item 2 (service-local copy: `src/structlog_layer.rs`).
3. **`bliss-crypto` KMS KEK provider** (only if owner decision D-I6/D-03 says production uses `DATA_KEK_PROVIDER=kms`): `KmsKekProvider` = Vault Transit `wrap`/`unwrap` of the per-org DEK with the legacy key-version semantics (`services/shared/crypto/crypto.py` `KMSKEKProvider`, `build_cryptor`), https only, token auth, `DATA_KMS_BACKEND`, `DATA_KMS_KEY_ID`, `VAULT_ADDR`, `VAULT_TOKEN`. Needs Vault-dev-server tests.
4. **`bliss-http-metrics` size summaries**: not ported here (no alert reads them); when the shared crate provides them (`sticky-svc/REQUESTS.md` item 1) call the same render helper from `/metrics`.

### NEW-CRATES-NEEDED

OpenTelemetry (`opentelemetry`, `opentelemetry_sdk`, `opentelemetry-otlp`, `tracing-opentelemetry`) for real spans/export (D-I8). Not in the lock. An HTTP-client crate for Vault is already available (`reqwest`).

### QUESTIONS

1. D-I1..D-I10: see `docs/migration/rust/decisions/D-I-integrations.md`; the exact-legacy switches are constants in `src/legacy_exact.rs` and `src/workers.rs::ORG_CONSUMER_LEGACY_OFFSET_RESET`, all `false`.
2. `/docs`, `/redoc`, `/openapi.json` (served by the legacy outside production) are NOT implemented here (404). A faithful OpenAPI document needs the request/response models of `app_creds.py`, `oauth.py`, `internal.py`; sticky-svc has the equivalent (`sticky-svc/src/docs.rs`) as a template. Should it be done for a non-production-only feature?
3. The legacy uvicorn runs with `--proxy-headers --forwarded-allow-ips <private ranges>`: it rewrites the client address and scheme from `X-Forwarded-*` for peers in those ranges. The Rust service reads `X-Forwarded-For` itself with the legacy hop rule, and uses `http` in redirect `Location`s; it does not rewrite the scheme from `X-Forwarded-Proto`. Only the trailing-slash 307 URL is affected. Confirm this is acceptable.
