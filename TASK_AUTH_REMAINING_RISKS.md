# task-svc and auth-svc remediation: remaining risks and open items

Date: 2026-12-08. Status of the work: **implemented and tested locally; not committed, not deployed, not validated on production-like infrastructure.** Read together with `TASK_AUTH_PERFORMANCE_COMPARISON.md`.

## 1. Targets not met (and what would meet them)

| Target | Result (one 4-CPU replica unless stated) | Gap |
|---|---|---|
| task-svc 150+ req/s per replica, inbox p95 < 250 ms, errors < 0.1%, CPU < 75% | Meets the latency and error targets up to **85 req/s** (inbox p95 45–139 ms, 0–0.04% shed). At 100 req/s p95 ≈ 300–490 ms (varies by run) and ~2% is shed; above that the excess is shed. Two replicas together: 200 req/s total at ~5% shed (p95 ≈ 500 ms). | Not met per replica. |
| auth login 10+/s, p95 < 500 ms | **Met**: 12 logins/s, p95 133 ms, 0 failures; 15/s sheds 11% quickly (p95 330 ms). | Met. |
| auth directory 75+ req/s, p95 < 300 ms, errors < 0.1% | Clean to **60 req/s** (endpoint p95 25 ms, 0% shed). 65 req/s: 1.3% shed, p95 285 ms. 75 req/s: p95 ≈ 470 ms, ~6% shed. Two replicas together: 100 req/s clean (p95 117 ms), 150 req/s 5% shed. | Not met per replica. |
| directory stays responsive during a login surge | **Met**: 0 failures for directory and `/auth/me` during 20 and 40 logins/s; baseline failed 79%. | Met. |

**Why the task-svc and directory targets are not met, and what it would take.** Both are CPU-bound on one Python core (uvicorn, one process). Measured ceiling after the changes ≈ 85–100 req/s (inbox) and ≈ 60–65 req/s (directory) per core. 150 req/s per replica needs either ≥ 1.5× fewer CPU-seconds per request or **more than one core of Python per replica**: two uvicorn workers per replica (needs Prometheus multiprocess mode and singleton handling for the outbox poller, Kafka consumer and schedule/deadline workers, none of which was changed), or simply more replicas. With the production topology of two replicas the clean capacity is ~170 req/s for task-svc (2 × 85) and ~120 req/s for the directory (2 × 60) by extrapolation from the one-replica knee, and the measured two-replica task-svc runs did worse than linear above 100 req/s per replica (measured two-replica points: task-svc 200 req/s at ~5% shed; directory 100 req/s clean, 150 at ~5% shed), which meets 150 req/s and 75 req/s as service totals but not per replica. Required resources for the per-replica target, by estimate (not measured): 2 cores of Python per replica for task-svc; 2 for the directory.

**Login resource arithmetic.** About 0.3 CPU-seconds per login all-in (measured saturation at 4 CPUs ≈ 12–15 logins/s). 10 logins/s needs about 3 spare cores per replica; 50 logins/s (a plausible morning peak for a large tenant) needs about 15 cores of auth-svc in total, e.g. 4 replicas × 4 cores. This is intrinsic to Argon2id at the current cost and was not reduced.

## 2. Test-method limits (what the numbers do not prove)

* **Synthetic and single-origin.** One load-generator host, constant arrival rates, 150 accounts, all `org_admin` (strict authorization path, a Redis read per request). No edge proxy, no TLS, no real client keep-alive patterns.
* **Noise.** Near saturation, p95 varied by ±30% between identical runs (task-svc 100 req/s: 303, 439, 490 ms). Treat single figures as ±30%.
* **Data shape.** 9,000 tasks; 15,150 directory users. Directory cost scales with organization size; a 10× larger org is untested.
* **Code under test.** The working tree (HEAD plus uncommitted edits from this and other sessions) was mounted over the `b99459f9` images. Modules outside `app/` (shared libraries other than the two changed here, the dependency set) came from the image. A real image build from HEAD may differ.
* **Only read-heavy endpoints** were load-tested. Task creation, status transitions, the outbox, the Kafka consumer and the schedule workers were idle; their interaction with the changes (and with a second replica's Kafka group) under write load is unmeasured.
* **Unit-level only for the guard classification.** The "late timer" heuristic and the loop-lag probe are verified by tests with scripted clocks and by the absence of mislabelled refusals under load. A genuine Redis slowdown was not induced in the load stack.
* **Postgres-backed integration tests, the Go gateway/messaging twins and a browser were not run.**

## 3. Behavioural risks of the changes

1. **The in-flight bound can refuse legitimate bursts.** Defaults 40 (task-svc) and 32 (auth-svc) were chosen from overload latency measurements on one 4-CPU replica and cost ~2% shed at 100 req/s on task-svc. Neither service has streaming/WebSocket handlers (checked), so slots are held only for request/response time; but a service-wide pause (a slow dependency) makes every request slow and the bound fills quickly, turning a slowdown into refusals. That is the intended trade, but watch `overload_rejected_total{reason="max_inflight"}` after rollout and raise the bound if refusals appear at healthy CPU. Set `MAX_INFLIGHT_REQUESTS=0` to disable.
2. **Defaults assume ~4 CPUs per replica.** `ARGON2_MAX_CONCURRENT=2` suits that. On a larger host login capacity will be under-used; on a smaller or shared one two concurrent 4-lane hashes will contend. Production replicas have no CPU caps (the 4-CPU cap was a test device), so verify the host's real free cores before tuning.
3. **Only `/auth/login` takes an admission ticket.** Other password-check endpoints (change password, MFA step-up, super-admin login) go through the bounded Argon2 gate, which bounds *hashing*, but they still hold a DB connection while they wait (at most ~1 s plus the hash, queue of 2). A coordinated surge on those would shrink the pool available to others, though far less than the old behaviour.
4. **auth-svc DB `pool_timeout` is still the 30 s default** (task-svc is 5 s). Other endpoints that hit a genuinely exhausted pool can still wait long. Changing it was deferred because it alters failure behaviour of every auth-svc query path and needs its own review.
5. **Retry behaviour of clients.** Refusals carry `Retry-After: 1`. The web client's 503 handling was reviewed in an earlier remediation but **not re-tested here**; confirm native clients and the desktop/mobile apps back off and do not retry in a tight loop (the retry-storm risk the task warns about).
6. **The classification heuristic** treats a Redis timeout as "overloaded" when it fires > 100 ms late or the loop lag exceeds 100 ms. A real Redis stall coinciding with a busy loop is labelled `service_overloaded`; the *decision* (fail closed for strict requests) is identical, only the label and the window differ (an overload label does not open the 1 s window, so a failing Redis combined with a starved loop will be re-queried by the next request rather than skipped — more Redis calls, never a weaker decision).
7. **Rust parity.** `rust-services/crates/bliss-authz/tests/python_parity.rs` and its golden data encode the old Python behaviour (window re-armed on every failure). If that parity suite runs in CI it will need regenerating, or the Rust twin the same change. The Rust and Go services were not changed.
8. **Direct-JSON inbox** duplicates the DTO's field list. If `StickyTaskDTO` gains a field, the parity test fails (by design) until `_sticky_json` is updated.
9. **Two replicas, one outbox.** Both replicas ran the outbox poller and Kafka consumer in the 2-replica test with no errors, as in production, but only idle.
10. **Another session's uncommitted work shares the tree.** `git status` was clean (HEAD `0489be81`) when this work began; during it, unrelated edits appeared in `services/messaging-svc/` (extmail), `packages/app/`, `packages/shared/`, `docs/`, `.env.prod.example`, and, inside auth-svc, `app/feature_control/catalogue.py` plus the two feature-control tests. I did not make, revert or review those. The auth-svc suite (993 passed) ran with them present. Commit only the files listed in `TASK_AUTH_REMEDIATION_REPORT.md`; do not use `git add -A`. In particular `.env.prod.example` is *not* part of this change.

## 4. Operational follow-ups (not done)

* **Alert rules** (suggested): `increase(overload_rejected_total{reason="max_inflight"}[5m]) > 0` sustained 10 min (capacity), `event_loop_lag_seconds > 0.25` for 5 min, `argon2_admission_rejected_total` rate (login capacity), `argon2_queue_wait_seconds` p95 > 0.5 s. A Grafana panel for `http_inflight_requests` vs the bound.
* **Capacity plan.** Re-run `exec-auth-isolation.js` and the k6 steps against a staging stack built from the real release image before changing replica counts.
* **Next performance levers**, in order of expected value: multi-process workers (needs the Prometheus/singleton work above); a direct-JSON path for the directory `UserDTO`; moving the login transaction so the password check does not hold a DB connection (a larger change to transaction semantics: the failed-login counter and audit event share the transaction); caching the authorization MGET briefly per user (a security decision, deliberately not taken).
* **Rollout.** Source only, uncommitted. This repository's `deploy-prod` is wired to pushes of the `Prod-Sid` branch; **do not push these changes to that branch unless a production deploy is intended.** Suggested order: staging build, 24 h watch on the new metrics, then production one replica at a time.

## 5. Things I removed or chose not to keep

* An experiment lowering the Linux `nice` of the hashing threads was measured (no effect on isolation once the DB-pool cause was found) and **removed** rather than shipped as an unproven knob.
* The intermediate configuration (Argon2 queue of 4 without a login admission ticket) is not shipped; its measurements are in the comparison as the evidence that the ticket was necessary.
