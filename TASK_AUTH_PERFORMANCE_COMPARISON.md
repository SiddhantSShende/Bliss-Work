# task-svc and auth-svc: before/after performance comparison

Date: 2026-12-08. Every figure is from the isolated local stack (production images `b99459f9`, working-tree code mounted over them for "after", the untouched image code for "before"); nothing was measured on production. Causes: `TASK_AUTH_ROOT_CAUSE_ANALYSIS.md`; open issues: `TASK_AUTH_REMAINING_RISKS.md`.

## How to read the numbers

* **Setup**: one replica = one uvicorn process, 4 CPUs, 1.5 GB, Postgres 6 CPUs, Redis, Kafka, constant-arrival-rate k6, 30 s per step unless stated, no OTel (matches production).
* **"shed"** = requests refused with a fast `503 service_overloaded` (after) or failed/timed out (before). Both count as failures below; the *difference* is latency (milliseconds vs tens of seconds) and what happens to everyone else.
* **p95** is the *endpoint* latency (inbox/sticky/directory/login) from k6 custom trends, not including the 150 setup logins each step performs. **Failure %** is the k6 `http_req_failed` rate over *all* requests including those ~150 successful setup logins, so it **understates** the true failure rate by about 5–17% (relative) at these rates. The isolation tables (section 4) count per-scenario requests exactly.
* Run-to-run noise near saturation is about ±30% on tail latency (task-svc 100 req/s: p95 303, 439, 490 ms in three runs). Single figures are not guarantees.
* Task-svc "after, bound 128" rows are an intermediate configuration shown for evidence; the shipped defaults are bound 40 (task-svc) and 32 (auth-svc).

## 1. Target scorecard (one replica, 4 CPUs)

| Service | Target | Result | Met? |
|---|---|---|---|
| task-svc | 150+ req/s per replica | Clean to **85 req/s**; ~100 req/s with ~2% shed; excess shed above that | **No** (single-core ceiling) |
| task-svc | inbox p95 < 250 ms | 45–139 ms up to 85 req/s; 300–490 ms at 100 req/s | Up to ~85 req/s only |
| task-svc | errors < 0.1% | 0.00% at 75, 0.04% at 85; ~2% at 100 (shed) | Up to 85 req/s |
| task-svc | CPU < 75% | Container peaks 100–146% of a 400% allotment (≈1–1.5 cores; the Python process is the bottleneck, not the container cap) | Ambiguous: container 25–37%, but one core saturated |
| auth login | 10+ logins/s | **12/s, 0 failures**; 15/s sheds 11% | **Yes** |
| auth login | p95 < 500 ms | 133 ms at 12/s; 344 ms at 15/s | **Yes** |
| auth login | directory stays responsive during login overload | 0 failures for directory and `/auth/me` at 20 and 40 logins/s | **Yes** |
| auth directory | 75+ req/s | Clean to **60 req/s**; 65 sheds 1.3%; 75 sheds ~6% | **No** (single-core ceiling) |
| auth directory | p95 < 300 ms | 25 ms at 60 req/s; 285 ms at 65; ~470 ms at 75 | Up to 65 req/s |
| auth directory | errors < 0.1% | 0% at 60 | Up to 60 req/s |

Misleading `503 redis_unreachable` under overload: **resolved** (section 6). Overload protection, isolation and observability: **delivered** (sections 3–6).

## 2. One replica

### 2.1 task-svc inbox/sticky (9,000 tasks, 50 rows per page)

| Offered req/s | Before: fail % | Before: p95 (sticky / inbox) | After, bound 128: fail % | After, bound 128: p95 | **After (shipped, bound 40): fail %** | **After (shipped): p95 (inbox / sticky)** |
|---|---|---|---|---|---|---|
| 50 | 0.00 | 33 / 56 ms | 0.00 | 17 ms | – | – |
| 75 | – | – | – | – | 0.00 | 139 / 205 ms |
| 85 | – | – | – | – | 0.04 | 45 / 49 ms |
| 100 | 38.1 | 7.4 / 8.6 s | 0.00 | 453 / 401 ms | 2.1 | 471 / 426 ms |
| 125 | – | – | 0.18 | 1.15 / 1.17 s | 2.1 | 353 / 333 ms |
| 150 | 69.8 | 25.3 / 23.7 s | 12.3 | 1.95 / 1.90 s | 10.8 | 495 / 485 ms |
| 200 | 84.5 | 16.7 / 15.2 s | 39.8 | 2.0 / 1.96 s | 35.1 | 459 / 491 ms |

(Before: `base2-task-*`. At 100–200 req/s k6 also dropped 137, 480 and 819 iterations because it ran out of free connections waiting for responses.) The 100 req/s steps for "after" varied between 303 and 490 ms p95 across three runs.

What the bound buys: with 128 admitted, requests that were admitted waited their turn inside the process (p95 2 s); with 40, the excess is refused in about a millisecond and admitted requests stay near 0.5 s. Total failures are similar, but they fail fast instead of slow.

### 2.2 auth-svc directory (15,150 users, one org of 150 test accounts' tenant)

| Offered req/s | Before: fail % | Before: p95 | After, bound 128: fail % | After, bound 128: p95 | **After (shipped, bound 32): fail %** | **After (shipped): p95** |
|---|---|---|---|---|---|---|
| 25 | 0.00 | 29 ms | 0.00 | 21 ms | – | – |
| 50 | 0.00 | 729 ms | 0.00 | 29 ms | 0.00 | 23 ms |
| 60 | – | – | – | – | 0.00 | 25 ms |
| 65 | – | – | – | – | 1.29 | 285 ms |
| 75 | 30.4 | 3.6 s | 0.00 | 467 ms | 6.04 | 476 ms |
| 100 | 72.1 | 7.9 s | 11.9 | 3.6 s | 12.95 | 411 ms |
| 150 | 80.1 | 20.1 s | 36.4 | 3.0 s | 43.4 | 427 ms |

### 2.3 auth-svc login (shipped config: 2 hashing threads, queue 2, ticket admission)

| Offered logins/s | Before: fail % | Before: p95 | After: fail % | After: p95 |
|---|---|---|---|---|
| 4 | 0.00 | 427 ms | – | – |
| 6 | 0.00 | 239 ms | – | – |
| 8 | 0.00 | 1.17 s | 0.00 | 135 ms |
| 10 | – | – | 0.00 | 163 ms |
| 12 | 0.00 | **11.9 s** | 0.00 | 133 ms |
| 15 | – | – | 11.15 (shed fast) | 344 ms |

Before, a login at 12/s technically succeeded but took ~12 s at the tail, because 12/s exceeded what the shared executor and CPU could serve and everything queued. After, it is served in ~130 ms, and what exceeds capacity is refused instantly. Capacity did not rise materially (Argon2 cost is unchanged); latency and the blast radius did.

## 3. Spike, sustained overload and recovery (one replica, shipped defaults)

| Test | Offered | Result during | Recovery step right after (no restart) |
|---|---|---|---|
| task-svc spike, 20 s | 400 req/s | 75.8% shed; admitted p95 522 ms | 60 req/s: **0.00%**, endpoint p95 19 ms |
| task-svc sustained, 120 s | 200 req/s | 40.6% shed; p95 488 ms; memory ~100 MiB afterwards | 60 req/s: **0.00%**, endpoint p95 54–77 ms |
| directory spike, 20 s | 300 req/s | 74.9% shed; p95 433 ms | 40 req/s: **0.00%**, p95 20 ms |
| login spike, 20 s | 60 logins/s | 70.4% shed; p95 373 ms | 8/s: **0.00%**, p95 152 ms |
| login sustained, 120 s | 40 logins/s | 66.7% shed (≈ 13/s served); p95 354 ms | 8/s: **0.00%**, p95 132 ms |

Over all of these: only `200` and `503` status codes, no 500s, no tracebacks, no `CryptoError`, no restarts, no OOM.

## 4. Isolation: login surge vs directory and `/auth/me` (one replica)

Concurrent scenarios at constant rates, 40 s, exact per-scenario counts. Control = directory 40 + me 40 req/s only.

| Code under test | Login offered | Login ok / 503 | Login p50 / p95 | Directory ok | Directory p95 | `/auth/me` ok | `/auth/me` p95 |
|---|---|---|---|---|---|---|---|
| Before | 20/s | 452 ok / 0 (nothing refused) | **33 s / 49 s** | 313 of 1,527 (79% 503) | 9.5 s | 328 of 1,539 (79% 503) | 9.2 s |
| Argon2 bulkhead only (queue 4, no ticket) | 20/s | 402 / 377 | 1.7 s / 12.5 s | 841 of 1,601 (47% 503) | 1.5 s | 842 of 1,600 (47% 503) | 1.5 s |
| Same, login 40/s | 40/s | 460 / 1,111 | 27 ms / 11.6 s | 444 of 1,600 (72% 503) | 1.2 s | 422 of 1,600 (74% 503) | 1.0 s |
| **Shipped (ticket before DB connection)** | 20/s | 244 / 557 | 184 ms / 834 ms | **1,601 of 1,601** | 423 ms | **1,600 of 1,600** | 390 ms |
| **Shipped**, login 40/s | 40/s | 196 / 1,405 | 194 ms / 774 ms | **1,601 of 1,601** | 668 ms | **1,600 of 1,600** | 696 ms |
| Control (shipped code, no login load) | – | – | – | 1,601 of 1,601 | 33–431 ms* | 1,601 of 1,601 | 24–398 ms* |

\*The control varied by run (33, 183, 431 ms p95 across runs on the same code; the highest was the first run after a container restart). Isolation under surge costs about +0–300 ms p95 on the other endpoints compared with the control, not seconds. A nice-level experiment for the hashing threads gave results indistinguishable from the bulkhead-only row and was dropped.

Login throughput *while the other endpoints are also loaded* is lower than in isolation (≈ 6/s served at 20/s offered, versus 12/s alone): the other two scenarios use about one core, and the surplus is refused quickly rather than slowing them.

## 5. One replica versus two replicas

Two replicas of the shipped code, each at half the offered rate (two k6 processes, one per replica; an ideal load balancer). Postgres, Redis and Kafka shared. "pg conns" is the peak of all Postgres client connections in the stack (all five services share it).

### 5.1 task-svc

Rows compare the **same per-replica load**: one replica at R, versus two replicas at a total of 2R.

| Load per replica | 1 replica: fail % / p95 | 2 replicas (total 2R): fail % / p95 (worse replica) | Postgres CPU peak (2 replicas) |
|---|---|---|---|
| 100 req/s | 2.1 / 426–471 ms | **5.05** / ~530 ms | 161% of 600% |
| 125 req/s | 2.1 / 333–353 ms | 12.3 / 580 ms | – |
| 150 req/s | 10.8 / 485–495 ms | 25.2 / 615 ms | 113% |
| 200 req/s | 35.1 / 459–491 ms | 43.5 / 539 ms | – |

Two replicas sustained **200 req/s in total at ~5% shed**, about twice what one replica sustains cleanly (85), but at equal per-replica load the pair did *worse* than a lone replica from 125 req/s up (12% versus 2%). Not isolated here: the two load generators, Postgres, Redis, the auth-svc and the replicas all share one host and the second replica adds writes to the same Kafka/outbox path; Postgres peaked at 161% of its 600% allowance, so it was not the limit. Treat linear scaling as an expectation, not a measurement. Peak Postgres connections in the whole stack: 36. Both replicas stayed healthy; the second replica's outbox poller and Kafka consumer started without error (idle in these read-only tests).

### 5.2 auth-svc directory

| Load per replica | 1 replica: fail % / p95 | 2 replicas (total 2R): fail % / p95 | pg conns peak |
|---|---|---|---|
| 50 req/s | 0.00 / 23 ms | **0.00** / 20 ms (endpoint) | 26 |
| 75 req/s | 6.04 / 476 ms | 5.25 / 460–472 ms | 32 |
| 100 req/s | 12.95 / 411 ms | 22.9 / 390–472 ms | 37 |

Directory capacity scales with the second replica up to the single-replica knee (100 req/s total clean) and sheds in the same pattern beyond it.

### 5.3 auth-svc login

| Load per replica | 1 replica: fail % / p95 | 2 replicas (total 2R): fail % / p95 | pg conns peak |
|---|---|---|---|
| 8/s | 0.00 / 135 ms | 0.77 / 198–202 ms | 27 |
| 10/s | 0.00 / 163 ms | 0.22 / 153–173 ms | 28 |
| 12/s | 0.00 / 133 ms | 0.88 / 157–235 ms | 28 |
| 15/s | 11.15 / 344 ms | 15.5 / 362–384 ms | 29 |

Login capacity doubles with the second replica (24 logins/s total at p95 ≤ 235 ms, 0.9% shed), as expected for CPU-bound hashing. Peak database connections stayed far below the Postgres limit and at or below 10 per service per replica by construction (pool 5 + 5).

## 6. Error classification and observability

* Under every overload above, refusals were `service_overloaded` (`max_inflight`, `argon2_queue_full`) and, for pool exhaustion, `service_overloaded` too; **0 responses were `authorization_unavailable` and 0 were mislabelled `redis_unreachable`** although Redis was healthy throughout.
* The guard's behaviours (three reasons, no window re-arm, fail-closed preserved) are covered by 12 new unit tests plus the pre-existing outage tests (34 pass).
* New metrics were scraped live: `overload_rejected_total{reason}`, `http_inflight_requests`, `event_loop_lag_seconds`, `argon2_*`.

## 7. Not measured

* The mixed `blisswork.js` profile (needs messaging/notification fixtures) and write paths (task creation, status transitions, outbox/Kafka under load).
* A post-fix CPU profile, and multi-process workers.
* Production-like edge (Caddy), TLS, real clients; browsers.
* Redis or Postgres degradation while loaded (fault injection).

## 8. Final verification

Run in containers from the production images with the working tree mounted read-only and a throw-away Redis:

| Suite | Result |
|---|---|
| shared authorization guard (`services/shared/authz_version/tests`) | 34 passed |
| task-svc (`tests/`, excluding the Postgres-backed `tests/integration`) | 316 passed |
| auth-svc (`tests/`, excluding `tests/integration`) | 993 passed |

`git status`: only the files listed in `TASK_AUTH_REMEDIATION_REPORT.md` were changed by this work (plus the five reports and the new k6 script); unrelated modifications made by another session during this work (`services/messaging-svc`, `packages/app`, `packages/shared`, `docs/`, `.env.prod.example`, auth-svc `feature_control` and its two tests) were left untouched and are not part of this change. No commit, push, image build or deploy was made. The isolated stack is torn down after this report.
