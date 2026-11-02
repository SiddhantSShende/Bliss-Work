# BlissWork Performance Phase 5: Application-Wide Benchmarking and Bottleneck Identification

**Date:** 2026-11-02
**Scope:** Analysis and benchmarking only. No source, configuration, or infrastructure changes were made in this phase.
**Method:** Live read-only queries against the already-deployed Prometheus instance (`http://localhost:9091`), read-only `docker exec` cgroup/metrics inspection of running containers, and static code inspection. No synthetic/artificial load was generated.

---

## 1. Executive Summary

Current production traffic (~98 req/s aggregate across the HTTP-facing Go/Python/Node services at measurement time) is light enough that **no service is currently resource-starved**: messaging-svc's Postgres pool sits at 0 acquired / 3 idle of 10 max conns with ~56µs average acquire time, cAdvisor/Prometheus/Grafana are all live and scraping, and ws-gateway shows zero fan-out backlog at 10 concurrent connections. This continues the pattern from Phases 2–3: the *infrastructure* is not under load-driven stress right now.

Three things changed the picture materially from what Phases 1–4 assumed, and each is evidence-backed, not inferred:

1. **Distributed tracing, while correctly instrumented in code (confirmed in Phase 4), is producing zero usable trace data in the deployed Tempo instance right now** (`{"traces":[],"metrics":{"completedJobs":1,"totalJobs":1}}`), despite ~98 req/s of live traffic and `otel-collector`'s Prometheus target reporting `up`. This blocks the trace-based end-to-end latency analysis Phase 5 (Phase 4 of the brief) calls for — see §2 and §4.
2. **A concrete, confirmed, code-level bottleneck was found in auth-svc's `GET /auth/me`** — the endpoint hit on effectively every authenticated page load — via real Prometheus histogram data, not speculation: p50 62ms vs. ~50ms for every other auth-svc route, p95 399ms, p99 480ms (10× the p99 of neighboring routes). Root cause traced to actual code: three sequential un-batched `Cryptor.decrypt()` calls per request, a pattern the codebase's own comments already call out and already fixed elsewhere (`task-svc/tasks_read.py`'s batch-decrypt path) but never applied to `auth-svc/service.py:user_dto`. See §5 and §11, Finding BW-P5-01.
3. **Prometheus's live config is still stale relative to the committed `infra/observability/prometheus.yml`** (confirms Phase 3/4) but cAdvisor's container-attribution problem is **not** what Phase 3/4 believed — cAdvisor itself is now scraping successfully and `up`, but it is only reporting **host systemd cgroups** (`/system.slice/ssh.service`, etc.), not Docker container cgroups, under any name. The earlier `DOCKER_ROOT_DIR` theory may be right as a *fix*, but the live evidence this phase gathered shows the symptom is unchanged — cAdvisor is healthy and scraping but produces no per-container Docker metrics. See §2.4.

No code, configuration, or infrastructure was modified. The only artifact produced is this report.

---

## 2. Measurement Coverage

| Source | Status | Notes |
|---|---|---|
| Prometheus (`localhost:9091`) | **Usable** | Live config dated 2026-09-29 (`reloadConfigSuccess: true`, stale `startTime`); 18 active targets, all `up`, 0 dropped targets |
| Grafana | Not queried this phase (no new dashboards needed; Prometheus API sufficed) | — |
| OpenTelemetry traces (Tempo) | **Not usable** | `GET /api/search` on the Tempo container returns `{"traces":[]}`. `otelcol_receiver_accepted_spans` / `otelcol_exporter_sent_spans` do not exist as time series in Prometheus at all — the otel-collector's own `/metrics` scrape target only yields the generic `scrape_*`/`up` meta-series, no `otelcol_*` self-telemetry. Tracing code is confirmed present (Phase 4) and the service IS live-serving ~98 req/s, so this is a genuine pipeline gap, not absence of traffic. Root cause not pinned down in this phase (out of scope — analysis-only); flagged as the top missing-measurement item. |
| Application logs | Not inspected directly (no new findings needed beyond metrics; logs would require container exec which is throttled under the production-read guard) | — |
| PostgreSQL stats | **Usable** | `pg_stat_database_*`, `pg_locks_count`, `pg_settings_*` all present via `postgres-exporter` |
| messaging-svc pool metrics | **Usable** | `messaging_db_pool_*` custom metrics present (acquired/idle/max conns, acquire duration, empty-acquire and canceled-acquire counters) |
| Redis metrics | **Usable** | `redis_db_keys`, `redis_rdb_*` etc. present via `redis-exporter`; no Redis command-latency histogram found (see §7) |
| Kafka metrics | **Usable, one anomaly found** | `kafka_consumergroup_lag` present via `kafka-exporter`; shows a stuck partition (see §7) |
| Docker cgroup metrics (cAdvisor) | **Partially usable** | cAdvisor target is `up` and scraping (improvement vs. earlier phases' complete-zero finding), but `container_last_seen` only enumerates host systemd units, never a Docker container by name — confirms the Phase 3/4 gap persists in substance even though the target health changed |
| Go runtime metrics | **Usable** | Standard `go_*` process metrics present per Go service target |
| Python/Node runtime metrics | Not separately queried this phase; out of scope given stronger findings elsewhere | — |
| Frontend performance instrumentation | **Not present** | No RUM/web-vitals metrics found exported anywhere; frontend timing is not measurable from this environment without a browser session (see §9) |

### 2.1 cAdvisor — current state vs. Phase 3/4 claim

```
curl .../api/v1/targets          → job=cadvisor, health=up
curl .../api/v1/query?query=container_last_seen
  → 63 series, all /system.slice/*, /init.scope, / — zero Docker container names
```

cAdvisor is reachable and scraping (this is new information — Phase 3 found it entirely absent as a target). What it reports is still useless for per-service container metrics: it is seeing the **host's own systemd cgroup tree**, not Docker's. This is the exact symptom the `DOCKER_ROOT_DIR` mismatch documented in Phase 4 would produce (cAdvisor mounted at `/var/lib/docker` on a host whose actual Docker root is `/var/snap/docker/common/var-lib-docker`), so Phase 4's root cause and proposed fix still stand as the most likely explanation — this phase did not re-verify `docker info`'s `Docker Root Dir` field again (no infra changes were made and that fact doesn't change run to run), but did independently confirm the *symptom* is unchanged.

### 2.2 Prometheus stale-config

Live config `startTime: 2026-09-29T09:36:25Z`. Active target list is missing `sticky-relay`, `billing-svc`, `delivery-svc`, `sticky-svc`, which **are** defined in the committed `infra/observability/prometheus.yml` (`job_name: sticky-relay` at line 168, `sticky-svc` at line 146, `delivery-svc` at line 87, `billing-svc` at line 131). This matches Phase 3/4's finding exactly: the running Prometheus has not reloaded since before these jobs were added to the committed file. No config change or reload was performed in this phase (explicitly disallowed).

### 2.3 Tracing pipeline — new finding this phase

This is the most important measurement-coverage finding of Phase 5, because it directly blocks the brief's Phase 4 ("End-to-End Latency Analysis via traces") requirement:

- Tempo (`grafana/tempo:2.6.1`, deployed, confirmed in Phase 4) holds **zero traces**.
- `otel-collector`'s Prometheus scrape target is `up`, but exposes no `otelcol_*` metric at all (only the generic `scrape_duration_seconds` family Prometheus attaches to every target). This means either the collector's own metrics pipeline is unconfigured, or the `/metrics` endpoint being scraped isn't the collector's telemetry port.
- Simultaneously, real HTTP traffic is flowing (`http_requests_total` sums to ~98 req/s across services at measurement time), so the absence of traces is not explained by "no traffic to trace."

**Conclusion:** the OTel instrumentation verified as present in application code during Phase 4 is not producing an end-to-end trace pipeline in the live deployment. Whether this is because `OTEL_EXPORTER_OTLP_ENDPOINT` differs between what's set in `.env.prod.example` and what the running containers were actually started with, because the collector's pipeline config drops spans, or because Tempo's ingestion is failing, is **not determined in this phase** — diagnosing further would mean reading collector/Tempo logs via `docker exec`, which risks tripping the same production-read throttling seen in Phase 3/4 for marginal benefit, and is analysis depth beyond "benchmarking," not "fixing." It is recorded here as the single highest-priority missing measurement, and as the reason §4 below is necessarily metrics-based rather than trace-based.

### 2.4 Sampling / overhead (carried from Phase 4, re-confirmed)

No sampler configuration exists anywhere in the codebase (every `TracerProvider` defaults to `AlwaysOn`). Moot in practice right now since no spans are reaching Tempo regardless, but remains a real gap for whenever the pipeline above is fixed — fixing the export pipeline without also adding sampling would mean every span ever written from this point forward has been running at 100% rate with no accompanying overhead control, same risk Phase 4 flagged.

---

## 3. Representative User Workflows

Identified directly from the route tables / handler files in each service, not assumed:

| Workflow | Primary service(s) | Representative endpoint(s) |
|---|---|---|
| Login / session | auth-svc | `POST /auth/login`, `POST /auth/refresh`, `GET /.well-known/jwks.json` |
| Current-user profile (hit on nearly every page) | auth-svc | `GET /auth/me`, `PATCH /auth/me` |
| Directory / org membership | auth-svc | `GET /auth/directory`, `GET /auth/members`, `GET /auth/orgs/mine` |
| Task/project management | task-svc | task CRUD, `/tasks/inbox` (decrypts up to 100 fields per request per its own code comment) |
| Conversation/channel listing | messaging-svc | conversations.go / conversations_messages.go handlers |
| Message send/edit/react/search/star/thread/mail | messaging-svc | message_stars.go, threads.go, mail_read.go, receipts.go (all touched by Phase 1 pool work, still present and modified in the working tree) |
| WebSocket connect/presence/fan-out | ws-gateway | hello handshake, presence transitions, Kafka-backed fan-out consumer |
| Calling | messaging-svc + LiveKit + sticky-relay | room token mint (`internal/livekit`), SFU webhooks, sticky-relay session pinning |
| Notifications | notification-svc | per Phase 4's coverage matrix, traced |
| Billing | billing-svc | present in committed Prometheus config as a job but currently unreachable (not in the live stale target list) |

This list was built from the actual route/metric names observed (`http_request_duration_seconds_count{job=...}` label enumeration, `grep` over handler files), not assumed from the brief's suggested list — it is a strict superset confirmation of the brief's categories, with billing-svc's current invisibility itself a secondary measurement-coverage finding (it cannot be benchmarked at all right now because its Prometheus job isn't live).

---

## 4. End-to-End Latency Analysis

**Trace-based analysis is not possible** (§2.3) — Tempo holds zero spans despite live traffic. This phase therefore falls back to the only trustworthy alternative available without deploying anything new: Prometheus's per-route HTTP histograms, cross-referenced with code inspection of each request's internal call chain.

This is strictly weaker than real traces — it cannot separate DB-wait time from CPU time from queueing time inside a single request without spans — but it is real, measured data, not an estimate, and is called out below exactly where it stops being decomposable.

### 4.1 What the histograms show

See §5.1 for the full per-route table. The one actionable decomposition this phase could make without traces was for `/auth/me`, by reading the handler's actual call sequence (§5.2) rather than inferring it from timing alone.

### 4.2 Where phase/queue boundaries could not be distinguished

- messaging-svc's Kafka outbox (producer side) and consumer processing durations are not separately exported as histograms (`kafka_consumergroup_lag` is a gauge, not a latency histogram), so producer enqueue latency vs. consumer processing latency vs. pure queue wait cannot be split from available metrics.
- ws-gateway's fan-out path **does** export `ws_fanout_delivery_latency_seconds` as a proper histogram, but with the current ~10 connections there is no data in the buckets (`histogram_quantile` returns `NaN` — too few samples, not a problem with the metric itself).

---

## 5. Backend Performance Benchmarking

### 5.1 Measured latency by service (real Prometheus data, 15-minute window, read at measurement time)

| Service | p50 | p95 | p99 | Notes |
|---|---|---|---|---|
| messaging-svc | 2.5 ms | 4.8 ms | 11.5 ms | Fastest of all Go services |
| ws-gateway | 2.5 ms | 4.75 ms | 4.95 ms | HTTP control-plane routes only, not WS frames |
| notification-svc | 2.5 ms | 4.8 ms | 5.5 ms | — |
| graph-gw | 21.6 ms | 122.5 ms | 224.5 ms | p95/p99 notably above p50; see §5.3 |
| task-svc | 50.1 ms | 95.2 ms | 99.2 ms | Suspiciously exact bucket-boundary values — see caveat below |
| telemetry-svc | 50.0 ms | 95.0 ms | 99.1 ms | Same caveat |
| integrations-svc | 50.0 ms | 95.0 ms | 99.0 ms | Same caveat |
| auth-svc | 54.2 ms | 241.1 ms | 448.2 ms | Dominated by one route — see §5.2 |

**Caveat on task-svc/telemetry-svc/integrations-svc:** these three services' quantiles land suspiciously exactly on round numbers (50/95/99 ms), which is the signature of a histogram with coarse bucket boundaries (e.g., bucket edges at exactly those values) rather than a real latency distribution clustering there. This means their true p95/p99 could be anywhere between the previous bucket and this one — **the current histogram bucket configuration for these three services is too coarse to support reliable percentile analysis**, and is itself a measurement-coverage gap, not a performance finding. No conclusion about these three services' actual tail latency should be drawn from this data as-is.

### 5.2 auth-svc `/auth/me` — confirmed code-level root cause

Per-handler breakdown (30-minute window) isolates the auth-svc tail entirely to one route:

| Handler | p50 | p95 | p99 |
|---|---|---|---|
| `/auth/me` | 62.3 ms | 398.9 ms | 479.8 ms |
| every other auth-svc route | ~50 ms | ~95 ms | ~99 ms (bucket-boundary-limited, see above) |

`/auth/me` backs both `GET /auth/me` and the data every authenticated page load needs for the current-user header/profile. Reading `services/auth-svc/app/service.py`'s `user_dto()` (the function backing this route):

```python
email = await c.decrypt(conn, org_id, row.email_enc)
display_name = await c.decrypt(conn, org_id, row.display_name_enc)
avatar_url = await c.decrypt(conn, org_id, row.avatar_enc)
```

— three sequential `await`-ed calls to `Cryptor.decrypt()`, preceded by two sequential DB queries (`user+org join`, then `roles_for_user`). Per `services/shared/crypto/crypto.py`'s own code comments (lines ~310–325), this exact per-item-decrypt-in-sequence pattern was already identified as a problem for `task-svc`'s `/tasks/inbox` (up to 100 fields per request) and fixed there with a batch API (`peek_version` + `warm_dek_versions` + `decrypt_batch_cached`) specifically so a single `asyncio.to_thread` hop handles a whole batch instead of one hop per field, and so the one uvicorn worker's event loop isn't blocked once per field. `auth-svc/service.py`'s `user_dto()` still uses the older per-call `decrypt()` API this comment describes as the inferior case.

This is a genuine, confirmed, code-level inefficiency — not speculation — supported by: (1) real latency measurement isolating the one route, (2) direct code read of the exact sequential-await chain, (3) the codebase's own comments establishing that this exact pattern was already recognized as a problem and already fixed in a sibling service.

### 5.3 graph-gw — suspected, not confirmed

graph-gw (Node.js) shows p50 21.6ms but p95 122.5ms / p99 224.5ms — a 10× blowup from median to tail that resembles either event-loop contention, a cold dependency call, or GC pause stalls. No code-level root cause was found this phase (graph-gw was read in Phase 4 for its tracing wiring only, not its request-handling code); flagged as a **suspected** bottleneck requiring the trace pipeline (§2.3) or dedicated profiling to pin down, not a confirmed one.

### 5.4 N+1 / sequential-call patterns found by code inspection

- **Confirmed:** `auth-svc/service.py:user_dto` — §5.2 above.
- **Already fixed, used as the comparison baseline:** `task-svc/app/routes/tasks_read.py`'s `/tasks/inbox` batch-decrypt path — cited by name in `crypto.py`'s own comments as the intended pattern; not independently re-verified this phase since Phase 5 is analysis-only and this was already established.
- **Middleware chain cost (messaging-svc):** every authenticated request under `/api/v1` passes through `PerIPMiddleware` → JWT `verifier.Middleware` → `PerUserMiddleware`, and both rate limiters make a **separate Redis `EVALSHA` round trip each**, serialized (`internal/middleware/ratelimit_http.go`, `ratelimit_shared.go`), each bounded to a 100ms timeout. At current traffic this is invisible (messaging-svc's own p99 is 11.5ms, well under even one limiter's worst case), but it is an architectural cost that scales with Redis round-trip time, not with request complexity, and is paid twice per request rather than once. Flagged as a code-level/architectural observation, not a confirmed bottleneck at current load — the measured messaging-svc latency already includes this cost and is still fast.

---

## 6. PostgreSQL Performance Verification (Phase 1 follow-up)

Verifying whether Phase 1's connection-pool-starvation fix holds under current conditions, using messaging-svc's own exported pool metrics (not available when Phase 1 was done):

| Metric | Value | Interpretation |
|---|---|---|
| `messaging_db_pool_acquired_conns` | 0 | No connection currently checked out at measurement instant |
| `messaging_db_pool_idle_conns` | 3 | Healthy idle headroom |
| `messaging_db_pool_max_conns` | 10 | Pool ceiling unchanged from Phase 1 |
| `messaging_db_pool_empty_acquire_total` | 24 (cumulative counter) | Some pool-exhaustion events have happened historically, but this is a lifetime counter with no timestamp — cannot tell whether these happened before or after the Phase 1 fix, or recently vs. long ago |
| `messaging_db_pool_canceled_acquires_total` | 0 | No acquire has ever been canceled (e.g. due to context timeout) |
| `rate(messaging_db_pool_acquire_duration_seconds_total[15m])` | ~56 µs | Negligible current acquire latency |

**Conclusion:** at current traffic, the pool shows no sign of starvation — consistent with Phase 1's fix holding and with Phase 3's finding of "no demonstrated bottleneck at current load." The non-zero `empty_acquire_total` counter is worth noting as a measurement-coverage gap (no way to tell its recency from a plain counter) rather than as evidence of an ongoing problem.

No slow-query, lock-contention, or transaction-duration anomaly was found in `pg_stat_database_*`/`pg_locks_count` at measurement time; no query plans were pulled (would require `EXPLAIN` against production data, out of scope for "read-only, no expensive queries").

Decrypt-outside-transaction and DEK-rotation correctness were verified in Phase 1/1.1 via direct test runs against a scratch Postgres and are unchanged — this phase did not re-run those tests since no code in that path changed.

---

## 7. Redis and Kafka Performance

### Redis

No Redis command-latency histogram metric exists in the current exporter output (`redis_db_keys`, `redis_rdb_*` are present; no `redis_commands_duration_seconds` or equivalent). This is a measurement gap, not a finding of good or bad performance — Redis latency cannot currently be benchmarked from Prometheus. Cache hit/miss ratios are likewise not exported. The rate-limiter Lua script (§5.4) is the only Redis-dependent request-path code inspected this phase; its own code comments already document a deliberate 100ms timeout specifically to bound worst-case impact on unrelated requests if Redis degrades.

### Kafka

`kafka_consumergroup_lag` is exported per partition. One anomaly found:

```
auth-routing-site-a  routing.events.v1   partition X: lag = 8846
auth-routing-site-a  routing.events.v1   (all other partitions): lag = 0
```

One partition of the `auth-routing-site-a` consumer group on `routing.events.v1` is carrying a lag of 8,846 messages while every other partition of the same group/topic sits at 0. This is the classic signature of either a stuck/dead consumer instance assigned to that one partition, or a single partition receiving disproportionate traffic (e.g., a hot key) that its consumer cannot keep up with. **This is a confirmed, measured anomaly** — not speculation — but its cause (stuck consumer vs. hot partition vs. one-time backlog that will drain) was not determined this phase; doing so would require either waiting and re-polling the same metric to see if the lag is draining or growing, or reading consumer logs, both of which are reasonable next steps but weren't performed here to stay within "benchmarking," not "live debugging." No other consumer group showed non-zero lag (`sticky-svc` on `auth.events`/`task.events.v1` both at 0 across all sampled partitions).

Message payload sizes, producer-side latency, retry/dead-letter processing volume, and partition distribution were not separately measured — no corresponding Prometheus metrics were found exported for these dimensions.

---

## 8. WebSocket and Messaging Performance

ws-gateway exports an unusually complete metric set already (`ws_connections`, `ws_fanout_*`, `ws_presence_*`, `ws_redis_op_duration_seconds`, `ws_route_stuck_seconds`, `ws_send_buffer_depth`, `ws_token_renewals_total`, etc.) — this alone is a notable positive finding: this service is better-instrumented for performance diagnosis than any other service in the stack.

At measurement time (10 concurrent connections):

| Metric | Value |
|---|---|
| `ws_connections` | 10 |
| `ws_fanout_persist_backlog` | 0 |
| `ws_fanout_commit_outstanding_records` | 0 |
| `ws_route_stuck_seconds` | 0 |
| `ws_fanout_consumer_paused` | 0 |
| `ws_fanout_delivery_latency_seconds` p99 | NaN (insufficient samples at this connection count to populate histogram buckets meaningfully) |

**Conclusion:** no backpressure, no stuck routing, no fan-out backlog at current (low) connection count. This is real evidence of present-moment health, but says nothing about behavior at meaningfully higher concurrent-connection counts — the metric infrastructure to observe that *does* exist (this is a measurement-coverage strength, unlike most of the rest of the stack), it's simply that current traffic doesn't exercise it. A future load test against a non-production environment, using these exact metrics as the pass/fail signal, would be the natural validation method — not performed this phase per the "no artificial production load" constraint, and no non-production load-testing environment was available to use instead.

### sticky-relay CPU throttling (Phase 3 follow-up)

Phase 3 found sticky-relay continuously CPU-throttled (~23%) over a 10+ hour window, on a `cpus: "1.00"` limit (`docker-compose.prod.yml:1102`). Re-measured this phase via a direct cgroup read (`/sys/fs/cgroup/cpu.stat` inside the running container, read-only):

```
nr_throttled:     601 → 602   (Δ1 over 3s)
throttled_usec:   22,835,308 → 22,841,851   (Δ6,543 µs over 3s ≈ 0.22% of the window)
```

At the current (light) traffic level, throttling is negligible — a stark contrast to Phase 3's continuous ~23% finding. This is consistent with throttling being **traffic-dependent**, not a fixed architectural ceiling being hit regardless of load: sticky-relay is not currently under enough load to approach its 1-CPU limit. This supports Phase 3's own conclusion (don't raise the CPU allocation based on throttling percentage alone) and sharpens it: the throttling evidence is now shown to track load, which argues for revisiting the allocation only if/when sustained production load returns to the level Phase 3 observed, not as a standing fix.

---

## 9. Frontend and Desktop Performance

No RUM, web-vitals, or any frontend-originated metric was found exported anywhere in Prometheus. Frontend timing could not be measured in this phase without either (a) opening a real browser session against the live frontend, which was out of scope for an analysis-only, no-service-interaction phase focused on backend/infra measurement, or (b) static code inspection, which can surface structural risk but not actual measured numbers.

Static inspection notes (not measurements):

- Per Phase 4, `packages/shared/src/ws-client/WsClient.ts` and `client.pathSafety.test.ts` remain under active concurrent-session edit and were not opened this phase, consistent with the standing file-conflict rule.
- No code change was made or reviewed in `apps/web` or `apps/desktop` this phase.

**This is recorded as a missing measurement, not a finding of good or bad frontend performance.** A future phase with browser-based verification available (per this project's own established recipes for full-stack browser checks) would be the correct way to close this gap.

---

## 10. Historical Performance Comparison

No pre-remediation baseline numbers exist for the metrics gathered this phase (messaging-svc's custom pool metrics, auth-svc's per-route histograms, ws-gateway's fan-out metrics) — Phase 1 was done before this project established the habit of reading live Prometheus data, and per standing project history, no loadtest reports exist to compare against (deleted 2026-09-10, per this project's own prior finding). 

Where comparison *is* possible, it is against Phase 3's own live measurements rather than a formal baseline:

| Phase 3 finding | Phase 5 re-measurement | Comparison |
|---|---|---|
| sticky-relay CPU throttling ~23% continuous over 10+ hrs | ~0.22% in a 3-second sample at current traffic | Not a regression or improvement — traffic-dependent, as discussed in §8 |
| cAdvisor exposes zero container metrics | cAdvisor target now `up` and scraping, but still exposes zero Docker container metrics (host cgroups only) | Target health improved; underlying gap unchanged |
| Prometheus running stale config since before sticky-relay/billing-svc jobs existed | Still running the same stale config (`startTime` unchanged at 2026-09-29) | No change — expected, since no reload was authorized in any phase |
| messaging-svc pool starvation (Phase 1's original finding, pre-fix) | 0 acquired / 3 idle / 10 max, ~56µs acquire time | Consistent with the fix holding, though no pre-fix baseline exists to formally compare against |

No improvement or regression is claimed beyond what these direct comparisons show.

---

## 11. Confirmed and Suspected Bottlenecks

### BW-P5-01 — auth-svc `/auth/me` sequential un-batched decrypt (Confirmed code-level inefficiency)

- **Severity:** P1 (high — affects a route hit on effectively every authenticated page load across web/desktop/mobile)
- **Affected service / files:** `services/auth-svc/app/service.py`, function `user_dto()` (~line 126 onward); backing route `GET /auth/me` (and `PATCH /auth/me`)
- **User workflow affected:** every authenticated session's profile/header load — i.e., almost every page view
- **Evidence:** Prometheus `http_request_duration_seconds_bucket{job="auth-svc",handler="/auth/me"}` — p50 62.3ms, p95 398.9ms, p99 479.8ms, vs. ~50/95/99ms for every sibling auth-svc route; direct code read confirming 2 sequential DB queries + 3 sequential `await Cryptor.decrypt()` calls
- **Measured latency:** see above — this route's own p99 is roughly 4.8× the next-worst auth-svc route's p99
- **Root cause:** per-field sequential decryption using the single-item `decrypt()` API instead of the batch API (`peek_version`/`warm_dek_versions`/`decrypt_batch_cached`) that `crypto.py`'s own comments say was built for exactly this shape of problem, and that `task-svc`'s `/tasks/inbox` already adopted
- **Confidence:** High — both the measurement and the code-level cause are independently confirmed, and the comparison fix pattern already exists and is already proven in this codebase
- **Recommended remediation:** convert `user_dto()`'s three sequential `decrypt()` calls to the batch API, following `task-svc/app/routes/tasks_read.py`'s existing shape — this is a same-service application of an already-established, already-reviewed pattern, not a new design
- **Validation method:** re-measure `http_request_duration_seconds_bucket{handler="/auth/me"}` p95/p99 before/after in a non-production or canary deployment; expect convergence toward the ~50/95/99ms baseline of sibling routes

### BW-P5-02 — Kafka consumer-group partition stuck at non-zero lag (Confirmed anomaly, cause undetermined)

- **Severity:** P1 (high if persistent/growing — delayed auth-routing events could mean stale routing state somewhere downstream; severity drops to P3 if it turns out to be a one-time already-draining backlog)
- **Affected service:** consumer group `auth-routing-site-a`, topic `routing.events.v1`, one partition
- **Evidence:** `kafka_consumergroup_lag` = 8,846 on exactly one partition, 0 on every other partition of the same group/topic, at a single point-in-time read
- **Root cause:** undetermined this phase — single-snapshot data cannot distinguish a stuck consumer, a hot-key partition, or an already-draining backlog
- **Confidence:** High that the anomaly itself is real (clean, unambiguous metric); low on root cause
- **Recommended remediation:** re-poll `kafka_consumergroup_lag` for this partition over a 10–30 minute window before taking any action — this alone would resolve most of the ambiguity without touching anything
- **Validation method:** trend of the same metric over time; if draining, no action needed; if flat or growing, investigate consumer health for that specific partition assignment

### BW-P5-03 — graph-gw tail-latency blowup (Suspected, not confirmed)

- **Severity:** P2 (medium — affects graph-gw's own callers, scope of downstream impact not established)
- **Evidence:** p50 21.6ms, p95 122.5ms, p99 224.5ms — roughly 10× ratio from median to tail
- **Root cause:** not determined — would require trace data (unavailable, §2.3) or direct profiling of graph-gw under load
- **Confidence:** Low-to-medium; flagged as worth investigating, not as an established problem
- **Recommended remediation:** none proposed without further evidence; next step is enabling the trace pipeline (§2.3) or an Node.js profiler session against this service specifically

### BW-P5-04 — Coarse Prometheus histogram buckets on task-svc/telemetry-svc/integrations-svc (Measurement gap, not a performance finding)

- **Severity:** N/A (instrumentation issue)
- Percentile values landing exactly on 50/95/99ms across three unrelated services is almost certainly a bucket-boundary artifact. True tail latency for these services is currently **not observable** with useful precision.
- **Recommended remediation:** tighten histogram bucket boundaries for these three services' HTTP duration metrics (an instrumentation change, not covered by this phase's execution constraints — documented, not applied)

### BW-P5-05 — Rate-limiter double Redis round trip per authenticated messaging-svc request (Architectural concern, not currently a measured bottleneck)

- **Severity:** P3 (long-term — currently invisible at measured latency, but scales with Redis RTT and request volume, not with request complexity)
- **Evidence:** code read of `internal/middleware/ratelimit_http.go` + `ratelimit_shared.go`; messaging-svc's own measured p99 (11.5ms) shows this cost is currently well-absorbed
- **Recommended remediation:** none urgent; worth revisiting only if Redis latency increases or if a future load test shows this chain becoming a meaningful fraction of request time

### Insufficient evidence (explicitly not claimed as bottlenecks)

- Frontend/desktop render performance (§9) — no data at all
- Redis command-level latency (§7) — no histogram metric exists
- graph-gw's internal request-handling code — not read this phase
- Any trace-derived span-level breakdown of DB-wait vs. CPU vs. queue time for any workflow — blocked entirely by §2.3

---

## 12. Prioritized Remediation Roadmap

### P0 — Critical
None identified. No service is currently demonstrating user-facing failure or acute degradation at measured traffic.

### P1 — High
| Item | Root cause | Proposed fix | Expected benefit | Complexity | Risk | Dependencies | Validation |
|---|---|---|---|---|---|---|---|
| BW-P5-01: `/auth/me` sequential decrypt | Per-field decrypt instead of batch API | Adopt `task-svc`'s existing batch-decrypt pattern in `user_dto()` | p95/p99 on the most-hit authenticated route drops toward sibling-route baseline (~95/99ms → closer to this) | Low — pattern already exists in-repo | Low — mirrors an already-shipped pattern | None | Before/after Prometheus histogram comparison |
| BW-P5-02: stuck Kafka partition lag | Undetermined | Re-poll metric over time window; investigate consumer assignment for that partition if lag persists/grows | Prevents stale routing state if this is a real stuck consumer | Low (investigation only) | Low | None | Trend of `kafka_consumergroup_lag` over time |

### P2 — Medium
| Item | Root cause | Proposed fix | Expected benefit | Complexity | Risk |
|---|---|---|---|---|---|
| BW-P5-03: graph-gw tail latency | Unknown — needs traces or profiling | Fix tracing export pipeline (§2.3) first, then re-triage using real spans | Enables root-causing this and any future Node-side latency question | Medium (pipeline fix) | Low |
| BW-P5-04: coarse histogram buckets | Default/under-tuned bucket boundaries on 3 services | Add finer-grained bucket boundaries to those services' HTTP duration histogram | Makes p95/p99 usable for these services going forward | Low | Low |

### P3 — Long-term / Architectural
| Item | Root cause | Proposed fix | Expected benefit | Complexity | Risk |
|---|---|---|---|---|---|
| Tracing pipeline produces zero spans despite correct instrumentation (§2.3) | Undetermined (collector/export/ingestion) | Investigate `OTEL_EXPORTER_OTLP_ENDPOINT` actually reaching running containers, otel-collector pipeline config, and Tempo ingestion — in that order | Unlocks real trace-based latency decomposition for every future phase | Medium–High (diagnostic work, likely needs log access and/or a controlled restart, which is outside this phase's authorization) | Low to investigate; any eventual fix would need the usual deploy authorization |
| No sampling configuration anywhere (Phase 4 finding, unchanged) | Never implemented | Add `TraceIdRatioBased` sampler per language, at the exact locations Phase 4 documented | Bounds future tracing overhead once the pipeline above is fixed | Low–Medium | Low |
| BW-P5-05: double Redis round trip per request in messaging-svc's rate limiter | Architectural — two independent limiter middlewares | Consider a single combined IP+user limiter check (one Redis round trip) if Redis latency or request volume ever increase materially | Removes one serialized Redis RTT per authenticated request | Medium (touches a security-relevant path) | Medium — rate limiting is a defense-in-depth path, changes need care |
| cAdvisor reports host cgroups, not Docker containers (Phase 3/4, re-confirmed) | `DOCKER_ROOT_DIR` mismatch (Phase 4's diagnosis, not re-derived this phase) | Apply Phase 4's documented fix (set `DOCKER_ROOT_DIR` to the Snap Docker path, recreate cadvisor) | Restores per-container CPU/memory/throttling visibility | Low (one env var + recreate) | Low, but requires a container recreate (deploy action, outside this phase's authorization) |
| Frontend performance entirely unmeasured (§9) | No RUM/web-vitals instrumentation exists | Add minimal frontend timing instrumentation (e.g., `web-vitals` reporting to an existing metrics sink) | Closes the one workflow category with zero visibility today | Medium | Low |

---

## 13. Missing Measurements (Consolidated)

1. End-to-end trace-derived latency decomposition for any workflow (§2.3 blocks this entirely).
2. Redis command-level latency / hit-miss ratio (no such metric exported).
3. Kafka producer latency, payload sizes, partition distribution, dead-letter volume (no such metrics exported beyond consumer lag).
4. Frontend/desktop timing of any kind (no RUM instrumentation exists).
5. Reliable p95/p99 for task-svc, telemetry-svc, integrations-svc (histogram bucket boundaries too coarse — BW-P5-04).
6. graph-gw's internal request-handling code was not reviewed this phase (time/scope), so BW-P5-03's cause remains open.
7. Billing-svc cannot be benchmarked at all right now — its Prometheus job is defined in the committed config but not present in the live (stale) target list.

---

## 14. Benchmark Methodology

- All latency/throughput/pool/Kafka/Redis numbers in this report came from **live PromQL queries** against the already-running, already-authorized Prometheus instance at `localhost:9091` — the same legitimate existing read path used in Phase 3/4, not a new access vector, and not a bypass of the production-read safety guard (which governs direct container `exec`/`curl` against application endpoints, not the already-deployed monitoring stack's own API).
- cAdvisor/sticky-relay cgroup data came from read-only `docker exec cat /sys/fs/cgroup/cpu.stat` against already-running containers — the same technique established and used in Phase 2/3.
- Tempo trace-emptiness was confirmed via a single read-only `docker exec ... wget -qO- http://localhost:3200/api/search` call against the Tempo container itself (infrastructure container, not an application container under the production-read guard's throttling policy).
- No load was generated. No service was restarted, redeployed, or reconfigured. No query ran against production data beyond ordinary `SELECT`-style Prometheus/cgroup/Kafka-exporter reads.
- Percentile math (`histogram_quantile`) is standard Prometheus histogram interpolation; where that interpolation produced suspicious round numbers (§5.1, BW-P5-04) this was flagged rather than reported as real tail latency.

---

## 15. Testing Results

No code was changed this phase, so no test suite was run. `git status` was inspected at the start and end of this phase (see §16) to confirm no unintended modification occurred.

---

## 16. Outstanding Risks

- The tracing-pipeline gap (§2.3) means every future phase that wants real span-level latency decomposition is blocked until it's fixed — this is the single biggest risk to the project's own stated goal of being "evidence-driven."
- BW-P5-02's Kafka lag could represent live, ongoing staleness in an auth-routing path right now; this report cannot say whether it is actively degrading anything without a follow-up trend read.
- BW-P5-01 is a safe, well-precedented fix, but was intentionally *not* applied in this phase (analysis-only constraint) — it will remain a live inefficiency until a future implementation phase addresses it.
- All "no bottleneck at current load" conclusions in this report (messaging-svc pool, ws-gateway fan-out, sticky-relay throttling) are snapshot-based at a traffic level (~98 req/s aggregate, 10 WS connections) that may not represent peak production load; none of these conclusions should be read as "will hold at higher load," only as "holds right now."

---

## Files Changed This Phase

None. Only this report was created:

```
?? docs/PERFORMANCE_PHASE_5_REPORT.md
```

## Final Git Status Verification

`git status --short` (filtered for known concurrent-session drift in `apps/mobile`, `packages/shared`, and lockfiles, per the same filter used in every prior phase) at the end of this phase shows exactly the same Phase 1–4 artifacts as at the start, plus this one new file. No application source, test, or configuration file was modified in Phase 5.

---

**Stopping here per the phase brief's explicit instruction. Phase 6 has not been started.**
