# Microservice activation and deployment efficiency

Date 2026-12-07 · **Assessment only for billing-svc and the test containers. Nothing was stopped, removed, restarted, deployed or reconfigured.** Status legend: **Implemented** · **Tested** · **Runtime verified** · **Deferred** · **Unverified** · **Blocked**.

## 1. What was implemented in this area

| Item | State |
|---|---|
| Server-to-server HTTP efficiency (task-svc → messaging-svc shared client) | Implemented, Tested; see `BLISSWORK_API_OPTIMIZATION_REPORT.md` §3 |
| Kafka consumer idle cost (ws-gateway, delivery-svc, notification-svc) | Implemented, Tested, Runtime verified (non-prod); see `BLISSWORK_KAFKA_OPTIMIZATION_REPORT.md`. Final review added startup logging of the effective MaxWait in all three entry points, and measured rebalance/shutdown cost |
| Deployment coupling of this work (which services are rebuilt vs behave differently, release sequence, rollback) | Analysed, **not executed**; see `BLISSWORK_PRODUCTION_READINESS_ASSESSMENT.md` §2 |
| billing-svc decommissioning | **Not executed** (not authorized). Existing plan reviewed and cross-checked (§2) |
| `bliss-itest-*` / `test-pg` containers | **Not touched.** Assessment (§3) |
| Demand-driven / scale-to-zero activation of services | **Deferred**: no design was implemented (§4) |

## 2. billing-svc

### 2.1 Current runtime (read-only, 2026-12-07 ~12:00 UTC)

Two replicas of `task-board/billing-svc:3d28c0ce` are running and healthy (`task-board-prod-billing-svc-1`, `-2`, up 2 days): ≈ 110 MiB and ≈ 158 MiB resident, ≈ 0.6 % CPU each (`docker stats --no-stream`, one sample, **indicative**). That is ≈ 268 MiB for a service the repository has already decommissioned.

### 2.2 What the repository says

The decommissioning has been analysed by earlier sessions and the documents are current for this stage; they were **not rewritten** here:

* `docs/billing/BILLING_SVC_ARCHITECTURE_REVIEW.md` — the service is a legacy, empty credit service, **not required**.
* `docs/billing/BILLING_SVC_DECOMMISSIONING_REPORT.md`, `BILLING_SVC_FINAL_RELEASE_READINESS.md` — verdict **PARTIALLY READY, NOT ready to push**; removal from compose / deploy / Caddy / Jenkins / web is in the working tree, uncommitted and undeployed.
* `docs/billing/BILLING_SVC_DEPLOYMENT_ISOLATION_PLAN.md` — **key constraint**: `make prod-deploy` is single-tag, so a push rebuilds and recreates every service at one image tag; billing-svc cannot be removed by a push without also shipping auth-svc and all other changes accumulated since `3d28c0ce` (auth-svc alone: 79 files). Two runtime options are described there (Level 0: do nothing until the full release; Level 1: stop two named containers by hand, soak, remove), both **awaiting owner approval**.
* Data: `billingdb` is at migration 0011 on production (0012/0013 never applied); two legacy donation rows exist; `billing.events.v1` topic, its consumers and the exemption data are to be **kept** (owner decisions recorded in the readiness report).

### 2.3 Dependency, route, job and migration check done in this stage

I re-read what a decommissioning touches only to confirm the existing documents still describe the tree; I did not repeat their analysis. Points relevant to efficiency:

* **Dependents seen in code**: notification-svc subscribes to `billing.events.v1` (`consumer.go` subscription list, `resolveSubscription`) — this is why the topic must stay. In this stage's Kafka work, notification-svc's idle fetching on that topic follows the same `KAFKA_CONSUMER_MAX_WAIT_MS` setting; no change to which topics it subscribes to was made.
* **Jobs/timers**: none installed on production for billing (earlier audits: timers/secrets absent).
* **Rollback**: the images and compose definitions needed to bring it back are the `3d28c0ce` set referenced in `.deploy/last-good`; the isolation plan holds the exact steps.

### 2.4 Safe decommissioning plan (summary; full text in the isolation plan)

1. **Owner approval** (required; not given).
2. Level 1: `docker stop` the two named billing-svc containers only (no `compose up`, so nothing else is recreated); keep the image, the `billingdb` volume and the Kafka topic.
3. Soak ≥ 1 business cycle watching auth-svc subscription flows and notification-svc logs for errors on `billing.events.v1`.
4. Remove the stopped containers; keep the image for the rollback window.
5. Ship the repository removal with the next **full** release, not alone.
6. Rollback at any step: `docker start` the stopped containers (they are untouched).

**Efficiency gain if executed:** ≈ 268 MiB RAM and ≈ 1.2 % of a core (single-sample measurement; **Unverified** as a steady-state figure). **Blocked** on approval and on the release-process constraint above.

## 3. `bliss-itest-*` and `test-pg`

Observed running for 4 days (created 2026-12-03), outside the production compose project:

| Container | Image | Mem (one sample) | CPU | Purpose |
|---|---|---|---|---|
| `bliss-itest-kafka` | apache/kafka:3.9.0 | 442 MiB | 0.9 % | integration-test broker |
| `bliss-itest-pg` | postgres:17-alpine | 84 MiB | 0 % | integration-test database |
| `bliss-itest-redis` | redis:7.4-alpine | 4 MiB | 0.7 % | integration-test cache |
| `test-pg` | postgres:17-alpine | 37 MiB | 0 % | not referenced by any source file; created 1 h 55 min after the itest set; purpose **not established** |

Together ≈ 567 MiB. The `bliss-itest-*` names appear in the repository's audit documents as the integration-test infrastructure (their credentials file is read by the test tooling under `~/.cache/`); removing them would break the integration suites that depend on them. `test-pg` has no owner I can identify.

**Recommendation (not executed):** keep `bliss-itest-*` (stop them on the production VM only if the owner moves integration testing to a non-production host); ask whoever created `test-pg` whether it is still needed. **Do not remove anything without approval.** Rollback for a stop is `docker start`. Their volumes were not inspected for data. This stage did **not** use them: Kafka and Python experiments ran in throw-away containers on isolated networks created and removed by the scripts.

## 4. Demand-driven activation (deferred)

The brief asked whether services can be activated only when needed. What the evidence supports today:

* Idle cost is dominated by **polling**, not by process count: measured idle Kafka traffic scaled as partitions ÷ MaxWait (80 KB/s from one service). Cutting that by 75 % (Kafka report) is a larger and safer win than stopping services.
* Stopping or scaling services to zero changes failure modes (cold start on the first request, consumer-group rebalances on every wake-up, outbox pollers pausing) and the deploy tooling is single-tag/all-service (isolation plan §2). No design was implemented and none is recommended before production load data exists.

**Future investigation.** Per-service request rate and idle CPU over a week from Prometheus (not deployed on this host), then rank candidates by "idle and cold-start tolerant" (billing-svc is the only clear one and it is being removed).
**Acceptance criteria.** Measured idle RSS/CPU saved against p99 cold-start latency; no consumer-lag growth; authorization, entitlement and audit paths unaffected.

## 5. Other service-level efficiency observations (not implemented)

* **Prod-side resource figures from stage 1** (read-only, one 60 s window): 4.1 GiB resident across containers and ≈ 0.9 core; Kafka ≈ 33 % of a core and ≈ 125 KB/s with single-digit events per topic. After-change values are **Unverified** (not deployed).
* **Rust vs legacy**: the per-service Rust/legacy deploy fallback and parity validation are documented in the Rust-migration reports; this stage did not alter them and did not assume Rust is deployed.
* **Prometheus plan (proposed; nothing installed or deployed, per the brief).** No Prometheus/Grafana runs on this host, which is why p50/p95/p99 and per-container before/after figures are **Unverified** in `BLISSWORK_BEFORE_AFTER_BENCHMARK.md`. To close that gap on a **non-production** host first:

| Question | Source | Example query |
|---|---|---|
| Kafka idle network (the 80 KB/s finding) | cAdvisor `container_network_{receive,transmit}_bytes_total` for ws-gateway and notification-svc | `rate(container_network_transmit_bytes_total{name=~".*ws-gateway.*"}[5m])` |
| Kafka CPU / RAM | cAdvisor `container_cpu_usage_seconds_total`, `container_memory_working_set_bytes` for the broker | `rate(container_cpu_usage_seconds_total{name=~".*kafka.*"}[5m])` |
| Consumer lag (must stay ≈ 0 after the MaxWait change) | a Kafka exporter, `kafka_consumergroup_lag` (**exporter not installed**) | `sum by (consumergroup) (kafka_consumergroup_lag)` |
| API latency | task-svc already uses `prometheus_fastapi_instrumentator` (`app/main.py`), so the standard HTTP histogram exists; the Go services expose their own metrics (`internal/metrics`) | `histogram_quantile(0.95, sum by (le, handler) (rate(http_request_duration_seconds_bucket[5m])))` |
| DB pool pressure | `services/shared/db_pool_metrics` | pool in-use ÷ size per service |
| Stuck consumers | `ws_route_stuck_seconds` (ws-gateway router), `shared/kafka_stuck_metrics` | `max(ws_route_stuck_seconds)` |

Names of metrics from exporters not present in the repository are standard names, not verified against this stack.

## 6. Files

This report changes no code. Code changes relevant to it: see the Kafka and API reports.

## 5. Final-review addendum: services affected by the shared Kafka module

`services/shared/kafkaauth` is imported (by `replace ../shared/kafkaauth`) by five Go modules. Which of them *behave* differently after this work:

| Service | Imports `kafkaauth` | Calls the new MaxWait API | Runs in production as | Effect |
|---|---|---|---|---|
| `ws-gateway` (broadcast fan-out + session-revoke consumer) | yes | yes | Go (not in `rust-active`) | MaxWait 250 ms → 1 s; startup log |
| `ws-gateway/cmd/delivery-svc` (routed mode, compose profile `routed`, not default) | yes | yes | not running by default | same, if the profile is enabled |
| `notification-svc` | yes | yes | Go | MaxWait 500 ms → 1 s; startup log |
| `messaging-svc` | yes | no | Go | none (rebuilt only; build, vet, tests pass) |
| `region-bridge` | yes | no | Go | none (same) |
| `sticky-relay` | yes | no | **Rust** (`rust-active`) | none; the rebuilt Go image is not the one in use |

The Rust ports of ws-gateway/notification-svc/task-svc are not active; if they were activated, none of the Kafka or task-svc changes in this work would apply to them (they use their own Kafka client).
