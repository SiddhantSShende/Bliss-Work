# task-svc and auth-svc capacity, overload protection and hotfixes (Python services)

## Purpose

The authoritative record of HTTP capacity work on the **Python** `task-svc` and `auth-svc` (2026-12-08 to 2026-12-09): the root causes of the load-test failures, what was changed and which settings control it, every measurement that supports a conclusion (with its conditions), the `GET /tasks/{id}/detail` hotfix, the security-regression review, residual risks, open owner decisions, the readiness verdict, and how to re-run the measurements. Audience: engineers deciding what to release, how many processes or replicas to run, and what to measure next. This document replaces twelve root-level reports (listed in [Related documentation](#related-documentation)).

## Scope

In scope: `services/task-svc`, `services/auth-svc`, the shared guard `services/shared/authz_version`, shared crypto and metrics helpers they use, and `loadtest/k6/*`. Out of scope: the Rust ports (the Rust `bliss-authz` crate and Rust auth-svc Argon2 gate are covered in [PERFORMANCE_PROFILING_AND_BENCHMARKS.md](PERFORMANCE_PROFILING_AND_BENCHMARKS.md) and the Rust migration documents), Go services, messaging, and the later whole-system audit in [OPTIMISATION_2026-12.md](OPTIMISATION_2026-12.md) (which cites and corrects some claims below; see [Known limitations](#known-limitations)). Paths below are relative to the project directory `Bliss-Work/` inside the git root.

## Summary and verdict

* **State (as of 2026-12-09):** everything is local, uncommitted (apart from the first remediation, which reached production inside image `e280d680`), nothing staged or pushed. **No production capacity figure exists**: every measurement was taken on a disposable stack, never on production.
* **Verdict at the end of the series: VERIFICATION INCOMPLETE.** The `/detail` hotfix is verified and releasable on its own. The multi-process and auth-svc changes are verified on a disposable stack only and need staging on production-like hardware (section 7).
* **Deployed behaviour (one uvicorn process per replica, two replicas per service):** task-svc sustains about 85 req/s per replica and sheds above ~100; auth directory sustains about 60 req/s; login at the production Argon2 profile sustains at least 20/s. The per-replica targets (task 150 req/s, directory 75 req/s) are met only with two processes per replica or more replicas.
* **Deployed defect:** `GET /tasks/{id}/detail` returns 500 on every call in the deployed build (fixed in the tree, not deployed).
* **Biggest correction between the two series:** the first series measured logins with the *library-default* Argon2 profile (64 MiB, t=3, p=4); production runs m=19456 KiB, t=2, p=1. Every login figure and the "directory stays responsive during a login surge" claim from the first series are stale (sections 5.3, 5.4).

## 1. Problem and root causes

### 1.1 First series (2026-12-08): overload became latency, then errors

Measured on a disposable stack (own Postgres/Redis/Kafka, production images tagged `b99459f9`, one replica = one uvicorn process, 4 CPUs, 1.5 GB), with k6 constant-arrival-rate scripts, 9,000 tasks (an empty inbox flatters the numbers), 150 login accounts, 15,150 directory users. CPU attribution came from py-spy (GIL holders) driven by a sequential request loop (~95% sample density).

| # | Root cause | Evidence |
|---|---|---|
| 1 | **One Python core is the ceiling.** task-svc runs one uvicorn process; its lifespan also runs the outbox poller, Kafka consumer and schedule/deadline workers on the same loop and GIL. The container showed ~100% of one core at the failure point, the other three idle. Inbox profile (share of GIL samples): `app/routes` 22.0%, asyncio 10.2%, SQLAlchemy 9.8%, pydantic 8.3%, FastAPI 7.9%, asyncpg 4.6%, decryption 4.6%, `BaseHTTPMiddleware` + anyio streams ~9.8%, uvicorn 3.0%. | Baseline: clean at 50 req/s (p95 126 ms); at 100 req/s 38% failures, p95 about 8 s; at 150, 70%; at 200, 84%. |
| 1a | The inbox built each row twice (50 `StickyTaskDTO` models, then FastAPI re-validated and serialized them: `BaseModel.__init__` 5.1% + `TypeAdapter.dump_json` 2.8% were the biggest leaf frames). Four `BaseHTTPMiddleware` layers in task-svc (three in auth-svc) each add a task and a pair of memory streams per request. | py-spy |
| 2 | **No admission control.** Past ~65 req/s requests queued inside the process, latencies grew to 8-25 s and clients timed out; a request that waits 20 s still consumes the CPU it is finally given. | k6 dropped hundreds of iterations |
| 3 | **Misleading `503 redis_unreachable`** (analysis, confirmed indirectly by the post-fix runs). The shared guard reads `MGET sentinel / user-version / org-flag` with a 250 ms socket timeout on every strict request (admins, every non-GET). On a saturated loop, timer callbacks can fire before the coroutine that would consume an already-buffered Redis reply, so a timeout is raised although Redis answered. The guard labelled every exception `redis_unreachable` and **armed a 1 s fail-fast window, re-arming it on every failing call**, so under sustained load the window never closed and every strict request failed closed for the whole overload. Fail-closed was and remains correct; the defects were the reason reported and the self-perpetuating window. | Post-fix: 15,980 + 4,606 + 4,250 refusals across three overload runs were all labelled `max_inflight` or `argon2_queue_full`; no `authorization_unavailable`, no 500s. |
| 4 | **Latent DEK-cache race** (pre-existing): `decrypt_batch_cached` re-checked a TTL cache of data-encryption keys on a worker thread after `warm_dek_versions` had populated it on the loop; the TTL could lapse in between and the batch raised `CryptoError: DEK ... is not warm` (a 500). | Load made it visible |
| 5 | **DB pool exhaustion surfaced as 500**: pool 5 + 5 with SQLAlchemy's default 30 s checkout wait, then an unhandled `QueuePool` error. | |
| 6 | **Login throughput bounded by Argon2** (default profile m = 64 MiB, t = 3, p = 4; wall time ~110-135 ms per login on 4 lanes). At a 4-CPU cap the box saturated (~410% CPU) at 12-15 logins/s, about 0.3 CPU-seconds per login all-in. The baseline failure was that hashing was *unbounded*: every login ran on the shared default `asyncio.to_thread` executor. | **Stale for production:** production's profile is ~20x cheaper per lane (section 5.3). |
| 7 | **A login surge starved every other endpoint through the DB pool.** The login handler runs inside `async with engine.begin()`: it takes a pooled connection *before* its password check and holds it through the queued hash and the session write. With a 5 + 5 pool a few waiting logins hold every connection, so directory and `/auth/me` (10-20 ms each) queue behind them. A bounded Argon2 queue alone did not fix it because waiting logins sat upstream of it, waiting for a connection. Lowering hashing threads' CPU priority (`nice`) made no difference and was removed. | Baseline isolation test (login 20/s + directory 40/s + me 40/s): login p50 33 s; directory and `/auth/me` 79% 503. |
| 8 | **Directory cost.** Profile: `service.py` 19.0%, `crypto.py` 14.0%, `prometheus_client` 10.8% (labelled cache-lookup histogram sample per decrypted field), asyncio 7.6%, FastAPI 7.0%, pydantic 6.7%, SQLAlchemy 6.5%, asyncpg 4.0%, `BaseHTTPMiddleware` ~7.9%. Cost scales with organization size. | Baseline: 50 req/s p95 683 ms; 75 req/s 30% failures; 100, 72%; 150, 80%. |

Not causes: Redis (one MGET per request), Postgres (15-30% of a core), Kafka (workers idle in read-only tests), network/proxy (tests hit the services directly).

### 1.2 Second series (2026-12-08/09): what the post-deployment verification added

Measured against the deployed images (`e280d680`, byte-identical to HEAD of `Prod-Sid` at the time, checked by file hashes) with the production Argon2 profile.

1. **Single-process CPU limit (measured).** One uvicorn process on a 4-CPU container saturates one core: task-svc at about 85-100 req/s (CPU 91-102% of 400%), directory at 60-65 req/s. Adding workers moves the limit almost linearly. Per-request loop cost, inferred from the saturation points: inbox/sticky about 10.5 ms; directory (101-user org) about 15 ms; `/auth/me` about 3.5 ms; login about 60 ms (about 34 ms Argon2 on a hash thread, measured mean 40.7 ms under load, plus about 25 ms handler work). No tuning of the single loop was found that closes a 2x gap. A 15,000-user organization costs 150-200 ms of CPU per directory call.
2. **Four workers beat three only slightly** (measured): at 250 req/s both were clean but p99 was 298-324 ms for four against 43 ms for three; at 300 req/s four served 292 against 255. Inferred: four workers on four cores compete with Kafka client threads, the pool sampler and the kernel. Budget N workers on N+1 cores.
3. **Login-surge isolation under the production profile** (measured): the first series' isolation did not hold. With one worker, 20 logins/s beside 40 directory + 40 `/auth/me` per second refused 43% of logins and about 6% of directory/`/auth/me`; raising the in-flight bound from 32 to 128 removed those refusals but median latency rose to 150-170 ms (baseline 7-15 ms) and 58% of logins were still refused. Diagnosis: (a) the offered load exceeds one loop (about 1.2 cores of loop time: 40 x 15 ms + 40 x 3.5 ms + 20 x 25 ms), and at two workers 40 logins/s adds 1.4 cores of hashing, so the test needs about 3 of 4 cores; (b) the in-flight bound counts requests, not cost; (c) login admission tickets (running + queue = 4) are held for the whole request, so when the loop is slow `rate x latency` exceeds 4 and `argon2_queue_full` appears even though the same login rate is clean alone (hash queue wait averaged 0.9 ms); (d) with the heavy default profile excess logins were refused up front and the loop stayed free, so the earlier protection was not a design property.
4. **Prometheus and singleton work under multiple workers** (established by reading and tests): `prometheus_client` is per process, so a scrape returns one worker's numbers; callback gauges vanish in multiprocess mode; gauges without `multiprocess_mode` grow a `pid` label; dead workers' live-gauge files keep being summed. Singleton background work (outbox poller, Kafka consumer, schedule/deadline workers, capacity reporter, authorization reconcile loop, audit-archive exporter) would multiply N-fold; migrations (Postgres advisory lock) and the outbox drain (transaction-level advisory lock) are already serialized, which prevents corruption but not waste, so leader election was needed.
5. **Database** (measured): Postgres peak connections 17 (1 worker) to 46 (4 workers, 300 req/s); Postgres CPU 100-220% of 600% at the highest rates; inbox p50 13-15 ms up to the knee. Not the limit in any run.
6. **Redis** (measured): 24-72 connected clients; no `redis_timeout` / `redis_unreachable` classification triggered.
7. **Admission limits at two workers** (measured/inferred): task-svc shed at 175 req/s with CPU 204-244% of 400%, not at CPU exhaustion; at 200 req/s it shed 21-24% at only about 200-230% CPU. Inferred: the knee is arrival bursts filling per-worker in-flight slots (each worker has its own bound and kernel accept distribution is uneven); three workers cleared 250. Admitted-request p95 stayed under about 550 ms beyond the knee. Bounds were left at 40 / 32 per worker.
8. **Not capacity:** the `/detail` 500 (section 4); `/auth/orgs` bursts (eight simultaneous workspace creations: four 503s, because `/auth/orgs` goes through the Argon2 bulkhead but not the up-front ticket); and unexplained intermittent login shedding at 5, 8 and 15 logins/s in the first ladder (`c1`) that did not recur after `VACUUM (ANALYZE)` (`c3`). The cause of `c1` was never found.

## 2. Remediation made

All changes: no Argon2 parameter, authorization rule or API contract (paths, success bodies and status codes, JSON field names/order) was changed.

### 2.1 First remediation (shipped in image `e280d680`)

Design: do less work per request; never accept more than can be served (bounded in-flight requests per replica, excess refused at once with retryable `503 service_overloaded` + `Retry-After: 1`); bound password hashing and take its place in line *before* a DB connection; report the real reason a request was refused without changing what is refused; make overload visible.

| Area | Change |
|---|---|
| Shared guard `services/shared/authz_version/authz_version.py` | Classifies a Redis failure as `redis_unreachable` (connection error), `redis_timeout` (timed out at about its limit) or `service_overloaded` (timeout that fired much later than its limit, or while the loop is measurably lagging). Only a Redis failure opens the 1 s fail-fast window, and the window is **no longer re-armed** by requests arriving inside it; an overload timeout does not open it. `AuthzUnavailable` carries `retry_after = 1`. Fail-closed rules, HTTP 503 and code `authorization_unavailable` unchanged, so the Go/Rust twins and the `fail_closed_.*` alert still match. |
| `services/shared/crypto/crypto.py` | `warm_dek_versions` returns the warmed keys and `decrypt_batch_cached` accepts them (removes the DEK race); cache-lookup histogram children pre-bound. Decryption semantics unchanged. |
| `app/overload.py` (new, both services) | `AdmissionControlMiddleware` (pure ASGI, no queue; `/healthz`, `/readyz`, `/metrics` exempt); `LoopLagMonitor` (50 ms timer, 5 s window); metrics `http_inflight_requests`, `overload_rejected_total{service,reason}`, `event_loop_lag_seconds`, `event_loop_lag_observed_seconds`. Installed just inside CORS so a 503 carries CORS headers. |
| task-svc `routes/tasks_read.py` | `/tasks/inbox` and `/tasks/sticky` serialize rows straight to JSON (`_sticky_json`) instead of build-and-revalidate; one shared fetch helper `_sticky_fetch` keeps authorization, RLS scoping, ordering and decryption identical across paths; SQL text cached per status set. |
| `middleware.py` (both) | `BaseHTTPMiddleware` layers converted to pure ASGI with identical headers, `request.state` keys and status codes. |
| task-svc `errors.py`, `db.py` | DB pool exhaustion -> `503 service_overloaded` + `Retry-After: 1` (was 500); `pool_timeout` 30 s -> 5 s (pool stays 5 + 5). |
| auth-svc `security/passwords.py` | **Dedicated bounded Argon2 thread pool and gate** replacing the shared executor: at most `ARGON2_MAX_CONCURRENT` hashes run, at most `ARGON2_MAX_QUEUE` wait for at most `ARGON2_QUEUE_WAIT_S`; the permit returns when the hash *thread* finishes (a disconnecting client cannot cause more than the limit to run); refusal raises `PasswordHashingBusy` before any hashing. `admit()` tickets plus the `password_hashing_admission` dependency. Metrics `argon2_operation_seconds{op}`, `argon2_queue_wait_seconds`, `argon2_active_operations`, `argon2_queue_depth`, `argon2_admission_rejected_total{reason}`. |
| auth-svc `routes/auth.py`, `errors.py` | `/auth/login` takes an admission **ticket before its handler (and so before its pooled DB connection)**; capacity = running + queue (4 by default), also the most logins that can hold a connection at once against a pool of 10. No ticket: immediate `503 service_overloaded`. `PasswordHashingBusy` -> 503 and does not look like a credential failure (no 401/429, no failed-login counter, no lockout progress). Pool-timeout handling records `overload_rejected_total{reason="db_pool"}`. |
| auth-svc `service.py` | Directory decryption batched per organization (one peek/warm pass, one decrypt call; inline up to 600 fields, on a thread above that). |
| `main.py`, `security/auth_dep.py`, `config.py` (both) | Admission control, loop-lag monitor in the lifespan, guard overload probe, authorization 503 carries `Retry-After`; settings below. |
| `.env.example` | A commented block documenting the new variables (no env files were created or edited). |
| `loadtest/k6/exec-auth-isolation.js` (new) | Concurrent login/directory/`me` scenarios at independent rates. |

Default settings and why:

| Setting | Default | Reason (measured) | Revisit when |
|---|---|---|---|
| `MAX_INFLIGHT_REQUESTS` task-svc / auth-svc | 40 / 32 (0 disables) | 128 admitted gave 2-19 s tails under overload; 40 / 32 held admitted p95 near 0.4-0.5 s at the price of about 2% shed at 100 req/s on one 4-CPU replica. | More CPU per replica, or multi-process. |
| `ARGON2_MAX_CONCURRENT` / `_MAX_QUEUE` / `_QUEUE_WAIT_S` | 2 / 2 / 1.0 | Two hashes x 4 lanes about the 4-CPU test cap; queue 2 keeps login's DB footprint at 4 of 10 connections. | More CPUs per replica (keep concurrent + queue well below the pool). |
| `OVERLOAD_LAG_THRESHOLD_S` | 0.1 | Loop lag above which a Redis timeout is reported as `service_overloaded`. | |
| task-svc DB `pool_timeout` | 5 s | Refuse after 5 s rather than hold 30 s. | Pool resized. |

New client/operator-visible behaviour: `503 {"error":{"code":"service_overloaded",...}}` + `Retry-After: 1` on in-flight bound, DB pool exhaustion or no free hashing place. The web client treats 503 as retryable and distinct from sign-out (see [../AUTH_REMEDIATION/](../AUTH_REMEDIATION/)); not re-verified in a browser. Guard metrics `fail_closed_redis_timeout` and `fail_closed_service_overloaded` appear beside `fail_closed_redis_unreachable`; the existing alert matches `fail_closed_.*`. No alert rules were added.

Deliberately not done in the first pass: multi-process uvicorn (section 2.2), a direct-JSON path for the directory (`UserDTO`), Rust ports of the guard change.

### 2.2 Second remediation (uncommitted, not deployed)

| # | Change | Default behaviour changes? |
|---|---|---|
| 1 | Fix the 500 on `GET /tasks/{id}/detail` (section 4) | Yes, intentionally |
| 2 | **Opt-in multi-process serving**: `WEB_CONCURRENCY` > 1 for task-svc and auth-svc | **No.** With it unset or 1 every new function is a no-op |
| 3 | Argon2 floor test corrected to the production floor (it previously asserted library defaults, stricter than production, hiding the real profile) | Test only |
| 4 | Separate **sign-up Argon2 bulkhead** `ARGON2_SIGNUP_MAX_CONCURRENT=1`, `ARGON2_SIGNUP_MAX_QUEUE=24`, `ARGON2_SIGNUP_QUEUE_WAIT_S=3.0`, with the hash computed **before** the write transaction takes a DB connection (`service.prehash_for_new_identity`); same 503 contract | Yes (mitigates `/auth/orgs` bursts) |
| 5 | Optional login-priority in-flight reserve `MAX_INFLIGHT_PRIORITY_RESERVE`, **default 0 = off**, with `admission_decisions_total{service,class,decision}` | No (off) |
| 6 | Start-time-aware cleanup of stale `bliss-mp-*` temp directories (restart-safe); `/detail` non-UUID id -> 404; `grant_complimentary._os_user()` fallback; test-harness fixes | Yes (bug fixes) |

**Multi-process design.** `uvicorn` already reads `WEB_CONCURRENCY` and the container command is `exec uvicorn app.main:app ...` with no `--workers`, so enabling it is one environment variable per service, no image or command change.

| Hazard | Handling |
|---|---|
| Per-worker metrics | `app/__init__.py` calls `multiproc.prepare_env()` before `prometheus_client` is imported: sets `PROMETHEUS_MULTIPROC_DIR` to a per-supervisor temp dir (named from supervisor pid and start time) and removes dirs of dead supervisors; the instrumentator's `/metrics` merges worker files. |
| Gauge merge modes | `http_inflight_requests`, `argon2_active_operations`, `argon2_queue_depth`, `db_pool_*` -> `livesum` (container total); `event_loop_lag_seconds`, `kafka_consumer_*`, `audit_archive_*`, `authz_publisher_last_success_timestamp_seconds` -> `livemax`. `db_pool_*` are written every 5 s by `run_pool_sampler` (multiprocess only). |
| Dead workers | `multiproc.reaper` (every 15 s) calls `mark_process_dead`; counters and histograms of dead workers are kept (totals must not go backwards). Bug found and fixed: the reaper re-reaped dead workers forever because it counted any pid with any metric file; it now looks only at live-gauge files. |
| Singleton background work | `multiproc.is_leader()`: exclusive non-blocking `flock` on `leader.lock` in the supervisor directory; the first worker holds it for life; the kernel releases it if the worker dies and uvicorn's replacement takes it. task-svc leader runs poller, Kafka consumer, schedule and deadline workers; auth-svc leader runs the outbox poller, routing consumer, capacity reporter, authorization reconcile loop and audit archive. Every worker serves requests. |
| Per-process bounds multiply | Not changed: each worker has its own admission bound (40 / 32), DB pool (5 + 5) and Argon2 gate (2 + 2). N workers = N x capacity, connections and hash threads. |

Files: `task-svc/app/multiproc.py` and `auth-svc/app/multiproc.py` (deliberately duplicated so services stay independently deployable), both `app/__init__.py`, `app/main.py`, `app/overload.py`, `auth-svc/app/security/passwords.py`, `audit_archive.py`, `authz_publish.py`, `shared/db_pool_metrics/db_pool_metrics.py`, `shared/kafka_stuck_metrics/kafka_stuck_metrics.py`.

Verified: unit tests with real subprocess workers (one leader; no follower becomes leader while it lives; takeover after SIGKILL; supervisors do not share a lock; counter/`livesum`/`livemax`/histogram merge; no `pid` label; reaping idempotent; stale-dir removal; `WEB_CONCURRENCY` parsing safe for `""`, `0`, negative, junk -> 1); live on a disposable stack (two workers, `leader: true` on one; `db_pool_max_capacity` = 20; after SIGKILL of the leader a new worker took the lock and the Kafka consumer reconnected in about 7 s, `/healthz` stayed up, dead gauge files removed; `docker stop` ran both workers' shutdown, exit 0, 1.1 s). Not verified: auth-svc leader takeover live (unit only), production traffic and the edge proxy.

**Considered and not done:** removing the Argon2 gate, raising concurrency to 128, an unbounded queue, raising the in-flight bounds (it removed directory 503s only by a tenfold median-latency rise), cost-aware admission, a direct-JSON directory path (the next single-process lever), `/auth/orgs` admission ticket (a product decision), regenerating the Rust parity golden (see 6.3).

**Recommended settings if the owner enables multi-process** (disposable-stack evidence only): `WEB_CONCURRENCY=2` for both services, **on one replica first** (task-svc 2 gave 150 req/s clean at 46% of a 4-CPU budget, 3 gave 250 at 65% but takes three cores from a host shared by about 28 containers; auth-svc 2 gave directory 125 req/s and login 30/s clean). Cost per extra worker: about 130-200 MiB per service, up to 10 more DB connections per service, one more core when busy. The host's history (hypervisor power-offs under parallel load, ballooned RAM) argues for watching memory and CPU.

## 3. Measurements

### 3.0 Conditions

| | First series (2026-12-08) | Second series (2026-12-08/09) |
|---|---|---|
| Images | `b99459f9`; "after" = working-tree `app/` mounted over them | `e280d680` (deployed); working-tree `app/` and two shared modules mounted for multi-process rows (`c1`-`c3` used unmodified images) |
| Hardware | One replica = one uvicorn process, 4 CPUs, 1.5 GB; Postgres 6 CPUs; Redis; Kafka; one load-generator host | One shared 32-core host; compose project `lt2`; auth-svc cores 0-3, task-svc 8-11, Postgres 18-23 (6 cores, `max_connections` 1000), Redis 24-25, k6 28-31; each service container capped at 4 CPUs; host otherwise idle |
| Argon2 | **Library default (m = 64 MiB, t = 3, p = 4)** | **Production (m = 19456 KiB, t = 2, p = 1; from `.env.prod.example`)** |
| Data | 9,000 tasks, 150 accounts, 15,150 directory users | 150 organizations, 9,000 tasks, 15,150 directory users; 141 accounts in ordinary orgs (about 101 users each), 3 in one large org (directory about 6 req/s per core); `VACUUM (ANALYZE)` after seeding |
| Generator | `exec-task-svc.js`, `exec-auth-svc.js`, `exec-auth-isolation.js`; 30 s steps; failure % is k6 `http_req_failed` over all requests including ~150 setup logins, so it understates true failure by about 5-17% (relative) | `exec2.js` (new): 15 s ramp then 40 s hold, only hold-phase requests counted, status classes 200 / 429 / 503 / other; isolation runs use `exec-auth-isolation.js` (40 s) |
| Accounts | All `org_admin` (strict guard path: one Redis `MGET` per request; the later audit shows members pay the same MGET) | same |

Common: no OTel (matches production); "shed" = fast `503 service_overloaded` (after) or failed/timed out (before); run-to-run noise near saturation about +/-30% (task-svc 100 req/s: p95 303, 439, 490 ms in three runs). Single figures are not guarantees.

### 3.1 First series: before/after, one replica (**stale for login; capacity figures reproduced in the second series**)

**Targets (one 4-CPU replica, one process):**

| Service | Target | Result | Met |
|---|---|---|---|
| task-svc | 150+ req/s per replica | clean to 85 req/s; about 100 with ~2% shed | No |
| task-svc | inbox p95 < 250 ms | 45-139 ms up to 85 req/s; 300-490 ms at 100 | up to ~85 |
| task-svc | errors < 0.1% | 0.00% at 75, 0.04% at 85; ~2% at 100 | up to 85 |
| task-svc | CPU < 75% | container 100-146% of 400% (one core saturated) | ambiguous |
| login | 10+/s, p95 < 500 ms | 12/s, 0 failures, p95 133 ms; 15/s sheds 11% (p95 344 ms) | Yes (heavy profile) |
| login | directory responsive during login overload | 0 failures at 20 and 40 logins/s | Yes (heavy profile) -- **does not hold at production profile, 5.4** |
| directory | 75+ req/s, p95 < 300 ms, errors < 0.1% | clean to 60 req/s (p95 25 ms); 65 sheds 1.3% (p95 285); 75 sheds ~6% (p95 ~470) | No |

**task-svc inbox/sticky (9,000 tasks, 50 rows per page):**

| Offered req/s | Before: fail % / p95 (sticky / inbox) | After bound 128 (intermediate): fail % / p95 | **After shipped (bound 40): fail % / p95 (inbox / sticky)** |
|---|---|---|---|
| 50 | 0.00 / 33, 56 ms | 0.00 / 17 ms | - |
| 75 | - | - | 0.00 / 139, 205 ms |
| 85 | - | - | 0.04 / 45, 49 ms |
| 100 | 38.1 / 7.4, 8.6 s | 0.00 / 453, 401 ms | 2.1 / 471, 426 ms |
| 125 | - | 0.18 / 1.15, 1.17 s | 2.1 / 353, 333 ms |
| 150 | 69.8 / 25.3, 23.7 s | 12.3 / 1.95, 1.90 s | 10.8 / 495, 485 ms |
| 200 | 84.5 / 16.7, 15.2 s | 39.8 / 2.0, 1.96 s | 35.1 / 459, 491 ms |

At 100-200 req/s the "before" runs also made k6 drop 137, 480 and 819 iterations. What the bound buys: with 128 admitted, admitted requests waited inside the process (p95 2 s); with 40 the excess is refused in about 1 ms and admitted p95 stays near 0.5 s. Total failures are similar; they fail fast instead of slow.

**auth-svc directory (15,150 users):**

| Offered req/s | Before: fail % / p95 | After bound 128: fail % / p95 | **After shipped (bound 32): fail % / p95** |
|---|---|---|---|
| 25 | 0.00 / 29 ms | 0.00 / 21 ms | - |
| 50 | 0.00 / 729 ms | 0.00 / 29 ms | 0.00 / 23 ms |
| 60 | - | - | 0.00 / 25 ms |
| 65 | - | - | 1.29 / 285 ms |
| 75 | 30.4 / 3.6 s | 0.00 / 467 ms | 6.04 / 476 ms |
| 100 | 72.1 / 7.9 s | 11.9 / 3.6 s | 12.95 / 411 ms |
| 150 | 80.1 / 20.1 s | 36.4 / 3.0 s | 43.4 / 427 ms |

**auth-svc login, default Argon2 profile (shipped: 2 hashing threads, queue 2, ticket):**

| Offered /s | Before: fail % / p95 | After: fail % / p95 |
|---|---|---|
| 4 | 0.00 / 427 ms | - |
| 6 | 0.00 / 239 ms | - |
| 8 | 0.00 / 1.17 s | 0.00 / 135 ms |
| 10 | - | 0.00 / 163 ms |
| 12 | 0.00 / **11.9 s** | 0.00 / 133 ms |
| 15 | - | 11.15 (shed fast) / 344 ms |

Capacity did not rise materially (Argon2 cost unchanged); latency and blast radius did.

**Spike, sustained overload, recovery (shipped defaults, no restart between):**

| Test | Offered | During | Recovery step right after |
|---|---|---|---|
| task-svc spike 20 s | 400 req/s | 75.8% shed; admitted p95 522 ms | 60 req/s: 0.00%, p95 19 ms |
| task-svc sustained 120 s | 200 req/s | 40.6% shed; p95 488 ms; ~100 MiB afterwards | 60 req/s: 0.00%, p95 54-77 ms |
| directory spike 20 s | 300 req/s | 74.9% shed; p95 433 ms | 40 req/s: 0.00%, p95 20 ms |
| login spike 20 s | 60/s | 70.4% shed; p95 373 ms | 8/s: 0.00%, p95 152 ms |
| login sustained 120 s | 40/s | 66.7% shed (about 13/s served); p95 354 ms | 8/s: 0.00%, p95 132 ms |

Only `200` and `503` across all of these; no 500s, tracebacks, `CryptoError`, restarts or OOM.

**Isolation, login surge vs directory and `/auth/me` (concurrent, 40 s, exact per-scenario counts; control = directory 40 + me 40 req/s). Default Argon2 profile -- stale:**

| Code under test | Login offered | Login ok / 503 | Login p50 / p95 | Directory ok | Dir p95 | `/auth/me` ok | me p95 |
|---|---|---|---|---|---|---|---|
| Before | 20/s | 452 / 0 | 33 s / 49 s | 313 of 1,527 (79% 503) | 9.5 s | 328 of 1,539 | 9.2 s |
| Bulkhead only (queue 4, no ticket) | 20/s | 402 / 377 | 1.7 s / 12.5 s | 841 of 1,601 (47% 503) | 1.5 s | 842 of 1,600 | 1.5 s |
| Same | 40/s | 460 / 1,111 | 27 ms / 11.6 s | 444 of 1,600 (72% 503) | 1.2 s | 422 of 1,600 | 1.0 s |
| **Shipped (ticket before DB connection)** | 20/s | 244 / 557 | 184 / 834 ms | **1,601 of 1,601** | 423 ms | **1,600 of 1,600** | 390 ms |
| **Shipped** | 40/s | 196 / 1,405 | 194 / 774 ms | **1,601 of 1,601** | 668 ms | **1,600 of 1,600** | 696 ms |
| Control (no login load) | - | - | - | 1,601 of 1,601 | 33-431 ms* | 1,601 of 1,601 | 24-398 ms* |

\*Control varied by run (33, 183, 431 ms; the highest was the first run after a container restart). Login served under concurrent load was about 6/s at 20/s offered (versus 12/s alone). The bulkhead-only rows are the evidence that the ticket was needed.

**One replica vs two (first series, same per-replica load; shared host, unpinned) -- superseded by 3.3:** task-svc 2 replicas at 200 req/s total about 5% shed, but at equal per-replica load worse than a lone replica from 125 req/s (12% vs 2%; 100 req/s: 5.05% vs 2.1%; 150: 25.2% vs 10.8%; 200: 43.5% vs 35.1%); Postgres peaked at 161% of 600%, peak connections 36. Directory: 2 replicas clean to 100 req/s total (50 per replica), 5.25% shed at 75/replica, 22.9% at 100/replica. Login: capacity doubled (24 logins/s total, p95 <= 235 ms, 0.9% shed). The second series attributes the sub-linear task result to host contention rather than the design (3.3), though that is not proven.

### 3.2 Second series: deployed shape (1 replica x N processes), production Argon2

All figures: one 4-CPU container, Argon2 profile production, `err` = 0 unless stated. Latency in ms.

**task-svc (70% inbox / 30% sticky):**

| Config | Offered | Achieved | Shed | Inbox p95 | p99 | CPU (of 400%) |
|---|---|---|---|---|---|---|
| 1 worker | 75 | 75.0 | 0% | 24 | 177 | 97% |
| 1 worker | 85 | 85.0 | 0% | 28 | 42 | 91% |
| 1 worker | 100 | 98.7 | 1.37% | 491 | 777 | 102% |
| 1 worker | 125 | 116.9 | 6.5% | 521 | 714 | 138% |
| 1 worker | 200 | 115.6 | 42% | 523 | 740 | 146% |
| 2 workers | 125 | 125.0 | 0% | 20 | 28 | 159% |
| 2 workers | 150 | 150.0 | 0% | 44 | 368 | 182% |
| 2 workers | 175 | 171.1 / 168.6 | 2.3% / 3.7% | 450 / 497 | 593 / 715 | 204-244% |
| 2 workers | 200 | 152.8 / 157.3 | 23.6% / 21.4% | 535 / 546 | 666 / 657 | 196-228% |
| 3 workers | 150 | 150.0 | 0% | 36 | 305 | 203% |
| 3 workers | 250 | 250.0 | 0% | 29 | 43 | 262% |
| 3 workers | 300 | 255.4 | 14.9% | 471 | 570 | 302% |
| 4 workers | 250 | 250.0 | 0% | 41 | 298 | 329% |
| 4 workers | 300 | 291.8 | 2.75% | 463 | 597 | 393% |

The 2-worker 175 and 200 points were run twice and agree. Sustainable (0% shed) / memory / max served: 1 process 85 req/s, 114 MiB, about 118; 2 processes 150, 248 MiB, about 170; 3 processes 250, 319 MiB, about 255; 4 processes 250, 405 MiB, about 292 (CPU 82%, above the 75% target). The p99 outliers at 150 req/s with two processes (368 ms) and 250 with four (298 ms) are single runs; the same rates at the next count show 43 ms and 41 ms.

**auth-svc directory (ordinary organizations):**

| Config | Offered | Achieved | Shed | p95 | p99 | CPU |
|---|---|---|---|---|---|---|
| 1 worker | 60 | 60.0 | 0% | 23 | 31 | 83% |
| 1 worker | 65 | 64.6 | 0.62% | 69 | 438 | 99% |
| 1 worker | 75 | 74.5 | 0.73% | 91 | 419 | 123% |
| 1 worker | 100 | 86.8 | 13% | 366 | 544 | 132% |
| 2 workers | 75 | 74.8 | 0.33% | 99 | 430 | 131% |
| 2 workers | 100 | 100.0 | 0.07% | 53 | 322 | 141% |
| 2 workers | 125 | 125.0 | 0% | 36 | 75 | 169% |
| 2 workers | 150 | 131.0 | 12.7% | 508 | 675 | 201% |
| 3 workers | 100 | 100.0 | 0% | 21 | 28 | 150% |
| 3 workers | 125 | 125.0 | 0% | 26 | 35 | 175% |
| 3 workers | 150 | 149.2 | 0.5% | 90 | 472 | 250% |
| 3 workers | 200 | 159.9 | 20% | 534 | 659 | 280% |

The 2-worker 75/100 shedding came right after a container recreate (cold caches); treat as cold-start noise. Sustainable: 1 process 60 (182 MiB, max about 87), 2 processes 125 (306 MiB, about 131), 3 processes 125 (385 MiB, about 160). A 15,000-user org costs 150-200 ms of CPU per call: 5 req/s clean, 10 req/s sheds 37% with p50 3.9 s (one process). **Production's organization-size distribution is unknown.**

**auth-svc login (production Argon2, ordinary accounts):**

| Config | Offered /s | Achieved | Shed | p50 | p95 | p99 | CPU |
|---|---|---|---|---|---|---|---|
| 1 worker | 10 | 10.0 | 0% | 70 | 86 | 140 | 85% |
| 1 worker | 15 | 15.0 | 0% | 67 | 80 | 90 | 95% |
| 1 worker | 20 | 20.0 | 0% | 74 | 85 | 91 | 158% |
| 2 workers | 30 | 30.0 | 0% | 63 | 88 | 140 | 225% |
| 2 workers | 40 | 39.8 | 0.5% | 66 | 90 | 152 | 255% |
| 2 workers | 60 | 54.1 | 9.75% | 79 | 125 | 216 | 374% |
| 3 workers | 40 | 40.0 | 0% | 69 | 86 | 97 | 303% |
| 3 workers | 60 | 58.1 | 3.1% | 74 | 108 | 203 | 372% |

Login was not driven past 20/s at one worker (20/s is a lower bound). About 0.6 core per 10 logins/s. Memory: 233 MiB (1 process), 346 (2), 470 (3).

**Login-surge isolation (directory 40/s + `/auth/me` 40/s throughout), production Argon2 -- percent of requests refused:**

| Config | Logins offered | Login 503 | Directory 503 | `/auth/me` 503 | Dir p95 |
|---|---|---|---|---|---|
| 1 worker | 0 (baseline) | - | 0% | 0% | 22 |
| 1 worker | 20/s | 43% | 5.9% | 5.8% | 366 |
| 1 worker | 40/s | 75% | 10.8% | 9.9% | 331 |
| 1 worker | 80/s | 90% | 23.5% | 23.9% | 296 |
| 2 workers | 0 | - | 0% | 0% | 21 |
| 2 workers | 20/s | 18% | 0.25% | 0.37% | 338 |
| 2 workers | 40/s | 44% | 11.8% | 11.4% | 482 |
| 2 workers | 80/s | 72% | 15% | 15% | 442 |
| 1 worker, bound 128 (diagnostic) | 20/s | 57% | 0% | 0% | 481 (p50 161) |
| 1 worker, bound 128 | 40/s | 82% | 0% | 0% | 466 (p50 173) |

**Mixed workload (40% inbox, 10% sticky, 10% task detail, 15% directory, 10% `/auth/me`, 5% login, 10% task create; total rate; both services at the stated count; measured after the detail fix):**

| Config | Offered | Achieved | Shed | Inbox p95 | Dir p95 | Login p95 | Create p95 |
|---|---|---|---|---|---|---|---|
| 1 worker | 60 | 60.0 | 0% | 21 | 25 | 120 | 30 |
| 1 worker | 90 | 90.0 | 0% | 26 | 26 | 100 | 42 |
| 1 worker | 120 | 119.9 | 0.08% | 199 | 30 | 102 | 349 |
| 2 workers | 120 | 120.0 | 0.02% | 23 | 23 | 96 | 31 |
| 2 workers | 180 | 180.0 | 0.01% | 33 | 37 | 171 | 54 |
| 2 workers | 240 | 237.3 | 1.10% | 413 | 45 | 148 | 638 |
| 2 workers | 300 | 292.8 | 2.42% | 412 | 85 | 244 | 680 |

CPU at 180 total (2 workers): task-svc 185%, auth-svc 211%, Postgres 170%. Sustainable total: 90 (1 worker), 180 (2 workers).

**Comparison with the first series:** task-svc 1 worker unchanged (85), 2 workers improved (150, opt-in, not deployed); directory 1 worker unchanged (60), 2 workers improved (125); login inconclusive (different Argon2 profile; the production profile meets the 10/s target); "0 directory failures during a login surge" **regressed** (cause is CPU capacity, not misconfiguration); task detail 500 on every call in the deployed build.

### 3.3 Second series, addendum 2026-12-09: topologies, plans, dataset scale (disposable stack, idle host; **replaces** the first series' two-replica results and its "not measured" rows)

Round-robin client; same conditions as 3.0 (second series).

| Topology (replicas x processes) | task 170/s: achieved / shed / inbox p95 | directory 120/s: achieved / shed / p95 | mixed 150/s: shed / inbox p95 / login p95 |
|---|---|---|---|
| 1 x 1 | 113/s / 33% / 530 ms | 81/s / 33% / 409 ms | 2.1% / 447 / 527 ms |
| 1 x 2 | 170/s / 0.03% / 52 ms | 119/s / 1.0% / 260 ms | 0% / 25 / 94 ms |
| 2 x 1 | 168/s / 1.35% / 454 ms | 118/s / 2.1% / 415 ms | 0% / 33 / 102 ms |
| 2 x 2 | 170/s / 0% / 24 ms | 120/s / 0% / 27 ms | 0% / 21 / 82 ms |

Two single-process replicas behave about like one two-process replica at the knee (both about 2 cores of Python); 2 x 2 has headroom at these rates. 170 and 120 were the highest rates driven: the extrapolated clean capacity of 2 x 2 (about 300 task, 250 directory req/s) was **not** tested. This replaces the earlier worry that two replicas scale worse than 2x on this host, but the host was idle, so it says nothing about a shared production host. One earlier topology run was discarded (stale user list: all setup logins 401, zero requests) and is not cited.

**Query plans** (task-svc inbox, `EXPLAIN (ANALYZE, BUFFERS)`, forced-RLS role, synthetic SQL-generated organizations):

| Orgs | Tasks | Assignee rows | Execution (ms) | Shared buffers hit | Seq scans |
|---|---|---|---|---|---|
| 150 | 11,786 | 11,786 | 4.6 | 945 | 0 |
| 500 | 32,786 | 74,786 | 6.1 | 995 | 0 |
| 1,000 | 62,786 | 164,786 | 5.8 | 1,074 | 0 |
| 5,000 | 302,786 | 884,786 | 6.2 | 1,075 | 0 |

Application step at 5,000 orgs on 2 x 2: 170/s task load, 0% shed, inbox p95 26 ms (identical to 150 orgs). Limit: added orgs are small (3 users, 60 tasks) and benchmark users stay in the original orgs, so this proves index paths stay selective as table size grows, not large or skewed tenants. The auth DB held 1,278 organizations during the topology runs (150 load-test orgs plus about 1,100 single-user orgs from burst experiments).

**Database/Redis findings (Postgres 17, `pg_stat_statements` reset per step; the view is cluster-wide):** no N+1 (inbox: 1 query + 1 Redis `MGET` per request, 8,231 / 8,231 at 170/s on 1 x 2, mean query 2.9 ms; directory: 2 queries per request, users 1.29 ms + roles 0.73 ms, 1 Redis `GET` + 1 `MGET`); inbox/sticky/detail use `idx_task_assignees_assignee` + primary-key lookups; the org-slug probe seq-scans `orgs` (about 1,078 orgs, negligible, open D9); buffer hit ratio about 99.99%, 0 deadlocks, 0 ungranted locks, 0 temp files; read-only requests run `BEGIN ... ROLLBACK`, so rollbacks (515k on the auth DB) outnumber commits (112k) by design -- do not alert on it; peak Postgres connections 21-22 (1 x 1) to 24-37 (1 x 2), pools per process 5 + 5 so 2 x 2 is up to 40 per service (production allows 1,000); Redis `MGET` about 6.6-7.4 microseconds per call, 39-61 clients, CPU 3-4%, no hot key.

**`/auth/orgs` burst admission (16 simultaneous creations, six bursts per configuration; small sample):**

| Configuration | Refused (503) of 96 |
|---|---|
| deployed (shared 2 + 2 Argon2 queue) | 30 (31%) |
| shared queue raised to 14 | 13 (13.5%) |
| tree default: separate sign-up bulkhead (1 worker, queue 24, wait 3 s) + hash before DB connection | 9 (9.4%) |
| tree + login reserve 8 | 25 (26%), one burst refused entirely; cause not isolated |

The earlier "4 of 8 refused" was largely produced by the heavy default Argon2 profile in the test environment. Option (2) separate admission and option (3) bounded queue with strict timeout were adopted; the gate was not removed. An integration test sends 60 concurrent creations and asserts every response is 201 or the documented 503 with `Retry-After`.

**Login-priority admission (8 workload patterns, production Argon2; request success %, p95 ms):**

| Config | login 20 + dir 40 + me 40 | login 40 + dir 40 + me 40 | login burst 40 over dir/me | sustained 120 s (login 10, dir 40, me 40) |
|---|---|---|---|---|
| 1 process, no reserve | login 64% / 663, dir 94% / 359 | login 28% / 544, dir 92% / 326 | dir 95% | login 85% / 746, dir 96% / 358 |
| 1 process, reserve 8 | login 53%, dir 73% | login 28%, dir 71% | dir 92% | login 90%, dir 88% |
| 1 process, reserve 8, login queue 6 | login 63%, dir 69% | login 29%, dir 52% | dir 92% | login 98%, dir 86% |
| 2 processes, no reserve | login 96% / 299, dir 99% / 179 | login 61%, dir 94% | dir 98% | login 98% / 348, dir 99% / 95 |
| 2 processes + reserve 8 | login 98% / 222, dir 99% / 102 | login 70%, dir 88% | dir 97% | login 100% / 98, dir 100% / 25 |

Conclusion: at one process the reserve does not remove refusals (it made the 20/40/40 pattern worse for both; in the sustained pattern it moved loss from login to directory); at two processes its effect is mixed. The fix for login-vs-directory interference is CPU. The reserve is implemented, tested, observable and **default off**. Mean Argon2 queue wait was 0.1-0.4 ms except during bursts (16 ms). Single-feature runs (login 20/s, directory 60/s, me 100/s) are in the evidence archive.

## 4. Deployed-state finding: `GET /tasks/{id}/detail` returns 500

* **Defect D1.** At HEAD (`e280d680`) `task_detail` in `services/task-svc/app/routes/tasks_read.py` builds its SQL with `+ ("::text" if participants_text else "")`. `participants_text` is a parameter of the inbox/sticky helper and is undefined in `task_detail`, so every call raises `NameError` before any query runs: 500, independent of data, user, organisation or task state. Cause: a bulk edit of the direct-JSON inbox change also hit the detail query; the first series ran only unit tests for the inbox/sticky paths and not the PostgreSQL integration tests.
* **Found by** the mixed-workload run (every detail request failed, about 10% of the mix) and reproduced against the deployed image with a single request.
* **Production impact:** used when a user opens a terminal-status (completed / ignored / left / missed) task from the unified inbox. A read-only scrape of both production task-svc replicas showed `/tasks/sticky` 197 requests (200), `/tasks/analytics/overview` 19, one 401 and **no `/detail` calls since their last restart** (other metric families were not reviewed; the service is essentially idle). The first user to open such a task gets a 500.
* **Defect D2.** `GET /tasks/<non-uuid>/detail` reached Postgres as an `asyncpg` `DataError` and surfaced as 500; now `404 task not found`.
* **Fix** (one file, +9 / -3 lines): `import uuid`; at the top of `task_detail`, `task_id = str(uuid.UUID(task_id))` with `ValueError` -> `HTTPException(404, "task not found")`; the participants column is now unconditionally `'[]'::json) AS participants` (the driver-decoded JSON the DTO was written for; `task_detail` has no text mode). A pyflakes scan of all `app/` code in both services and the changed shared modules found no other undefined names.
* **Tests:** `tests/test_task_detail_unit.py` (3; no database: query scoped to caller and org, DTO built from a row, malformed id -> 404 without touching the DB) and `tests/integration/test_task_detail_http.py` (12: real Postgres with forced RLS through the FastAPI app; several participants, only the caller, participants with no `user_projection` row, terminal statuses the list endpoints hide, missing task -> 404, unassigned member -> 404, another organisation -> 404, unauthenticated -> 401, malformed id -> 404).
* **Results:** fix applied alone on a clean `git archive HEAD` export: **15 passed**. Same tests on the defective HEAD file: **14 failed, 1 passed** (the pass is the unauthenticated 401, rejected before the handler). Full task-svc suite on the working tree: 691 tests, 690 passed, 1 error (`test_idempotency_migration_compat` needs a Docker socket; NOT RUN).
* **Risks:** the web client's rendering of the detail view was not exercised in a browser; the fix has not been built into an image or run on production-like infrastructure. Stateless, no migration, no config; rollback is redeploying the previous image (restores the 500).
* **Release scope:** exactly `services/task-svc/app/routes/tasks_read.py` plus the two new test files. Do not include the other uncommitted task-svc files (`app/__init__.py`, `app/main.py`, `app/overload.py`, `app/multiproc.py`), which belong to the multi-process work. `deploy-prod` auto-deploys pushes to `Prod-Sid`; nothing was pushed.

## 5. Security regression review

Method: unit suites in containers from the production images with the tree mounted read-only (task-svc, auth-svc, shared guard against a real throw-away Redis), the disposable load stack, and diff review. **Not run in the first review:** Postgres-backed `tests/integration`, the Go/Rust twins, a browser. Verdict: **no authentication, authorization, tenant-isolation or secret-handling control was weakened**; most properties verified by test; items 8, 9 and 13 rest on diff review (marked).

| # | Property | Result | Evidence |
|---|---|---|---|
| 1 | Argon2 parameters not weakened | Unchanged | Test `test_argon2_cost_parameters_are_not_below_the_library_defaults` (later replaced by the production-floor test, section 2.2); the diff touches no hasher construction or hash/verify body. (The first review reported the *test container* at 65536 / 3 / 4, the library defaults; production's profile is lower, 3.0.) |
| 2 | Verification result never altered by overload | Verified | `PasswordHashingBusy` raised before any hash starts, a different type from a verify result; HTTP 503 + `Retry-After`, never 401/403/429. |
| 3 | Overload cannot lock accounts out or leak account existence | Verified | Refusal happens in a dependency before the identity lookup, failed-login counter and `dummy_verify`; identical for known and unknown emails; counters/lockout code untouched. |
| 4 | Authorization still fails closed | Verified | `test_every_reason_fails_closed_for_admins_and_writes` (three reasons x admin GET and member PATCH); member GET allowed only in documented degraded mode; a broken overload probe changes neither decision. |
| 5 | A recovered Redis is noticed | Verified | Steady traffic does not re-arm the window; recovery without restart; overload does not open the window for others. |
| 6 | 503 + `authorization_unavailable` contract shared with Go/Rust twins | Verified (Python only) | Golden file issue in 6.3. |
| 7 | Direct-JSON inbox equals the DTO path | Verified | `test_sticky_json_parity.py`: same body, key order, unicode/control characters, nulls, participants, empty list; one shared fetch helper. |
| 8 | Tenant isolation unchanged | Review only in the first pass | SQL differs only by `::text` on participants and statement caching by status set; `set_org_context` still runs first; org/user ids are bound parameters from the verified principal. Later passes ran the RLS integration tests (task-svc suite passes, auth `test_rls_isolation` passes; section 7). |
| 9 | Decrypted data and keys not exposed or logged | Review only | Refusal bodies contain a code, fixed message and request id; pool/driver text never reaches the caller; new log events carry path, request id, reason only; DEK handling passes keys within one request. |
| 10 | Middleware conversion keeps request ids, security headers, principal contract | Verified | `test_asgi_middleware.py` (both). Unhandled-500 responses come from Starlette's outermost handler and never carried these headers. |
| 11 | Admission control cannot inject output | Verified | Quote and backslash stripped from the echoed id; `X-Request-Id` latin-1-encoded with errors ignored. |
| 12 | Health/metrics reachable under overload; WebSocket/lifespan pass through | Verified | |
| 13 | CORS headers still on refusals | Review plus load test | Admission control installed inside CORS; not exercised in a browser. |
| 14 | Capacity returned on every outcome (error, cancellation, disconnect) | Verified | Several tests (cancelled request cannot let more hashes run than workers; failing job returns its slot; dependency releases on success/error/cancellation; tickets released exactly once). |

Load-test evidence: over the sustained overloads the services returned only 200 and 503 (0 five-hundreds, tracebacks, `CryptoError`, restarts), no `authorization_unavailable` (nothing granted because it could not be checked, nothing refused as a Redis outage while Redis was healthy); a low-rate step after each overload returned 0% failures; memory about 100 MiB per service afterwards.

Deliberately kept: a refusal says it is retryable and does not name which internal limit fired (reason is in metrics/logs only); the unauthenticated `/metrics` now exposes `overload_*`, `argon2_*` and loop-lag series (counts and timings only; it was already unauthenticated and internal-network-only in production); test accounts are `org_admin`.

Test inventory: shared guard 12 new (`test_authz_classification.py`); task-svc `test_overload.py`, `test_asgi_middleware.py`, `test_sticky_json_parity.py`, `test_pool_exhaustion_http.py`; auth-svc `test_overload.py`, `test_asgi_middleware.py`, `test_password_bulkhead.py`, `test_password_busy_http.py`; second pass: `test_multiproc.py` x2 (12-14 each), `test_task_detail_unit.py`, `tests/integration/test_task_detail_http.py`, `shared/db_pool_metrics/tests/test_pool_sampler.py` (4), `shared/authz_version/tests/test_failfast_golden_delta.py`.

## 6. Residual risks and open owner decisions

### 6.1 Targets not met

| Target | Deployed shape (1 process) | With 2 processes |
|---|---|---|
| task-svc 150 req/s per replica, p95 < 250 ms, errors < 0.1%, CPU < 75% | **not met**: 85 | **met**: 150, p95 44 ms, 0% shed, 46% of the container |
| login 10+/s, p95 < 500 ms | **met** (20/s, p95 85) | met |
| directory 75 req/s, p95 < 300 ms, errors < 0.1% | **not met**: 60 | **met**: 125 (ordinary orgs) |
| directory 0% failures during a login surge | **not met** | not met at 40 logins/s (login 20/s: 0.25% refused, not < 0.1%) |

Resource arithmetic (inferred): one Python core per roughly 95 inbox/s or 65 directory/s; login about 0.6 core per 10 logins/s (about 60 ms CPU each); a surge of L logins/s + D directory + M `/auth/me` needs about 0.06 L + 0.015 D + 0.0035 M cores (40 + 40 + 40 needs about 3.2 cores). First-series arithmetic for the heavier default Argon2 profile (stale): about 0.3 CPU-seconds per login, so 10 logins/s needs about 3 spare cores per replica and a 50 logins/s morning peak about 15 cores of auth-svc (e.g. 4 replicas x 4 cores). At the production profile, 50 logins/s is about 3 cores of login CPU (0.6 core per 10/s). Process cost: about 130-200 MiB and up to 10 Postgres connections per service per extra process.

### 6.2 Risks of the first remediation (deployed)

1. In-flight bounds (40 / 32 per process) count requests, not cost: a 150-200 ms large-org directory request takes the same slot as a 3 ms `/auth/me`; a service-wide slowdown fills the bound and turns slowness into refusals (intended trade). Watch `overload_rejected_total{reason="max_inflight"}`; raise the bound if refusals appear at healthy CPU. Raising it trades refusals for latency (directory median 161 ms vs 15 ms at 128).
2. Defaults assume about 4 CPUs per replica; production replicas have **no CPU caps** (the 4-CPU cap was a test device), so check real free cores before tuning.
3. Only `/auth/login` takes an up-front ticket. Change password, MFA step-up, super-admin login and `/auth/orgs` go through the bounded gate but hold a DB connection while they wait (queue depth 2, wait 1 s; sign-up has its own bulkhead since 2.2).
4. auth-svc DB `pool_timeout` is still 30 s (task-svc 5 s); changing it alters failure behaviour of every auth query path and needs its own review.
5. Client retry behaviour on `503 service_overloaded` + `Retry-After: 1` was never exercised in a browser, desktop or mobile client (retry-storm risk); the sign-up client's CAPTCHA re-fetch on 503 was only read statically.
6. The guard's "overloaded" heuristic (Redis timeout > 100 ms late or loop lag > 100 ms) can label a real Redis stall coinciding with a busy loop as `service_overloaded`; the decision (fail closed) is identical, only the label and the window differ (more Redis calls, never a weaker decision).
7. The direct-JSON inbox duplicates the DTO's field list: a new `StickyTaskDTO` field fails the parity test until `_sticky_json` is updated (by design).
8. Redis is a hard dependency of every authenticated request: with Redis stopped for 14 s both services answered 503 to every authenticated request (fail-closed) and recovered within about 1-2 s of Redis returning, without restart (disposable stack).

### 6.3 Rust parity

`rust-services/crates/bliss-authz/tests/data/python_golden.json` was produced from the legacy sticky-svc image, not the current shared module. Running the repository's `oracle_py.py` against the current guard and a throw-away Redis: **all 5,336 decision cases are identical**; **3 of 5 fail-fast sequences differ in exactly the intended way** (requests after Redis recovers and the window expires now succeed instead of failing in a window re-armed by earlier rejected requests; nothing newly fails open). The golden encodes `RearmOnReject` (legacy); the current Python guard, the Go twin and the Rust default use `ProbeAfterWindow`, and `python_parity.rs` pins the legacy policy. The golden was **not regenerated**; the delta is documented by `shared/authz_version/tests/test_failfast_golden_delta.py`. The `redis_timeout` / `service_overloaded` classification has no Rust equivalent; status and error code are unchanged. `cargo test` / the Rust parity run: **NOT RUN** (no toolchain image).

### 6.4 Risks of enabling `WEB_CONCURRENCY` > 1

1. Host resources: each extra process is a core when busy plus 130-200 MiB per service, on a production host shared by about 28 containers on 32 cores with no CPU limits that powered off twice under parallel load. Enable on one replica first.
2. Connections: pools are per process; 2 replicas x 2 processes = 40 per service of 1,000 allowed. Argon2 memory is per process (about 19 MiB per hash x 2 per process at the production profile).
3. **Leader gap:** about 7 s of no outbox/Kafka consumer/schedule/deadline work in that container when the leader dies; no alert checks "no leader" (the stuck-consumer and outbox-lag alerts would fire eventually).
4. A leader replacement rejoins the Kafka group (brief rebalance); a flapping worker repeats it.
5. **D7 (open):** about 24 KiB of Prometheus multiprocess files per *crashed* worker accumulate until the container restarts; unbounded in a crash loop. Cap `/tmp` (size-limited tmpfs) in the container spec.
6. **D8 (open):** `process_*` metrics (CPU, RSS, fds) are absent from `/metrics` in multiprocess mode (a `prometheus_client` limitation); check dashboards before enabling. `event_loop_lag_seconds` becomes the worst worker; `http_inflight_requests` and `db_pool_*` become container totals. None was found in the repository's alert files.
7. **D6 (fixed, not re-verified live):** stale `/tmp/bliss-mp-*` directories survived `docker restart` because the PID is reused and a PID-only liveness check never reclaims them (about 80 KB per restart). Fixed with a start-time-aware check, unit-tested in both services; the disposable stack was torn down before a post-fix restart loop was repeated.
8. Uneven balancing: workers share one listening socket and the kernel chooses; the two-process knee (175 req/s with CPU well below 400%) suggests uneven spread or burst filling of per-worker slots (not verified). Per-worker caches (DEK cache, guard window) are per process; rate limits are Redis-backed (global), but the later audit notes slowapi's Redis client is synchronous with no timeout (see [OPTIMISATION_2026-12_FINDINGS.md](OPTIMISATION_2026-12_FINDINGS.md)).
9. The leader lock needs a writable temp directory and `flock`; works on overlayfs, not tried with a read-only root file system.
10. Duplicate-job prevention for the schedule/deadline workers specifically was not separately exercised (they share the leader lock; outbox and consumer were checked: rows published once across 2 replicas x 2 workers, checked row-by-row with the lease columns).

### 6.5 Other open items

* **D9 (low):** the org-slug probe seq-scans `orgs`; negligible at about 1,078 orgs.
* **D3 / R2:** `/auth/orgs` still refuses beyond a 24-deep queue (same 503 contract); the sign-up client's behaviour on 503 is unverified in a browser.
* **D4 / R3:** login-surge isolation at one process is only fixed by capacity; login-priority or cost-aware admission is not built beyond the default-off reserve.
* Unexplained: the `c1` intermittent login shedding.
* **Not measured:** real edge proxy (Caddy), TLS, WebSocket traffic, other services sharing Postgres/Redis, Redis eviction under memory pressure (`maxmemory` was removed by the owner), Postgres on a separate host, slow-query log or replication on production, browsers, the Go twins, and the Rust services.
* **Another session's uncommitted work shares the tree** (messaging-svc extmail, `packages/app`, `packages/shared`, `docs/`, `.env.prod.example`, auth-svc `feature_control`, `audit_archive.py`, `authz_publish.py`): commit only the files owned by this work and never use `git add -A`; `.env.prod.example` is not part of it. The hotfix was proven independent only by overlaying on a clean HEAD export.
* **Next performance levers** in expected-value order: multi-process workers (needs the leader/metrics work above, now built); a direct-JSON path for the directory `UserDTO`; moving the login transaction so the password check does not hold a DB connection (the failed-login counter and audit event share the transaction); a short per-user cache of the authorization `MGET` (a security decision, deliberately not taken).

### 6.6 Owner decisions (all open)

1. Ship timing of the `/detail` hotfix (alone).
2. Whether to run `WEB_CONCURRENCY=2` and on which replica first.
3. How `/auth/orgs` should behave under bursts (accept 503 + retry, raise the sign-up queue, or add an admission ticket).
4. Whether the login-priority reserve should ever be turned on, or capacity should be added instead.
5. Whether to regenerate the Rust golden from the current guard and switch the parity test to `ProbeAfterWindow`.
6. Alert additions: `increase(overload_rejected_total{reason="max_inflight"}[5m]) > 0` sustained 10 min; `event_loop_lag_seconds > 0.25` for 5 min; `argon2_admission_rejected_total` rate; `argon2_queue_wait_seconds` p95 > 0.5 s; a "no leader" check on Kafka last-commit time if multi-process is enabled; a Grafana panel of `http_inflight_requests` against the bound.

## 7. Production-readiness verdict (end of series, 2026-12-09): VERIFICATION INCOMPLETE

* The **`/detail` hotfix is verified** and small, stateless, migration-free and releasable alone (section 4).
* The **auth-svc and multi-process changes are verified on a disposable stack only** (auth-svc suite 1886 passed, 7 skipped; leader takeover, exactly-once outbox and metrics aggregation checked; four topologies measured). The disposable containers had 4 pinned CPUs and an idle 32-core host; production is a shared host where earlier sessions recorded one effective core for these services. **Nothing supports "ready for production" for the capacity work.**
* Defect status: D1 `/detail` 500 fixed in tree, not deployed; D2 non-UUID 500 fixed in tree; D3 mitigated; D4 confirmed, open at 1 process; D5 integration-test blockers fixed (the external-mail deferral was preserved: `feature.mail.external` stays default-off, no deferred code reactivated or deleted); D6 fixed, not re-verified live; D7, D8, D9 open; D10 documented, golden not regenerated.
* Test gates (all from `Bliss-Work/`, with the sandbox in section 8):

| Gate | Result |
|---|---|
| auth-svc full (unit + integration) | exit 0, **1886 passed, 7 skipped**, 481.67 s (earlier in the series: 993 unit passed in the first pass, 1006 unit + PG integration with 3 failed / 5 errors in the verification pass; those failures are the ones fixed under D5/D3) |
| task-svc full | exit 1: 691 tests, 690 passed, 1 error (`test_idempotency_migration_compat`, needs Docker socket: **NOT RUN**) |
| task-svc detail + multiproc | 28 passed |
| Hotfix on clean HEAD export | 15 passed; defective HEAD file: 14 failed, 1 passed (expected) |
| Shared packages (`authz_version`, `db_pool_metrics`) | 46 passed (earlier: guard 34, crypto 50, kafka_stuck_metrics 5, tracing 9) |
| multiproc tests (after last edit) | task-svc 13, auth-svc 14 passed |
| Static | `ruff check --select F,E9` on 24 changed/new files: 4 F401 findings (2 removed in new tests, 2 pre-existing in HEAD's `test_feature_control.py`); `ast.parse` on 14 changed source files OK |
| Migrations | none in the diff; none applied |
| Image build (`docker build`), Rust `cargo test`/parity, browser/desktop/mobile behaviour on 503, any production-like measurement | **NOT RUN** |

Remaining blockers: no production-like measurement; no image build; Rust parity not run; one task-svc test not run; clients unverified; D6 unverified live and D7/D8/D9 unaddressed; the concurrent working tree; `deploy-prod` auto-deploys any push to `Prod-Sid`.

**Release recommendation.**

* **Ship (if the owner chooses): the `/detail` hotfix only.** Source `services/task-svc/app/routes/tasks_read.py`; tests `services/task-svc/tests/test_task_detail_unit.py` and `services/task-svc/tests/integration/test_task_detail_http.py`. No migration, config or environment change. Rollback: redeploy the previous task-svc image.
* **Do not ship yet (stage on production-like hardware first):** auth-svc `app/security/passwords.py`, `app/config.py`, `app/service.py`, `app/routes/auth.py`, `app/overload.py`, `app/main.py`, `app/multiproc.py` (new), `app/__init__.py`, `app/jobs/grant_complimentary.py` and their tests; task-svc `app/multiproc.py` (new), `app/__init__.py`, `app/main.py`, `app/overload.py`; shared `db_pool_metrics.py`, `kafka_stuck_metrics.py`. `audit_archive.py` and `authz_publish.py` are modified by other work and were not reviewed here.
* **Configuration for the later multi-process release only:** `WEB_CONCURRENCY=2` on one replica first; sign-up bulkhead defaults above; leave `MAX_INFLIGHT_PRIORITY_RESERVE=0`. No production variable was changed. Rollback of multi-process: unset `WEB_CONCURRENCY` and redeploy; no schema or data change is involved.
* **Pre-release tests in the real pipeline:** the two detail test files; full task-svc and auth-svc suites on an image-built tree; a staging run of the 2 x 1 and 1 x 2 shapes on production-sized hardware with `WEB_CONCURRENCY=2`; `docker restart` x 20 checking `/tmp` growth; a Redis stop/start; the sign-up flow in a real browser while the service returns 503.

## 8. Operational instructions: re-running the measurements

All of this is against disposable infrastructure; **do not point it at production** (the production VM was powered off twice under parallel heavy work, `deploy-prod` is wired to pushes of `Prod-Sid`, and the brief forbade uncontrolled load on production). The original `lt-http-*` / `lt2` compose stacks and their helper scripts were kept in a scratchpad and **no longer exist**; rebuild an equivalent stack: Postgres 17 (`max_connections` 1000), Redis 7.4, Kafka 3.9, task-svc, auth-svc (plus messaging-svc and notification-svc for the mixed profile), production images, no OTel; CPU-pin services, Postgres, Redis and k6 to separate cores; seed 150 organizations / 9,000 tasks / about 15,150 directory users and run `VACUUM (ANALYZE)`; set the Argon2 profile to production (m=19456, t=2, p=1) or every login number will be the heavy-profile kind. Note `loadtest/users.json` and the other `users_*.json` fixtures in the repository are separate fixtures from earlier phases.

| Purpose | Script | Invocation (from `loadtest/k6/`) |
|---|---|---|
| Exact-accounting capacity steps (all modes) | `loadtest/k6/exec2.js` (untracked) | `k6 run -e MODE=task\|dir\|login\|me\|mixed -e RPS=85 -e WARM=15 -e HOLD=40 -e LT_USERS=users.json --summary-trend-stats "med,p(95),p(99),max" exec2.js`; env `AUTH_BASE` (default `http://127.0.0.1:8001`), `TASK_BASE` (`:8002`), `ORIGIN`, `LT_PASSWORD`; MODE=mixed uses RPS as the total |
| Login-surge isolation | `exec-auth-isolation.js` | `k6 run -e LOGIN_RPS=20 -e DIR_RPS=40 -e ME_RPS=40 -e HOLD=40s -e LT_USERS=users.json exec-auth-isolation.js` (control: omit `LOGIN_RPS`) |
| First-series task-svc ladder | `exec-task-svc.js` | `CONST_RPS`, `HOLD` (default 30s), `START_RPS`, `PEAK_RPS`, `STAGE`; task-svc only |
| First-series auth ladder | `exec-auth-svc.js` | `-e MODE=login\|directory -e CONST_RPS=... -e HOLD=30s -e LT_USERS=...` |
| Two-replica variants | `exec-task-svc-2replica.js`, `exec-blisswork-2replica-task.js` | per-script headers |
| Broader profile | `blisswork.js` (needs messaging/notification fixtures) | not run in this series |

* **Unit and integration tests (sandbox):** `tools/dev/python-svc-sandbox.sh <service> <pytest args>` from `Bliss-Work/` (disposable Postgres 17 + Redis 7.4 on a Docker `--internal` network, repository mounted read-only, no Docker socket so `testcontainers` tests are skipped/errored and never hidden; refuses to start below 10 GiB MemAvailable). Examples: `tools/dev/python-svc-sandbox.sh auth-svc tests -p no:cacheprovider -o console_output_style=classic -rfE`; `tools/dev/python-svc-sandbox.sh task-svc tests -q -p no:cacheprovider`; `tools/dev/python-svc-sandbox.sh task-svc tests/test_task_detail_unit.py tests/integration/test_task_detail_http.py`; `tools/dev/python-svc-sandbox.sh auth-svc ../shared/authz_version/tests ../shared/db_pool_metrics/tests -p no:cacheprovider`.
* **Hotfix isolation check:** `git archive HEAD` into a scratch tree, overlay only `tasks_read.py` and the two new test files, run the detail tests there; repeat with `git show HEAD:...tasks_read.py` to confirm 14 fail.
* **Rust parity oracle:** `rust-services/crates/bliss-authz` `oracle_py.py` against the current guard and a throw-away Redis, diff with `tests/data/python_golden.json`.
* **Metrics to watch** (per process; container totals in multiprocess mode): `overload_rejected_total{reason}`, `http_inflight_requests`, `event_loop_lag_seconds`, `admission_decisions_total`, `argon2_*`, `fail_closed_*`, `db_pool_*`.
* **Rollout** [AUTH]: staging build, a 24 h watch on the new metrics, then production one replica at a time; **[WRITE]** setting `WEB_CONCURRENCY` or any variable above on production is an owner decision.
* **Raw evidence** (k6 summaries, `pg_stat_statements` captures, plans, matrices, scripts; secrets excluded): `/home/blisswork/projects/task-auth-evidence-2026-12-09.tgz`, outside the repository, the only copy. Includes single-feature runs, `relkill.py` (leader-kill reproduction; its raw timeline for the second pass was not saved) and the invalid wrong-users run under `res/invalid-wrong-users/` (not cited).

## Known limitations

* Everything in sections 3 and 6 is **disposable-stack evidence**: one host, one generator, constant arrival rates, no edge proxy or TLS, accounts all `org_admin`, ordinary organizations of about 101 users, only read-heavy endpoints in the first series (the second series added task create and detail in the mixed profile); the 4-core pinned budget is not the production budget.
* Code under test was the working tree mounted over production images; a fresh image build from HEAD may differ. Run-to-run noise about +/-30%.
* Post-fix CPU profiles (py-spy) were not re-collected for the directory handler or the final task-svc build; the first series' profiles stand.
* Corrections from the later whole-system audit ([OPTIMISATION_2026-12_FINDINGS.md](OPTIMISATION_2026-12_FINDINGS.md), [OPTIMISATION_2026-12.md](OPTIMISATION_2026-12.md)): the first series' framing that only org_admin tokens pay a Redis read is wrong (`AuthzGuard.check` issues the `MGET` for every role; in auth-svc it is two Redis calls); "rate limits are Redis-backed" omits that slowapi's Redis client is synchronous with no timeout; the 12 logins/s figure is stale (use 3.2). That audit also lists the unbounded CAPTCHA render on the event loop, unbounded `/auth/members` and directory `q` walks, and pool-timeout inconsistencies (auth 30 s vs task 5 s) as separate, unmeasured findings.
* The later whole-system audit verified in the tree that the `/detail` fix is present and still undeployed.

## Related documentation

* [PERFORMANCE_PROFILING_AND_BENCHMARKS.md](PERFORMANCE_PROFILING_AND_BENCHMARKS.md) (benchmark register; Rust auth-svc Argon2 gate, outbox, Kafka); [../PERFORMANCE_REMEDIATION_STATUS.md](../PERFORMANCE_REMEDIATION_STATUS.md); [OPTIMISATION_2026-12.md](OPTIMISATION_2026-12.md).
* [../AUTH_REMEDIATION/](../AUTH_REMEDIATION/) (503 is not sign-out; client behaviour); [../OBSERVABILITY-ALERTS.md](../OBSERVABILITY-ALERTS.md) (alert rules); [../operations/DEPLOYMENT_AND_INFRASTRUCTURE.md](../operations/DEPLOYMENT_AND_INFRASTRUCTURE.md) (deploy-prod wiring).
* `.env.example` "Overload protection and password-hashing limits" block documents the variables in section 2.1.
* Retired root reports whose content is here (still in git history where tracked): `TASK_AUTH_ROOT_CAUSE_ANALYSIS.md`, `TASK_AUTH_REMEDIATION_REPORT.md`, `TASK_AUTH_PERFORMANCE_COMPARISON.md`, `TASK_AUTH_SECURITY_REGRESSION.md`, `TASK_AUTH_REMAINING_RISKS.md`, `POST_DEPLOYMENT_CAPACITY_VERIFICATION.md`, `TASK_AUTH_SECONDARY_ROOT_CAUSE_ANALYSIS.md`, `TASK_AUTH_SECONDARY_REMEDIATION_REPORT.md`, `TASK_AUTH_FINAL_CAPACITY_REPORT.md`, `TASK_AUTH_FINAL_RISKS.md`, `TASK_AUTH_FINAL_PRODUCTION_READINESS.md`, `TASK_SVC_DETAIL_HOTFIX_REPORT.md`. The seven that were never committed (`POST_DEPLOYMENT_CAPACITY_VERIFICATION.md`, `TASK_AUTH_FINAL_*`, `TASK_AUTH_SECONDARY_*`, `TASK_SVC_DETAIL_HOTFIX_REPORT.md`) exist only as working-tree files plus this document.

## Last verified

2026-12-09, by consolidating the twelve source reports (written 2026-12-08 and 2026-12-09) and checking the working tree: `tasks_read.py`, `passwords.py`, both `overload.py`, `tools/dev/python-svc-sandbox.sh` modified and uncommitted; `exec2.js`, both `multiproc.py` and both `test_multiproc.py` untracked; `loadtest/k6/` scripts present; HEAD `e280d680`. Measurements were not re-run for this consolidation.
