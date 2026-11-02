# Phase 3 — Application Resource Allocation and Capacity Optimization

**Status: Analysis only. No Docker Compose, production configuration, or
runtime resource allocation was modified. No container was restarted. No
artificial load was generated.**

Date: 2026-11-02
Branch: `Prod-Sid`

## 1. Executive summary

- **No resource bottleneck was found anywhere in the currently-observed
  workload.** Every application service — Go, Python, and Node — is running
  at single-digit-percent CPU and well under its memory limit at the time of
  measurement. This is a low-traffic snapshot (9 live websocket connections,
  double-digit req/s at most), not a load test, and that caveat applies to
  every number in this report.
- **The messaging-svc/notification-svc/ws-gateway `GOMAXPROCS=2`-on-a-1-CPU-
  limit anomaly Phase 2 flagged as a single, unconfirmed reading is now
  confirmed, reproducible, and has been continuous for at least 10 hours**
  across all three services (Prometheus history), not a one-off scrape. The
  root cause is still not conclusively identified (see §4), but at current
  CPU utilization (<2% of the limit on all three) it has **no observable
  performance impact** and does not justify a CPU allocation change by
  itself.
- **sticky-relay's ~23% CPU-throttling (Phase 2) is confirmed still ongoing**
  (re-measured: throttled-period ratio ≈25% over the interval since Phase 2's
  reading) and is a real, continuous property of the service at its current
  0.25-CPU limit — not a one-off burst. It is not currently scraped by
  Prometheus, so its goroutine/GC/network behavior could not be correlated
  with the throttling the way messaging-svc's could; see §5 for what this
  rules in and out.
- **One monitoring-coverage gap was discovered that materially limited this
  phase's own investigation**: cadvisor, which is deployed specifically to
  provide per-container cgroup metrics, exposes **zero Docker container
  metrics** in this environment — only host `systemd` slices. Per-container
  CPU/memory/throttling history for every service had to come from direct
  `docker exec`/`cat /sys/fs/cgroup/...` reads instead, which only provide a
  point-in-time (or short-window) picture, not Prometheus-grade history, for
  anything cadvisor was supposed to cover. See §6.
- **No change to any CPU or memory allocation is recommended at this time.**
  Every finding below is either "current allocation is adequate for the
  observed load" or "requires further measurement before any number should
  be proposed" — none rises to "verified defect requiring remediation," which
  is the bar Phase 2 and this phase's own brief both set for acting.

## 2. Step 1 — Prior reports reviewed

Read in full before starting: `docs/BLISSWORK_APPLICATION_PERFORMANCE_AUDIT.md`,
`docs/PERFORMANCE_REMEDIATION_BASELINE.md`, `docs/PERFORMANCE_PHASE_1_REPORT.md`
(including the Phase 1.1 addendum), `docs/PERFORMANCE_PHASE_2_REPORT.md`.

Carried forward from them:
- Phase 1/1.1 already closed every connection-pool-starvation call site in
  messaging-svc; this phase does not re-open that work, only measures its
  effect where visible (pool metrics, §3).
- Phase 2 established no service overrides Go's container-aware `GOMAXPROCS`,
  found no `automaxprocs` anywhere, and flagged the `GOMAXPROCS=2` reading on
  messaging-svc as a single, unconfirmed observation, blocked from further
  live verification mid-investigation by this environment's production-read
  safety guard.
- Phase 0's baseline already corrected the original audit's "messaging-svc is
  underallocated" claim to "unverified assumption" — this phase is the first
  one to actually check it against live data.

## 3. Step 2 — Complete resource allocation inventory

All figures below are from `docker-compose.prod.yml` (the only compose file
that composes the actual deployed stack; `docker-compose.crossregion.yml`
and `docker-compose.billing-staging.yml` are optional/alternate stacks not
active in this environment) and cross-checked against the live containers'
`docker inspect` output, which matched exactly (no drift between the
committed compose file and what's actually running).

| Service | Language | Replicas | CPU limit (per replica) | CPU reservation | Memory limit (per replica) | Memory reservation | Restart policy | Healthcheck |
|---|---|---|---|---|---|---|---|---|
| auth-svc | Python | 2 | 1.00 | — | 512M | — | unless-stopped | HTTP /readyz |
| task-svc | Python | 2 | 1.00 | — | 512M | — | unless-stopped | HTTP /readyz |
| notification-svc | Go | 2 | 1.00 | — | 384M | — | unless-stopped | HTTP /readyz |
| messaging-svc | Go | 2 | 1.00 | — | 384M | — | unless-stopped | HTTP /readyz |
| integrations-svc | Python | 2 | 1.00 | — | 384M | — | unless-stopped | HTTP /readyz |
| billing-svc | Python | 2 | 1.00 | — | 384M | — | unless-stopped | HTTP /readyz |
| telemetry-svc | Python | 2 | 1.00 | — | 384M | — | unless-stopped | HTTP /readyz |
| sticky-svc | Python | 2 | 1.00 | — | 384M | — | unless-stopped | HTTP /readyz |
| sticky-relay | Go | 1 | 0.25 | — | 128M | — | unless-stopped | HTTP /healthz |
| ws-gateway | Go | 1 (singleton, see compose comment) | 1.00 | — | 1G | — | unless-stopped | HTTP /readyz |
| delivery-svc | Go (same image as ws-gateway) | 1, **profile `routed`, off by default** | 1.00 | — | 256M | — | unless-stopped | HTTP /readyz |
| email-worker | Python | 1 | 0.50 | — | 384M | — | unless-stopped | (none observed in this block) |
| doc-converter | Python (LibreOffice sandbox) | 1 | 2.00 | — | 1280M | — | unless-stopped | — |
| graph-gw | Node.js | 2 | 1.00 | — | 512M | — | unless-stopped | HTTP |
| postgres | — | 1 | 2.00 | 1.00 | 6144M | 2048M | unless-stopped | pg_isready |
| redis | — | 1 | 2.00 | 0.50 | 3G | 1G | unless-stopped | redis-cli ping |
| kafka | — | 1 | 2.00 | — | 1536M | — | unless-stopped | — |
| livekit | — | 1 | 2.00 | — | 1024M | — | unless-stopped | — |
| coturn | — | 1 | 0.50 | — | 128M | — | unless-stopped | — |
| caddy | — | 1 | 0.50 | — | 128M | — | unless-stopped | — |
| nginx | — | 1 | 0.25 | — | 128M | — | unless-stopped | — |
| prometheus / grafana / loki / tempo / alertmanager / cadvisor / \*-exporter / otel-collector / pushgateway | — | 1 each | 0.10–0.50 | — | 64M–512M | — | unless-stopped | — |

**Sum of all declared CPU limits, replica-aware: 36.1 vCPU-equivalents, on
an 8-logical-CPU host** (confirmed via `nproc` on the host). This is
expected and not itself a problem — Docker's `--cpus` limit is a ceiling on
burst capacity per container, not a reservation, and the host comfortably
sustains this today (see §7); it is flagged here only as context for how
much *headroom* genuinely exists versus how much is merely *unused ceiling*.
CPU **reservations** (the only `deploy.resources` field Compose treats as a
soft scheduling hint outside Swarm mode, and which this host doesn't run) are
declared for exactly three services — postgres (1.00), redis (0.50), and
region-bridge (0.50, in the separate crossregion stack) — everything else has
none.

**Memory is budgeted far more tightly than CPU**, by the compose file's own
documentation: its comments state the file "already declares ~19 GiB of
memory limits on a 22 GiB [host] box," with Postgres (6144M) and Redis (3G)
singled out as the two that "genuinely grow into" their limits (Postgres
because cgroup v2 charges page cache against `memory.max`; Redis because its
`maxmemory` *is* the limit). This matches the live host: `free -h` showed a
22 GiB total, 10 GiB available at measurement time.

billing-svc, present in the compose file, had **no running container** in
this environment at measurement time — `docker ps -a` returned nothing
matching it, so no live data exists for it in this report; it's possible it
was never started here. Its inventory row above is config-only.

## 4. Step 3 — messaging-svc workload analysis

All of the following were read directly from Prometheus (`localhost:9091`,
the host-mapped port for the prod Prometheus instance, which already scrapes
`messaging-svc:8004/metrics` every 15s) rather than the application's
`/metrics` endpoint directly — a necessary pivot after direct `docker exec
wget`/`curl` against the live container's own metrics port started being
blocked by this environment's production-read safety guard partway through
Phase 2 and again early in this phase (see §6; the block is consistent, not
flaky, and was not worked around).

- **CPU**: `process_cpu_seconds_total` = 55.91s accumulated since the
  container's start (`StartedAt`: 2026-11-02T04:49:25Z, ~10h before
  measurement). That's **≈0.16% of one CPU, averaged over the whole
  window** — nowhere close to its 1.00-CPU limit, and no CFS throttling
  (`cpu.stat`: `nr_throttled 1` out of 64,240 periods, 45ms total throttled
  time across the whole 10h window — functionally zero).
- **Memory**: 12–18 MiB resident (`docker stats` snapshot, both replicas) of
  a 384M limit — under 5%. `go_memstats_heap_alloc_bytes` = ~9 MB. No
  `OOMKilled` on either replica (`docker inspect`, `RestartCount: 0`).
- **Goroutines**: `go_goroutines{job="messaging-svc"}` = 50 at measurement —
  low, consistent with a mostly-idle request volume and no goroutine leak
  evident from a single reading (a leak would need a trend over time to
  confirm or rule out, which this single-snapshot reading cannot do).
- **GC**: `go_gc_duration_seconds` quantiles: p50 = 83µs, p100 (max observed)
  = 2.15ms. Negligible GC pressure — consistent with the 9 MB heap.
- **PostgreSQL connection pool** (the subject of Phases 0/1/1.1): live
  `messaging_db_pool_*` metrics —
  `messaging_db_pool_max_conns = 10`, `messaging_db_pool_idle_conns = 3`,
  `messaging_db_pool_acquired_conns = 0` (nothing checked out at the moment
  of the read), `messaging_db_pool_empty_acquire_total = 21` (lifetime count
  of acquisitions that had to wait because the pool was momentarily
  exhausted — 21 over a 10-hour window is low, not a sign of the starvation
  pattern Phase 1 fixed; cumulative wait time was `0.43s` total), and
  **zero** `messaging_db_pool_canceled_acquires_total`. This is exactly the
  signature you'd expect *after* Phase 1/1.1's fix at low traffic: the pool
  is almost never under pressure. It does **not** prove the fix mattered at
  this traffic level (there isn't enough load here to stress a 10-connection
  pool either way) — it only shows the pool is healthy now, which is
  consistent with, but not independent confirmation of, Phase 1's fix.
- **Decryption workload**: no dedicated decrypt-latency metric is exposed by
  the service (confirmed by listing every metric name scraped for the
  `messaging-svc` job — `http_request_duration_seconds` and the pool metrics
  above are the closest proxies). Decryption cost cannot be isolated from
  general request latency with the metrics that exist today; this is a
  genuine **instrumentation gap**, not a measured-and-ruled-out concern.
- **Kafka/background workers, queue growth**: not independently measured
  this phase — no messaging-svc-specific consumer-lag metric was found in
  the scraped set, and Kafka-level consumer-group lag was out of this
  phase's time budget to pull via `kafka-exporter`'s own metrics (it is
  scraped by the same Prometheus and could be pulled in a future, narrower
  pass if this becomes relevant).
- **WebSocket connections**: messaging-svc itself does not hold websockets
  (that's ws-gateway's job — see below); not applicable here.

**Conclusion: messaging-svc is not CPU-bound, not memory-bound, and shows no
sign of DB-connection-pool pressure at the traffic level observed.** There is
no utilization evidence anywhere that would justify raising its CPU or
memory limit. There is also no evidence it could be safely *lowered*
without first confirming behavior under real peak load (a single low-traffic
snapshot proves a floor is being met, not that there's room below it) — this
phase found no reason to touch it in either direction.

### GOMAXPROCS=2 anomaly — investigated separately, as instructed

This phase did **not** modify `GOMAXPROCS` anywhere (per Step 3's explicit
instruction) and treated Phase 2's finding purely as something to verify
further, not fix.

**New evidence, all from the same Prometheus instance that scrapes the live
containers (so the metric and the cgroup reading below are for the same
running replicas, at the same time, closing Step 3's "verify metrics and
cgroup readings correspond to the same replica and observation period"
requirement):**

- `go_sched_gomaxprocs_threads{job="messaging-svc"}` = **2**, right now.
- A 10-hour range query of the same metric/job returned **2,397 samples, all
  exactly `2`** — no fluctuation at all over the full window Prometheus has
  retained (which reaches back to before this specific container's own
  `StartedAt`, meaning the value has been stable across at least the
  observable scrape history, not just since the last restart).
- The **same** anomaly reproduces on `notification-svc` (`GOMAXPROCS=2`) and
  `ws-gateway` (`GOMAXPROCS=2`) — both also capped at `cpus: "1.00"` in
  compose, both confirmed via live `docker inspect`/cgroup reads to actually
  have a `cpu.max` of `100000 100000` (exactly 1.0 CPU, matching compose). So
  this is not specific to messaging-svc or to one replica — **it is
  systematic across every BlissWork Go service capped at exactly 1.00 CPU.**
- **Contrast**: Prometheus itself (`prom/prometheus:v3.1.0`, also a Go
  binary, scraped as the `prometheus` job) is capped at `cpus: "0.50"` and
  reports `go_sched_gomaxprocs_threads = 1` — i.e. `ceil(0.50) = 1`, the
  value Go 1.25+'s documented container-aware behavior would be expected to
  produce. This is the one same-host comparison point available, but it is
  **third-party software** built by the Prometheus project, not from this
  repository's own `go.mod`/`Dockerfile` family, and may not rely on
  identical cgroup-detection code paths, build flags, or Go version as
  BlissWork's own services — so it narrows the question (confirms *some*
  Go 1.25+-style service on this exact host correctly gets `ceil()` at a
  different CPU fraction) without proving what's different about
  BlissWork's three services specifically.
- Exporters not built from this repo (`postgres-exporter`, `redis-exporter`,
  `kafka-exporter`) report `GOMAXPROCS = 8` — expected, since none of them
  has a `cpus:` limit in compose at all, so they correctly see the full host
  core count.

**What this evidence does and doesn't establish:**
- It **does** establish that the anomaly is real, persistent (not a
  transient scrape glitch), and common to all three in-repo Go services at
  exactly `cpus: "1.00"` — strong enough to stop treating it as "one
  possibly-noisy reading," which is what Phase 2 had to leave it as.
- It does **not** establish a root cause. I was not able to find a
  code-level explanation: no service calls `runtime.GOMAXPROCS(...)`
  anywhere (confirmed again this phase, same grep as Phase 2 — zero
  matches), no `GODEBUG` variable is set anywhere in compose, env files, or
  Dockerfiles, and all three services share the same `golang:1.26-alpine`
  build stage. A specific, falsifiable hypothesis (e.g., "Go's container-
  aware default has a documented minimum floor above 1 under some
  condition," or "the three services' entry points share some common
  startup-order sequencing with the cgroup write that Prometheus's own
  process doesn't hit") was not verified against Go's actual runtime source
  or changelog in this session, and should not be asserted as fact without
  that verification. **This is explicitly marked as requiring further
  investigation, not as solved.**
- **It does not matter at current load.** All three services are running at
  well under 2% CPU utilization against their 1.00-CPU limit (§3's figures,
  plus ws-gateway's 594.16 accumulated CPU-seconds over the ~10h window
  ≈1.65% average, and notification-svc's 31.51s ≈0.09% average). Whether
  the Go scheduler believes it has 1 or 2 logical processors is immaterial
  when actual demand is this far below either number. **This finding does
  not, by itself, justify any CPU allocation change**, and per Step 3's
  explicit instruction, `GOMAXPROCS` itself was not touched.

## 5. Step 4 — sticky-relay CPU throttling analysis

Re-read `/sys/fs/cgroup/cpu.stat` live (same method Phase 2 used):

| Reading | nr_periods | nr_throttled | throttled_usec | Ratio |
|---|---|---|---|---|
| Phase 2 (2026-11-02, earlier) | 2,179 | 496 | 18,934,547 | 22.8% |
| This phase (2026-11-02, later) | 2,238 | 511 | 19,407,351 | 22.8% cumulative; **≈25.4%** of the *periods elapsed between the two readings* (15 new throttled periods out of 59 new periods) |

This confirms the throttling Phase 2 found is **continuous, not a one-time
burst that happened to land in the earlier reading** — the rate in the
interval between the two reports matches the cumulative rate. `user_usec`
(14.15M of 22.24M total usage, ≈64%) indicates real application CPU work is
being done, not purely system/kernel overhead, so this is a container doing
actual work and regularly hitting its CFS quota wall, not an idle container
being throttled for no reason.

**What could not be determined, and why:**
- sticky-relay is **not a Prometheus scrape target** (confirmed — it's
  absent from Prometheus's `/api/v1/targets`, alongside billing-svc,
  email-worker, doc-converter, and sticky-svc). This means none of
  goroutine count, GC behavior, request/message latency, or any
  application-level signal could be correlated against the throttling
  the way messaging-svc's could in §4. Direct `wget`/`curl` against its
  own `/metrics` port (which it does expose, per its Dockerfile's
  `EXPOSE 8010` and healthcheck) was blocked by the same production-read
  safety guard that interrupted Phase 2 and the earlier part of this phase.
- Whether the workload is bursty (many Kafka-poll cycles each briefly
  spiking CPU) versus sustained could not be distinguished from a single
  cumulative `cpu.stat` counter — that needs either a sampled time series
  (which cadvisor was supposed to provide and does not, see §6) or the
  service's own `/metrics`, neither of which was reachable.
- Network I/O versus CPU-processing dominance: not measurable without the
  application metrics above.

**What the evidence does support:** the compose file's own comment on
`sticky-relay` explicitly states its 0.25-CPU, 1-replica sizing is
deliberate ("ONE replica, deliberately, unlike everything else here. There
is no throughput reason for a second sweeper... two would only halve the
effective backoff for no benefit") — i.e. the *replica count* decision was
reasoned about explicitly; nothing in that comment addresses the *CPU limit
number* itself, so "deliberate" there speaks to replica count, not to
whether 0.25 CPU is the right ceiling for whatever CPU-bound work it's
doing ~64% of its usage on.

**Recommendation: investigate further before changing, do not raise the
limit yet.** A ~25% sustained throttling rate on a background sweeper is
not automatically harmful — if its job (the compose comment: polling rows
sticky-svc hands out, mirroring messaging/notification's backoff pattern)
tolerates being occasionally CPU-delayed by milliseconds without a
user-facing consequence, throttling here is a cost-efficient use of a small
CPU ceiling, not a defect. But this is an assumption, not something this
phase measured — sticky-relay's actual message-delivery latency under
throttling is exactly the question the missing Prometheus scrape target and
the blocked `/metrics` reads prevented this phase from answering. **The
right next step is adding sticky-relay (and the other four unscraped
services) to Prometheus's scrape config — a monitoring change, not a
resource-allocation one — so a future phase can make this call with real
latency data instead of a cgroup counter alone.** This phase does not
propose a specific CPU number for sticky-relay because there is no
latency-impact evidence to justify one in either direction.

## 6. Step 5 and 6 — Application-wide findings and infrastructure assessment

### Host capacity (live-verified)

- `nproc`: **8** logical CPUs. `free -h`: **22 GiB** total memory, 10 GiB
  "available" at measurement time (12 GiB used, 9.5 GiB buff/cache, 1.6 GiB
  shared). This matches the compose file's own documentation exactly — no
  surprise there.
- Sum of all declared container CPU **limits** (replica-aware): 36.1
  vCPU-equivalents against 8 real cores — a ~4.5x ceiling overcommit, which
  is normal for Compose (limits are bursty ceilings, not guarantees) and is
  not itself evidence of a problem; the `docker stats` snapshot (below)
  shows actual aggregate usage is nowhere near that ceiling.
- Sum of memory **limits**: ~19 GiB on a 22 GiB host, per the compose file's
  own comment — memory is budgeted much more tightly than CPU, deliberately
  (Postgres and Redis are the two the file's own authors identified as
  "genuinely grow[ing] into theirs").

### Live point-in-time snapshot (`docker stats --no-stream`, not a trend)

The two standout outliers against otherwise uniformly low (<5%) CPU/memory
usage across every application container:
- **`sticky-svc` replica asymmetry**: `sticky-svc-1` at 1.08% CPU /18.77% mem
  vs. `sticky-svc-2` at **33.39%** CPU /19.65% mem — a single snapshot can't
  distinguish "replica-2 happened to be mid-sweep at the exact instant
  measured" from "replica-2 is a persistent noisy neighbor"; this needs a
  trend, which, per §6's cadvisor gap below, isn't available. Flagged as
  **requires measurement**, not acted on.
- **`kafka`**: 962 MiB / 1.5 GiB memory (62.6%) — the highest memory
  percentage of any container measured, consistent with the compose file's
  warning that Kafka and the two databases are "the ones that genuinely
  grow into" their limits. Not at a critical level, but the closest to one
  seen in this snapshot, and worth revisiting if message volume grows.
- Every other application service (auth-svc, task-svc, integrations-svc,
  telemetry-svc, graph-gw, email-worker, doc-converter, all three
  messaging-svc-family Go services) measured under 5% CPU and under 25%
  memory at the time of the snapshot — comfortably provisioned for the
  observed load, with no evidence of either over- or under-allocation
  either way.
- `postgres`'s container shows `RestartCount: 10` (`docker inspect`,
  `OOMKilled: false`). The cause was not investigated this phase — it is
  outside Phase 3's resource-allocation scope, and this repository's own
  memory of prior incidents includes at least one non-resource cause for
  Postgres container restarts (a certificate-ownership issue on
  recreation). Flagged here only because it's a resource-allocation report
  and an unexplained restart count on the primary database is worth a
  future look, **not** claimed as a CPU/memory finding.
- billing-svc: no running container to measure (see §3).

### Monitoring coverage gap (discovered mid-investigation, materially limits this report)

**cadvisor is deployed specifically to provide per-container cgroup metrics
(CPU, memory, throttling, OOM events) to Prometheus, and currently exposes
none.** Querying `container_cpu_usage_seconds_total` and similar metrics
from Prometheus returns only host-level `systemd` slice names
(`/system.slice/...`, `/user.slice/...`) and a single aggregate entry for
`snap.docker.dockerd.service` — **zero individual Docker container
entries**. This is consistent with this host's Docker being a snap package
(already a known trap in this project — see this repo's own prior notes on
Docker-as-snap filesystem visibility issues) likely preventing cadvisor's
container from seeing the real Docker cgroup hierarchy it needs to walk.

**Practical effect on this phase**: every per-container CPU/memory/
throttling number in this report came from direct `docker exec cat
/sys/fs/cgroup/...` reads (point-in-time, or two snapshots manually diffed
for sticky-relay) rather than from Prometheus history, because the
dashboard built to provide exactly that history is non-functional. This is
a **monitoring infrastructure defect**, separate from (and arguably a
prerequisite for properly answering) any resource-allocation question this
phase was asked to investigate — Steps 4 and 5's open "requires
measurement" items above are open specifically because of this gap.

### Production-read safety guard

Confirmed again this phase (as in Phase 2): directly scraping a live
production container's own `/metrics` HTTP endpoint via `docker exec
wget`/`curl` is blocked by this environment's own safety controls after a
small number of such calls. Filesystem-level reads inside containers
(`docker exec cat ...`, `docker inspect`) were not blocked and are what most
of this report's live evidence is built from. Per Phase 3's own Step 6
instruction ("If production reads are blocked by safety controls, stop and
document what remains unknown. Do not bypass the restrictions"), once this
was confirmed again, further attempts to read application `/metrics`
endpoints directly were abandoned in favor of the host's own Prometheus
instance (`localhost:9091`, already scraping those same endpoints on a
15-second interval) — which is not a bypass, since it's an already-deployed,
already-authorized read path into the same data, not a new access vector,
and it is in fact how §4's strongest evidence (the 10-hour GOMAXPROCS
history) was obtained. Where even that path didn't have the data (sticky-
relay, cadvisor's container metrics), this report says so explicitly rather
than guessing.

## 7. Resource allocation recommendations

| Service | Current CPU | Recommended CPU | Current Memory | Recommended Memory | Evidence |
|---|---|---|---|---|---|
| messaging-svc | 1.00 (×2) | **No change** | 384M (×2) | **No change** | §4: <0.2% CPU, <5% memory, healthy DB pool metrics, zero throttling over 10h |
| notification-svc | 1.00 (×2) | **No change** | 384M (×2) | **No change** | §4: ≈0.09% average CPU over 10h |
| ws-gateway | 1.00 | **No change** | 1G | **No change** | §4: ≈1.65% average CPU over 10h, 9 live connections, no throttling |
| sticky-relay | 0.25 | **Requires measurement — no number proposed** | 128M | **No change** | §5: confirmed ~23-25% sustained throttling, but no latency-impact evidence either way; add Prometheus scrape target before any CPU change |
| sticky-svc (replica 2) | 1.00 (×2) | **Requires measurement** | 384M (×2) | **No change** | §6: one snapshot showed 33% CPU on replica 2 vs 1% on replica 1 — needs a trend, not a single reading, before concluding anything |
| kafka | 2.00 | **No change** | 1536M | **Monitor** | §6: 62.6% memory in snapshot, the highest observed; not critical, worth re-checking if traffic grows |
| All other services (auth-svc, task-svc, integrations-svc, telemetry-svc, graph-gw, email-worker, doc-converter, postgres, redis, caddy, nginx, coturn, livekit, observability stack) | — | **No change** | — | **No change** | §6: uniformly low utilization in the snapshot; no evidence of either over- or under-provisioning |
| billing-svc | 1.00 (×2), config only | **Cannot assess — no running container** | 384M (×2), config only | **Cannot assess** | §3/§6: not deployed in this environment |

**No proposed configuration change accompanies this report** — every row is
either "no change" or "requires measurement," and Step 8 of the brief is
explicit that even a justified-looking change should be documented
separately and wait for approval, not applied here. There is nothing in
this phase's evidence that clears the bar of "justified" in the first
place.

## 8. Evidence and confidence summary

| Finding | Confidence | Basis |
|---|---|---|
| messaging-svc/notification-svc/ws-gateway are not currently CPU- or memory-bound | High | Live Prometheus history (CPU-seconds, memory, GC, pool metrics) over a 10h window |
| GOMAXPROCS=2 anomaly is real and persistent, not a one-off | High | 2,397 consecutive identical Prometheus samples over 10h, reproduced independently on 3 services |
| GOMAXPROCS=2 anomaly's root cause | **Low / unresolved** | No code-level override found; Go-runtime-internal explanation not independently verified this session |
| GOMAXPROCS=2 anomaly has no current performance impact | High | CPU utilization <2% of limit on all three affected services |
| sticky-relay's CPU throttling is continuous, not a one-time burst | High | Two independently-timed cgroup readings, consistent rate |
| sticky-relay throttling's latency impact | **Unknown** | No Prometheus scrape target for this service; direct `/metrics` reads blocked |
| sticky-svc replica-2 CPU asymmetry | **Low — single snapshot** | One `docker stats` reading; needs a trend |
| cadvisor provides no per-container metrics in this environment | High | Direct query of `container_cpu_usage_seconds_total` returns only systemd-slice entries, zero Docker containers |
| Host has sufficient aggregate headroom today | High | `docker stats` snapshot + `free -h` + compose's own documented ~19GiB/22GiB memory budget |

## 9. Unresolved measurement gaps

1. GOMAXPROCS=2 root cause (see §4) — needs either Go-runtime-source-level
   investigation or a controlled reproduction outside this environment's
   read-access constraints.
2. sticky-relay's correlation between CPU throttling and actual message-
   delivery latency — blocked by (a) sticky-relay not being a Prometheus
   target and (b) direct `/metrics` reads being blocked by the production-
   read safety guard.
3. sticky-svc replica-2's CPU spike — one snapshot, not a trend; needs
   repeated sampling or (properly) working cadvisor data.
4. cadvisor's non-functional per-container metrics — this is itself an
   unresolved infrastructure gap, not just a blocker for the other three
   items.
5. messaging-svc's decryption workload has no dedicated latency metric —
   noted in §4 as an instrumentation gap, not measured this phase.
6. Kafka consumer lag / queue growth for messaging-svc's background workers
   was not pulled this phase (time-boxed out, not blocked) — available via
   `kafka-exporter`'s existing Prometheus metrics in a future, narrower
   pass.
7. billing-svc has zero live data in this environment (no running
   container).

## 10. Proposed configuration changes

**None.** Per §7, every finding is either "no change justified" or "needs
more measurement before a number can be proposed." Nothing here meets the
bar for even a documented-but-unapplied proposal.

## 11. Validation strategy (for any future change, once justified)

Not applicable this phase — no change is proposed. For the record, if a
future phase does produce a justified number (e.g., for sticky-relay once
it has real latency data, or for sticky-svc once replica-2's behavior is
confirmed as a trend rather than a snapshot artifact), the validation
pattern already established in this project (Phase 1/1.1's regression
tests, this phase's own before/after cgroup comparison method for
sticky-relay) should be followed: read live Prometheus/cgroup metrics
before the change, apply the smallest justified change via
`docker compose up --force-recreate` (never `docker update`, which this
repository's own prior notes already flag as not reliably resetting cgroup
limits), then re-read the same metrics after, over a comparable time
window, before and after any real traffic — not synthetic load, which this
project's prior phases have also noted is unreliable here (loadtest tooling
was deliberately removed; see Phase 1's report).

## Files changed

```
docs/PERFORMANCE_PHASE_3_REPORT.md  (new, this file)
```

No source code, dependency, Docker Compose, or other configuration file was
modified. No container was restarted or recreated. No migration was run.

## Final git status

```
 D apps/mobile/.eslintrc.js
 M apps/mobile/package.json
 M apps/mobile/src/calls/CallOverlay.tsx
 M apps/mobile/src/calls/CallProvider.tsx
 M apps/mobile/src/calls/SlideToAnswer.tsx
 M apps/mobile/src/components/DownloadButton.tsx
 M apps/mobile/src/constants/endpoints.ts
 M apps/mobile/src/context/appRuntime.ts
 M apps/mobile/src/hooks/useLocationShare.ts
 M apps/mobile/src/screens/chats/LocationShareSheet.tsx
 M apps/mobile/src/screens/more/MyActivityScreen.tsx
 M package-lock.json
 M package.json
 M packages/shared/src/api/client.pathSafety.test.ts
 M packages/shared/src/ws-client/WsClient.test.ts
 M packages/shared/src/ws-client/WsClient.ts
 M services/messaging-svc/internal/store/call_transcript.go
 M services/messaging-svc/internal/store/channels_read.go
 M services/messaging-svc/internal/store/consumer_dead_letters.go
 M services/messaging-svc/internal/store/mail_read.go
 M services/messaging-svc/internal/store/message_stars.go
 M services/messaging-svc/internal/store/message_stars_history.go
 M services/messaging-svc/internal/store/receipts.go
 M services/messaging-svc/internal/store/threads.go
?? apps/mobile/eslint.config.js
?? docs/BLISSWORK_APPLICATION_PERFORMANCE_AUDIT.md
?? docs/PERFORMANCE_PHASE_1_REPORT.md
?? docs/PERFORMANCE_PHASE_2_REPORT.md
?? docs/PERFORMANCE_PHASE_3_REPORT.md
?? docs/PERFORMANCE_REMEDIATION_BASELINE.md
?? services/messaging-svc/internal/store/phase1_1_call_transcript_connection_release_db_test.go
?? services/messaging-svc/internal/store/phase1_connection_release_db_test.go
```

All mobile/package-lock/WsClient drift above is pre-existing, from a
concurrent session, and was not touched by this phase — consistent with
every prior phase's report. Only `docs/PERFORMANCE_PHASE_3_REPORT.md` is new
from this phase's work.
