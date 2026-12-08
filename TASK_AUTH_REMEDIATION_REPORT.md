# task-svc and auth-svc capacity remediation: what changed

Date: 2026-12-08. **Source and tests only. Nothing was committed, pushed, built into an image, or deployed, and no production system was read or modified.** All measurement used a disposable local Compose stack (`lt-http-*`) with the production images (`b99459f9`) and the working-tree code mounted over them read-only. Causes: `TASK_AUTH_ROOT_CAUSE_ANALYSIS.md`. Results: `TASK_AUTH_PERFORMANCE_COMPARISON.md`. Safety checks: `TASK_AUTH_SECURITY_REGRESSION.md`. Open items: `TASK_AUTH_REMAINING_RISKS.md`.

Paths are relative to `Bliss-Work/` (the project directory inside the git root).

## Summary of the design

1. **Do less work per request** (task-svc inbox, auth-svc directory, middleware).
2. **Never accept more than can be served**: bound in-flight requests per replica and refuse the excess at once with a retryable `503 service_overloaded` + `Retry-After`.
3. **Bound password hashing and take its place in line *before* a database connection**, so a login surge cannot starve other endpoints.
4. **Report the real reason** a request was refused, without changing what is refused (authorization still fails closed).
5. **Make overload visible** (metrics, structured log events).

No Argon2 parameter, no authorization rule, no API contract (paths, success bodies, success status codes, JSON field names and order) was changed.

## Changes by file

### Shared

| File | Change |
|---|---|
| `services/shared/authz_version/authz_version.py` | The guard now classifies why a Redis check failed: `redis_unreachable` (connection-level error), `redis_timeout` (call timed out at about its limit), `service_overloaded` (timeout that fired much later than its limit, or while this process's event loop is measurably lagging). Only a failure of Redis itself opens the 1 s fail-fast window; the window is **no longer re-armed** by requests that arrive inside it; an overload-caused timeout does not open it. `AuthzUnavailable` carries `retry_after = 1`. Fail-closed rules, HTTP status (503) and code (`authorization_unavailable`) are unchanged, so the Go and Rust twins and the alert rule (`fail_closed_.*`) still match. |
| `services/shared/crypto/crypto.py` | `warm_dek_versions` returns the warmed keys and `decrypt_batch_cached` accepts them, removing a race with the DEK cache TTL (the `CryptoError: DEK ... is not warm` 500s under load). Cache-lookup histogram children pre-bound (the per-lookup label resolution was 10.8% of directory CPU). Decryption semantics (format, key selection, AAD, error type) unchanged. |

### task-svc (`services/task-svc/app/`)

| File | Change |
|---|---|
| `overload.py` (new) | `AdmissionControlMiddleware` (pure ASGI, no queue; `/healthz`, `/readyz`, `/metrics` exempt), `LoopLagMonitor` (50 ms timer; 5 s window), metrics `http_inflight_requests`, `overload_rejected_total{service,reason}`, `event_loop_lag_seconds`, `event_loop_lag_observed_seconds`. |
| `routes/tasks_read.py` | `/tasks/inbox` and `/tasks/sticky` serialize rows straight to JSON (`_sticky_json`) instead of building and re-validating `StickyTaskDTO` models. Same fields, same order, same values (parity test). One shared fetch helper (`_sticky_fetch`) keeps authorization, RLS scoping, ordering and decryption identical across the DTO and JSON paths. SQL text cached per status set. |
| `middleware.py` | All four middlewares converted from `BaseHTTPMiddleware` to pure ASGI; same headers, `request.state` keys and status codes. |
| `main.py`, `auth.py` | Admission control installed just inside CORS (so a 503 still carries CORS headers); loop-lag monitor started/stopped in the lifespan; guard given the overload probe; authorization 503 carries `Retry-After`. |
| `errors.py`, `db.py` | DB pool exhaustion → `503 service_overloaded` + `Retry-After: 1` (was a 500); pool checkout wait 30 s → 5 s (`pool_timeout=5`; pool size unchanged at 5 + 5). |
| `config.py` | `max_inflight_requests` (default **40**), `overload_lag_threshold_s` (0.1). |

### auth-svc (`services/auth-svc/app/`)

| File | Change |
|---|---|
| `overload.py` (new) | Same module as task-svc, `SERVICE = "auth-svc"`. |
| `security/passwords.py` | A **dedicated, bounded Argon2 thread pool and gate** replaces the shared unbounded executor: at most `argon2_max_concurrent` hashes run (default 2), at most `argon2_max_queue` wait (default 2) for at most `argon2_queue_wait_s` (1 s). The permit is returned when the hash thread finishes, not when the request ends, so a client that disconnects mid-hash cannot cause more than the limit to run. A refusal raises `PasswordHashingBusy` before any hashing starts. New `admit()` tickets and the `password_hashing_admission` dependency (see next row). Metrics: `argon2_operation_seconds{op}`, `argon2_queue_wait_seconds`, `argon2_active_operations`, `argon2_queue_depth`, `argon2_admission_rejected_total{reason}`. Hash/verify functions and parameters are untouched. |
| `routes/auth.py` | `/auth/login` takes an admission **ticket before its handler (and so before its pooled DB connection)**. Capacity = running + queue (4 by default), which is also the most logins that can hold a connection at once, against a pool of 10. Without a ticket: immediate `503 service_overloaded` + `Retry-After`, holding nothing. |
| `errors.py` | `PasswordHashingBusy` → `503 service_overloaded` + `Retry-After: 1`, and it does not look like a credential failure (no 401/429, no failed-login counter, no lockout progress, no internals in the body). Pool-timeout handling records `overload_rejected_total{reason="db_pool"}`. |
| `service.py` | Directory decryption is batched per organization: one peek/warm pass and one decrypt call (inline up to 600 fields, on a thread above that) instead of per-field calls. |
| `middleware.py` | Request-id, security-headers and principal middlewares converted to pure ASGI (body-size middleware already was). |
| `main.py`, `security/auth_dep.py` | Admission control inside CORS; loop-lag monitor in the lifespan; guard overload probe; authorization 503 carries `Retry-After`. |
| `config.py` | `argon2_max_concurrent` (2), `argon2_max_queue` (2), `argon2_queue_wait_s` (1.0), `max_inflight_requests` (**32**), `overload_lag_threshold_s` (0.1), each documented in place. |

### Other

* `.env.example`: a commented block documenting the new variables (existing file; no new env files were created; `.env`, `.env.prod` and `.env.prod.example` were not edited by this work; another session has an uncommitted edit in `.env.prod.example`).
* `loadtest/k6/exec-auth-isolation.js` (new): concurrent login/directory/`me` scenarios at independent rates, used to prove isolation.
* Tests (new, in the service test directories): `test_authz_classification.py`, `test_overload.py` (×2), `test_asgi_middleware.py` (×2), `test_sticky_json_parity.py`, `test_pool_exhaustion_http.py`, `test_password_bulkhead.py`, `test_password_busy_http.py`.

## New behaviour clients and operators will see

* `503 {"error":{"code":"service_overloaded",...}}` with `Retry-After: 1` when a replica is full, when the DB pool is exhausted, or when password hashing has no free place. The web client already treats 503 as retryable and distinct from sign-out (see `auth-503-nav-remediation`); this was **not** re-verified in a browser here.
* Dashboards/alerts: `overload_rejected_total` (by `reason`: `max_inflight`, `argon2_queue_full`, `argon2_wait_timeout`, `db_pool`), `http_inflight_requests`, `event_loop_lag_seconds`, the `argon2_*` set. No alert rules were added (the repository's alert files were out of scope for a source-only change); suggested rules are in `TASK_AUTH_REMAINING_RISKS.md`.
* Guard metrics: `fail_closed_redis_timeout` and `fail_closed_service_overloaded` appear alongside `fail_closed_redis_unreachable`. The existing alert matches `fail_closed_.*`, so it still fires for all three.

## Configuration to review before rollout

| Setting | Default | Why this value | Revisit when |
|---|---|---|---|
| `MAX_INFLIGHT_REQUESTS` task-svc / auth-svc | 40 / 32 | Measured: 128 admitted gave 2–19 s tails under overload; 40 / 32 held admitted-request p95 near 0.4–0.5 s, at the price of shedding earlier (≈2% of requests at 100 req/s on one 4-CPU replica). | A replica gets more CPU or a multi-process deployment. |
| `ARGON2_MAX_CONCURRENT` / `_QUEUE` / `_QUEUE_WAIT_S` | 2 / 2 / 1.0 | 2 hashes × 4 lanes ≈ the 4-CPU test cap; queue 2 keeps login's DB-connection footprint at 4 of 10. | More CPUs per replica (raise concurrent, keep concurrent + queue well below the pool). |
| task-svc DB `pool_timeout` | 5 s | A request that cannot get a connection in 5 s is better refused than held for 30 s. | Pool resized. |

## Deliberately not done

* **Multi-process uvicorn (`--workers N`)**: the lifespan runs singleton-style background workers and Prometheus needs multiprocess mode; neither was changed. This is the only way to use more than one core per replica and is the main reason the 150 req/s/replica target is not met (see comparison).
* **Direct-JSON fast path for the directory (`UserDTO`)**: not attempted; it is the next lever for the directory target.
* Rust ports of the changed guard behaviour: out of scope. `rust-services/crates/bliss-authz/tests/python_parity.rs` encodes the *old* re-arm behaviour in golden data; regenerate it if that parity test is run.
* No production replica counts, env files, containers, migrations or databases were touched.
