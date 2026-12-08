# task-svc and auth-svc remediation: security regression review

Date: 2026-12-08. Method: the new and existing unit suites run in containers from the production images with the working tree mounted read-only (task-svc, auth-svc, shared authorization guard against a real throw-away Redis), the disposable load stack, and review of the diff. **Not run:** the Postgres-backed `tests/integration` suites, the Go/Rust twins, a browser. Where a property rests only on review it says so.

## Verdict

No authentication, authorization, tenant-isolation or secret-handling control was weakened by the changes reviewed here. Six properties were verified by test; four rest on diff review and the unchanged SQL and are marked as such. Residual items are in `TASK_AUTH_REMAINING_RISKS.md`.

## Properties and how each was checked

| # | Property | Result | Evidence |
|---|---|---|---|
| 1 | **Argon2 parameters not weakened** (m = 64 MiB, t = 3, p = 4; type id) | Unchanged | Test `test_argon2_cost_parameters_are_not_below_the_library_defaults`; the running container reports `65536 / 3 / 4`; the diff touches no hasher construction or hash/verify function bodies. |
| 2 | **Password verification result is never altered by overload** | Verified | `PasswordHashingBusy` is raised before any hash starts and is a different exception type from a verify result; test `test_a_busy_bulkhead_is_never_reported_as_a_wrong_password`. HTTP: 503 + `Retry-After`, never 401/403/429 (`test_busy_does_not_look_like_a_login_verdict_or_leak_internals`). |
| 3 | **Overload cannot lock accounts out or leak whether an account exists** | Verified by structure and test | The refusal happens in a dependency, before the handler's identity lookup, before the failed-login counter and before `dummy_verify`. The response is identical for known and unknown emails. Counters and lockout code were not touched. |
| 4 | **Authorization still fails closed** when freshness cannot be established | Verified | `test_every_reason_fails_closed_for_admins_and_writes` (all three reasons × admin GET and member PATCH), plus the pre-existing outage and recovery tests. Member GET is allowed only in the documented degraded mode (`test_member_read_is_allowed_only_as_documented_degraded_mode`). A broken overload probe changes neither decision (`test_a_broken_probe_never_changes_the_decision_or_grants_access`). |
| 5 | **A recovered Redis is noticed** (the window is not re-armed by steady traffic) | Verified | `test_steady_traffic_does_not_rearm_the_window`, `test_recovery_after_the_window_without_any_restart`, `test_overload_does_not_open_the_window_for_other_requests`. |
| 6 | **Error contract stays shared with the Go/Rust twins**: 503 + `authorization_unavailable` | Verified (Python side only) | `test_unavailable_carries_a_retry_hint_and_a_stable_http_contract`. The Rust golden file encodes the old re-arm behaviour and will need regenerating if that parity test is run (see risks). |
| 7 | **Direct-JSON inbox returns exactly what the DTO path returned** | Verified | `test_sticky_json_parity.py`: same parsed body, same key order, unicode/control characters, nulls, participants, empty list. Both paths share one fetch helper, so authorization, org scoping and ordering cannot diverge. |
| 8 | **Tenant isolation unchanged** | Review only | The SQL differs only by `::text` on the participants column and statement caching keyed by status set; `set_org_context` still runs before the query; org and user ids are still bound parameters from the verified principal. The Postgres RLS integration tests were **not** run. |
| 9 | **Decrypted data and keys are not exposed or logged** | Review only | Refusal bodies contain only a code, a fixed message and the request id; test asserts pool/driver text never reaches the caller (`test_pool_timeout_is_503_service_overloaded_with_retry_after`, `test_busy_..._leak_internals`). Log events added (`password_hashing_busy`, `db_pool_exhausted`) carry path, request id and a reason only. DEK handling change passes keys within one request, not stored globally. |
| 10 | **Middleware conversion keeps request ids, security headers and the principal contract** | Verified | `test_asgi_middleware.py` (both services): id generated, honoured when supplied, visible to handlers, returned on success and on `HTTPException` responses; a bad or absent token does **not** reject at the identification layer. (Unhandled-500 responses come from Starlette's outermost handler and never carried these headers, before or after.) |
| 11 | **Admission control cannot be used to inject output** | Verified | `test_a_hostile_request_id_cannot_break_out_of_the_json_body`. Quote and backslash are stripped from the echoed id and `X-Request-Id` is latin-1-encoded with errors ignored. |
| 12 | **Health and metrics stay reachable under overload; WebSockets and lifespan pass through** | Verified | `test_health_and_metrics_are_never_refused`, `test_non_http_scopes_pass_through_untouched`. |
| 13 | **No bypass of CORS/credentials behaviour**: a refusal still carries CORS headers | Review plus load test | Admission control is installed inside CORS in both services; the browser-visible behaviour was **not** exercised with a real browser. |
| 14 | **Capacity is returned on every outcome** (error, cancellation, client disconnect) | Verified | `test_capacity_is_returned_after_every_outcome_...`, `test_cancelled_request_cannot_let_more_hashes_run_than_workers`, `test_a_failing_job_returns_its_slot_...`, `test_the_admission_dependency_releases_on_success_error_and_cancellation`, `test_tickets_are_limited_...released_exactly_once`. |

## Load-test evidence relevant to security

* Over the sustained overloads (task-svc 200 req/s for 120 s; login 40/s for 120 s; directory 300 req/s spike) the services returned only 200 and 503 for the offered traffic. There were **0 five-hundreds, 0 tracebacks, 0 `CryptoError`, 0 restarts**, and no `authorization_unavailable` responses, i.e. nothing was *granted* because it could not be checked, and nothing was *refused as a Redis outage* when Redis was healthy.
* After each overload step, a following low-rate step returned 0% failures at normal latency without any restart (recovery).
* Memory after the sustained overloads: ~100 MiB per service (limit 1.5 GiB).

## Deliberately kept behaviours

* A refused request is retryable and says so (`Retry-After`). Nothing in a refusal body distinguishes *which* internal limit was hit beyond the coarse `service_overloaded` code; the reason is only in metrics and logs.
* The unauthenticated `/metrics` endpoint now exposes the new `overload_*`, `argon2_*` and loop-lag series. They contain counts and timings only; `/metrics` was already unauthenticated and reachable only on the internal network in production.
* Test accounts are `org_admin`, i.e. every authorization check took the strict path; this is the more conservative case for the guard, and a member-only workload would read less Redis.

## Test inventory

New tests: shared guard 12 (`test_authz_classification.py`); task-svc `test_overload.py`, `test_asgi_middleware.py`, `test_sticky_json_parity.py`, `test_pool_exhaustion_http.py`; auth-svc `test_overload.py`, `test_asgi_middleware.py`, `test_password_bulkhead.py`, `test_password_busy_http.py`. Final full-suite counts and results are recorded in the closing section of `TASK_AUTH_PERFORMANCE_COMPARISON.md` ("Final verification").
