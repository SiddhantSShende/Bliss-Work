# D-I1 .. D-I10: integrations-svc accepted differences (decision records)

**Status:** specified for owner decision. **Nothing here is decided.** No Rust default was changed to resolve any item. Where reproducing the legacy exactly is cheap and safe, the legacy behaviour exists as a compile-time constant (all `false`) in `rust-services/integrations-svc/src/legacy_exact.rs` (and, for D-I9, `src/workers.rs`), so deciding "reproduce legacy" is a one-line edit plus a rebuild. There is deliberately no environment variable or flag.

STATUS of the code mentioned below: written without a compiler; never compiled or executed. Legacy citations are `services/integrations-svc/app/...:line` in the working copy (image `63ecf26b`). Rust citations are files/symbols under `rust-services/integrations-svc/src/`. The live differential (`docs/migration/rust/evidence/integrations-svc/differential/`) found items 1 to 5; they are mock-provider evidence only.

Summary:

| ID | Rust default today | Switch for exact legacy | Recommendation |
|---|---|---|---|
| D-I1 | 404 `connection not found` | `legacy_exact::D_I1_NON_UUID_CONNECTION_ID_IS_500` (status/body only) | accept Rust |
| D-I2 | `Retry-After` only on 429 | `legacy_exact::D_I2_RETRY_AFTER_ON_SUCCESS` (header present, value approximate) | accept Rust |
| D-I3 | JoinSet completion order | none needed | accept Rust |
| D-I4 | health 200 with Redis down | none (reproducing is harmful) | accept Rust |
| D-I5 | hyper empty 400 | none (not reachable from a middleware) | accept Rust |
| D-I6 | refuses `DATA_KEK_PROVIDER=kms` | none (needs shared `bliss-crypto` work) | owner must answer D-03 first |
| D-I7 | 401 `missing claims` | `legacy_exact::D_I7_INVALID_CLAIM_UUID_IS_500` | accept Rust |
| D-I8 | no header unless `OTEL_EXPORTER_OTLP_ENDPOINT` set (as legacy) | already legacy-shaped | accept; OTel export is a workspace decision |
| D-I9 | `earliest` | `workers::ORG_CONSUMER_LEGACY_OFFSET_RESET` | reproduce legacy (`latest`) only if the owner wants no backfill; otherwise accept |
| D-I10 | no webhook receiver | n/a | accept (nothing to port) |

---

## D-I1: non-UUID id on `DELETE /api/v1/integrations/{id}` (and the literal `DELETE .../app-credentials`)

* **Legacy.** `routes/integrations_disconnect.py:49-50` declares `conn_id: str`; it is bound straight into `WHERE id = :id` (`:72`, `:103`) on a uuid column. PostgreSQL/asyncpg rejects the value, which surfaces as an unhandled exception: HTTP 500 with the generic `internal_error` envelope from `errors.py:_unhandled_exception_handler`. Being raised past the user middleware, that 500 also carries no security headers and no CORS headers. `DELETE /integrations/app-credentials` (no vendor) has no route of its own, so it is this same handler with `conn_id="app-credentials"` (registration order, `routes/__init__.py`), hence also a 500.
* **Rust.** `app.rs::disconnect_connection` parses the id as a UUID and answers 404 `connection not found` (same body a nonexistent id gets). Differential step: accepted difference.
* **Accept the Rust difference.** Cost: a client, script or alert that keys on 500 for bad input sees 404; cross-implementation response comparisons differ on this input class. Benefit: garbage input no longer produces a 5xx (it pollutes the `http_requests_total{status=~"5.."}` alerts and error budgets).
* **Reproduce legacy.** Cost: re-introduces a 5xx reachable by any authenticated caller with a junk path; `ApiError::internal()` gives the legacy status and body but the security-header and CORS omission of the legacy 500 is not reproduced (the Rust layers always add them), so it would still not be byte-identical.
* **Recommendation.** Accept the Rust 404.
* **Code that changes if reproducing:** set `D_I1_NON_UUID_CONNECTION_ID_IS_500 = true` in `legacy_exact.rs` (used in `app.rs::disconnect_connection`). The differential's expected-difference list for the step must be removed.

## D-I2: `Retry-After` on success responses

* **Legacy.** `rate_limit.py:30` `headers_enabled=True`. slowapi then writes `X-RateLimit-*` and `Retry-After` on every response it decorates, including 2xx (observed on the live image). The 429 handler `rate_limit.py:49-58` sets `Retry-After: 60`.
* **Rust.** `middleware.rs::rate_limit_middleware` writes `X-RateLimit-Limit/Remaining/Reset` on success and `Retry-After: 60` only on 429.
* **Accept.** Cost: a client that read `Retry-After` from a 200 (none known) would see it missing. Benefit: none beyond simplicity. `Retry-After` is documented for 429/503/3xx; sending it on 200 is noise.
* **Reproduce.** Cost: the exact slowapi number depends on the `limits` library's window start (first hit of that caller); Rust's windows are clock-aligned, so only the header's presence can match, not its value. The bucket compatibility question is D-06.
* **Recommendation.** Accept. If a consumer is ever found, flip the switch.
* **Code:** `D_I2_RETRY_AFTER_ON_SUCCESS = true` adds `retry-after: <seconds to the end of Rust's current window>` to non-429 responses (`middleware.rs`, inside `rate_limit_middleware`).

## D-I3: completion order of concurrent refreshes

* **Legacy.** `refresh_worker.py:118` `asyncio.gather(*(refresh_one(row) ...))` under a 5-wide semaphore (`:109`).
* **Rust.** `refresh.rs::refresh_due` `JoinSet` under `Semaphore(5)`.
* **Consequence.** The same set of provider calls and database writes happens; only arrival order differs and nothing orders across connections (each row is claimed and written independently).
* **Accept vs reproduce.** Reproducing is not meaningful (task scheduling differs); the cost of accepting is zero. **Recommendation:** accept. No code change.

## D-I4: `/healthz` and `/readyz` while Redis is down

* **Legacy.** The slowapi middleware wraps every route including health. With the limiter's Redis storage down the observed result is HTTP 500 on `/healthz` and `/readyz` (the swallow_errors flag, `rate_limit.py:43`, does not cover that path), while authenticated routes keep working (the authz guard fails open outside production). The image HEALTHCHECK (`Dockerfile:73-74`) calls `/readyz`, so with Redis down the legacy container reports unhealthy.
* **Rust.** The rate limiter treats a Redis error as "no count" (fail-open); health answers 200 (`middleware.rs::RateLimiter::increment` returns `None`).
* **Accept.** Cost: none identified; liveness/readiness no longer depend on the rate-limit store.
* **Reproduce.** Cost: a Redis blip turns a healthy service unhealthy and (with an orchestrator acting on health) restarts or removes replicas, the opposite of the intent of `swallow_errors`. It also cannot be a configuration-free switch without special-casing two routes.
* **Recommendation.** Accept. No code.

## D-I5: invalid `Content-Length`

* **Legacy.** The app-level check (`middleware.py:55-61`) would answer `400 invalid content-length`, but uvicorn's HTTP parser rejects a malformed header first and answers `text/plain` "Invalid HTTP request received." (observed), then closes the connection.
* **Rust.** hyper rejects the request before any middleware runs and answers an empty 400. `middleware.rs::body_size_middleware` keeps its own 400 branch for the legacy app-level text, but it is unreachable for non-numeric values.
* **Accept.** Cost: the 400 body text differs (no client reads it). Status is identical.
* **Reproduce.** Cost: high for no value. A hyper parse failure never reaches a tower layer; matching the body needs a custom connection acceptor or an httparse pre-filter in front of hyper (a new component on the request path).
* **Recommendation.** Accept. No code (no cheap safe path exists; hence no switch).

## D-I6: `DATA_KEK_PROVIDER=kms`

* **Legacy.** `config.py:89,129-148` accepts `dev` or `kms`. With `kms`, `crypto.build_cryptor` builds `KMSKEKProvider` (Vault Transit wrap/unwrap); production validation requires `DATA_KMS_KEY_ID`, VAULT_ADDR/VAULT_TOKEN and an https Vault URL.
* **Rust.** `config.rs::Config::from_env` refuses any provider except `dev` with `not implemented ... (owner decision D-03)`; only `DevKekProvider` exists in `bliss-crypto`. In non-production a bogus provider string is refused too, where the legacy silently fell back to the dev provider (any value other than `kms` builds the dev provider).
* **Consequence of accepting.** A deployment that uses KMS cannot run the Rust service: it must stay on Python. Org DEKs wrapped by Vault could not be unwrapped by the Rust service. The refusal is deliberate and loud (startup failure), never a silent wrong-key decrypt.
* **Consequence of reproducing.** Needs a `KmsKekProvider` in the shared `bliss-crypto` (not editable by this assignment; see `REQUESTS.md`): Vault Transit HTTP client (token auth, TLS verify), `wrap`/`unwrap` with the same key-version semantics, tests against a Vault dev server. Interop with real production wrapped DEKs cannot be verified without access to the production Vault.
* **Recommendation.** The owner first answers D-03 (which KEK provider production actually runs; the working copy has no `docker-compose.prod.yml` and no committed value, so this must be read from the production environment by the owner; unset means `dev`). If production is `dev`, accept and close. If `kms`, schedule the `bliss-crypto` provider before any integrations-svc cutover.
* **Code:** none in this service. (`DATA_KEK_VERSION` and `DATA_DEK_CACHE_TTL_SECONDS`, previously ignored, are now read; see the service report.)

## D-I7: invalid UUID in the `org_id` or `sub` claim

* **Legacy.** `auth.py:128-145` only checks truthiness and `str()` of the claims; the values reach PostgreSQL as uuid parameters (`set_config`/`WHERE org_id = :org`) and fail there: HTTP 500.
* **Rust.** `app.rs::parse_org` / `parse_user` answer 401 `missing claims`.
* **Accept.** Cost: none expected: tokens are minted by auth-svc with UUID claims, so this is reachable only with a forged or foreign-issuer token that passed signature verification. The same choice was made in the other Rust services.
* **Reproduce.** Cost: a verified-but-odd token produces a 5xx and an error log instead of a clean 401.
* **Recommendation.** Accept.
* **Code:** `D_I7_INVALID_CLAIM_UUID_IS_500 = true` makes `claim_uuid_error()` return `ApiError::internal()`.

## D-I8: Kafka headers and tracing

* **Legacy.** `tracing.py:setup_tracing` does nothing unless `OTEL_EXPORTER_OTLP_ENDPOINT` is set (it is not set in the deployment). `outbox_drain.py:114-123` wraps each send in a PRODUCER span and passes `inject_headers()` (`shared/tracing/tracing.py`) as Kafka headers: with tracing off the record has no headers; with it on, a `traceparent` (never `tracestate`) of a fresh root span. The consumer (`org_consumer.py`) never extracts a context.
* **Rust (before).** No header, OTel not ported. **Rust (now).** `src/trace.rs` reads the same variable; unset or empty (the legacy default and the deployment) => no headers, identical to before; set => a fresh valid `traceparent` (`00-<32 hex>-<16 hex>-01`) per record via `workers::KafkaPublisher::with_trace_headers`. Spans are not exported (no OpenTelemetry crate is in the lock).
* **Accept the current state.** Cost: with tracing on, a header refers to a trace that is never exported (orphan ids for a downstream consumer that does extract); no cross-service traces until OTel is ported workspace-wide.
* **Port OpenTelemetry.** Cost: new external crates (`opentelemetry`, `opentelemetry_sdk`, `opentelemetry-otlp`, `tracing-opentelemetry`; listed in `REQUESTS.md` NEW-CRATES-NEEDED), an exporter and collector contract to verify against a real collector, plus HTTP/DB/outbound-HTTP instrumentation parity (`setup_tracing` instruments FastAPI, SQLAlchemy, httpx, asyncpg). A workspace decision (one answer for all services), not an integrations one.
* **Recommendation.** Accept the env-gated header behaviour; decide OTel once for the workspace.
* **Code if OTel is adopted:** replace `trace::new_traceparent` with the active span context; add exporter setup in `main.rs`.

## D-I9: `auth.events` offset reset

* **Legacy.** `org_consumer.py:127` `auto_offset_reset="latest"`: a brand-new `integrations-svc` group starts at the end of `auth.events`, so past `org.deleted` events are never replayed. The production group has committed offsets, so only a new/reset group is affected.
* **Rust.** The shared consumer defaults to `earliest`.
* **Accept (`earliest`).** Cost: a brand-new group replays every historical `org.deleted`; purges are idempotent `DELETE ... WHERE org_id` plus an in-process DEK cache purge, so this is extra work and extra `org_purged` warnings, no wrong data. Benefit: an org deleted while the service was down or the group was recreated is still purged (stronger erasure guarantee than legacy).
* **Reproduce (`latest`).** Cost: an `org.deleted` published before a new group's first assignment is never acted on (crypto-shred already neutralises tokens, but rows persist). Benefit: exact legacy semantics, no startup replay.
* **Recommendation.** Accept `earliest`, because erasure is the purpose of this consumer. If the owner prefers exactness, flip the constant.
* **Code:** `workers::ORG_CONSUMER_LEGACY_OFFSET_RESET = true` makes `spawn_org_consumer` call `Consumer::with_offset_reset(..., "latest")` (already present in `bliss-kafka`).

## D-I10: inbound webhook receiver

* **Legacy.** None. `routes/webhooks.py` was removed (commit `7add122b`); `receives_webhooks` is false for every provider so `webhookUrl` is always null (`routes/integrations.py:28-37`); `main.py` mounts only `router`, `internal_router` and `oauth_router`.
* **Rust.** None; every `/ext/*/webhook*` path answers 404 `{"detail":"Not Found"}` in both (differential).
* **Accept.** Nothing to port. **Build one.** This is a new product surface (signature verification per provider, replay protection, a new table and event contract), not a migration; it needs its own design and owner request.
* **Recommendation.** Accept. No code.
