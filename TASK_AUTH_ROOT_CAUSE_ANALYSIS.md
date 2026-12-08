# task-svc and auth-svc capacity: root-cause analysis

Date: 2026-12-08. Scope: `task-svc` and `auth-svc` HTTP capacity under the isolated production-image load tests (image tag `b99459f9`, one replica, 4 CPUs, 1.5 GB). Production was not touched. Every number below was measured in the isolated stack on this host unless it says "analysis" or "estimate".

## Method

* A disposable Compose stack (own Postgres, Redis, Kafka; the production images; no OTel, matching production) was loaded with k6 constant-arrival-rate scripts (`loadtest/k6/exec-task-svc.js`, `exec-auth-svc.js`, and the new `exec-auth-isolation.js`).
* Data: 9,000 tasks (an empty inbox flatters the numbers; the first baseline had one), 150 login accounts, 15,150 directory users.
* CPU attribution: py-spy sampling (GIL holders only) from a sidecar container, driven by a *sequential* request loop so the process was CPU-bound and sample density was ~95%. Raw samples and bucketing scripts were kept outside the repository.
* Every "after" number was re-measured against the same data. One fix (the login admission ticket) was found *because* an isolation test failed after the first fix; the failed intermediate results are reported in the performance comparison.

Test caveats that apply to everything: the test users are `org_admin` (the strict authorization path, a Redis read on every request); one load generator host; run-to-run noise of roughly ±30% on tail latency near saturation (the same 100 req/s task-svc step produced p95 303, 439 and 490 ms in three runs).

## task-svc

### 1. CPU saturation: one Python core is the ceiling

task-svc runs one uvicorn process. The lifespan also starts the outbox poller, the Kafka consumer and the schedule/deadline workers, so a request handler and those workers share one event loop and one GIL. The container showed ~100% of one core at the failure point; the other three of the four allotted CPUs were idle for Python work.

Profile of the baseline code on `/tasks/inbox` (GIL samples, share of total):

| Component | Share |
|---|---|
| `app/routes` (handler code) | 22.0% |
| asyncio machinery | 10.2% |
| SQLAlchemy | 9.8% |
| pydantic | 8.3% |
| FastAPI | 7.9% |
| asyncpg | 4.6% |
| decryption (`crypto.py`) | 4.6% |
| `BaseHTTPMiddleware` + anyio memory streams | ~9.8% (3.9 + 3.1 + 2.8) |
| uvicorn | 3.0% |

Specific, avoidable costs inside that:

* **The inbox built every row twice.** The handler constructed 50 `StickyTaskDTO` models, then FastAPI validated and serialized them again for the response (`BaseModel.__init__` 5.1% and `TypeAdapter.dump_json` 2.8% of all samples are the two largest leaf frames).
* **Four `BaseHTTPMiddleware` layers** (three in auth-svc). Each adds a task and a pair of memory streams per request. Replaced by pure-ASGI middleware with identical behaviour.
* **One sequential decrypt per field** was already batched in the baseline (`decrypt_batch_cached`), but see (4).

Measured consequence (baseline, seeded data): clean at 50 req/s (p95 126 ms); at 100 req/s 38% failures with p95 ≈ 8 s; at 150, 70%; at 200, 84%.

### 2. No admission control: overload became latency, then errors

Nothing bounded in-flight work. Past ~65 req/s the loop could not keep up, requests queued inside the process, latencies grew to 8–25 s, k6 recorded hundreds of dropped iterations, and clients timed out. A request that waits 20 s is worse than one refused in 1 ms: it still consumes the CPU it will finally be given, for a caller that has already gone.

### 3. The misleading `503 redis_unreachable`

*Analysis, confirmed indirectly by the post-fix runs.* The shared authorization guard reads `MGET sentinel / user-version / org-flag` with a 250 ms socket timeout on every request that is strict (admins, and every non-GET). On a saturated loop, asyncio timer callbacks can be dispatched *before* the coroutine that would have consumed a reply that is already sitting in the socket buffer. The Redis call then raises a timeout although Redis answered promptly. The guard classified every exception as `redis_unreachable` and **armed a 1-second fail-fast window — and re-armed it on every subsequent failing call**, so under sustained load the window never closed and every strict request failed closed for as long as the overload lasted. A CPU problem in the service looked like a Redis outage, and a recovered Redis could not be noticed.

Fail-closed behaviour was and remains correct. The defects were the *reason* reported and the *self-perpetuating window*.

Post-fix evidence: across a 200 req/s task-svc run, a 300 req/s directory run and a 40 logins/s run, the services produced 15,980 + 4,606 + 4,250 refusals, all labelled `max_inflight` or `argon2_queue_full`; there were no `authorization_unavailable` responses, no 500s and no tracebacks.

### 4. A latent DEK-cache race (found while optimizing, fixed)

`decrypt_batch_cached` re-checked a TTL cache of data-encryption keys on a worker thread, after `warm_dek_versions` had populated it on the loop. Under load the TTL could lapse in between and the batch raised `CryptoError: DEK ... is not warm`, i.e. a 500 on a request that had done everything right. This is in code that existed before this work; load made it visible.

### 5. Database pool exhaustion surfaced as 500

The pool is 5 + 5 with SQLAlchemy's default 30 s checkout wait. When it ran dry, requests waited up to 30 s and then failed with an unhandled `QueuePool` error (500, internal detail in the log).

## auth-svc

### 6. Login throughput is bounded by Argon2, by arithmetic

Argon2id at m = 64 MiB, t = 3, p = 4 costs ~110–135 ms wall time (measured login p50) on 4 lanes. At the 4-CPU cap the box saturated (~410% CPU) at 12–15 logins/s, i.e. **roughly 0.3 CPU-seconds per login all-in**. 10 logins/s therefore needs about 3 cores of otherwise-idle CPU per replica, and no queueing trick changes that. The task forbids weakening Argon2 and it was not touched (parameters verified unchanged in a test).

The baseline failure was not the cost itself but that it was *unbounded*: every login ran on the default `asyncio.to_thread` executor, shared with every other offloaded call and capped only by the interpreter's default. A burst put dozens of 4-thread, 64 MiB hashes in flight at once.

### 7. A login surge starved every other endpoint, through the DB pool

The decisive finding, established by the isolation test (login 20/s + directory 40/s + `/auth/me` 40/s):

* The whole login handler runs inside `async with engine.begin()`. A login therefore takes a pooled connection **before** its password check and keeps it through the (queued) hash and the session write.
* With a 5 + 5 pool, a few waiting logins hold or queue for every connection. Directory and `/auth/me` need the same pool, so they queue behind logins until the process's in-flight bound is hit.
* Baseline result: login p50 33 s; directory and `/auth/me` returned 503 for 79% of requests with p95 ≈ 9 s, although they cost 10–20 ms each.
* A bounded Argon2 queue *alone* did not fix this (47% of directory/me still 503, login p95 12 s), because the waiting logins were not in the Argon2 queue — they were waiting for a database connection upstream of it. Lowering the hashing threads' CPU priority (`nice`) also made no measurable difference and was removed.

### 8. Directory cost

Profile of the baseline directory handler: `app/service.py` 19.0%, `crypto.py` 14.0%, `prometheus_client` 10.8%, asyncio 7.6%, FastAPI 7.0%, pydantic 6.7%, SQLAlchemy 6.5%, asyncpg 4.0%, `BaseHTTPMiddleware` machinery ~7.9% (2.8 + 2.1 + 3.0). The `crypto` + `prometheus_client` shares are per-field decryption: every user row decrypted several fields individually, each recording a labelled cache-lookup histogram sample. Directory cost scales with organization size, so the test's 15,150-user data set is not a worst case.

Baseline: 50 req/s p95 683 ms; 75 req/s 30% failures; 100, 72%; 150, 80%.

## What was *not* the cause

* **Redis**: lightly used (one MGET per request); not a capacity limit at these rates.
* **Postgres**: averaged 15–30% of a core during the runs.
* **Kafka**: the outbox/consumer workers are idle in these read-only tests.
* **Network/proxy**: tests ran against the services directly (the edge proxy was not in the path).

## Not yet known

* The post-fix CPU profile was not re-collected for the directory handler or the final task-svc build, so the remaining split of the new ceiling is not measured.
* Behaviour with the edge proxy and real clients' keep-alive patterns was not measured.
