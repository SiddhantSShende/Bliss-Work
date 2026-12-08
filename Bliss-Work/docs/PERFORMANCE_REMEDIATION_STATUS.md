# BlissWork performance remediation — consolidated status (Phases 0–5.10)

> **This is the authoritative performance-remediation document.** It was Phase 5.10, the read-only consolidation of
> Baseline–5.9, and since the 2026-11-04 documentation cleanup it also absorbs the facts that only the individual
> phase reports held (**Appendix A**). Those reports are retired (marked † below); they remain in git history —
> `git show 8e2fe50a:Bliss-Work/docs/<FILE>.md`. The four detail reports (5.1, 5.4, 5.5, 5.9) were retired on 2026-11-05 once no source cited them; their unique evidence is in Appendix A (*Evidence carried from the retired detail reports*). Architecture write-up (service communication, request paths):
> [`architecture/SERVICE_ARCHITECTURE.md`](architecture/SERVICE_ARCHITECTURE.md); the baseline audit file was merged into it and into Appendix A on 2026-11-05. Point-in-time as of 2026-11-02 — **re-verify deployment state before
> acting on any "not deployed" row** (the project's own note: docs here drift).

## Production status addendum (2026-11-05 — supersedes the "not deployed" rows below)

Checked read-only on the production host (details and method: `operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` §5.1). The rest of this document is point-in-time as of 2026-11-02 and is left as written.

| Item | Status on 2026-11-05 |
|---|---|
| **Gate A** — Phase 5.6 instrumentation (DEK-cache and DB-pool metrics) | **Live.** It reached production through the normal deploy of commit `99244974` (2026-11-03), not through the gate procedure described in §14: `dek_cache_hits_total` (5 series) and `db_pool_acquire_duration_seconds_count` are scraped. The "single mandatory blocker" in §12 (bundle into one commit) is therefore resolved for the Phase 5.6 code. Phases 5.6 and 5.7 rows of the matrix, and the first three rows of §4.5, are out of date |
| **Gate B** — Prometheus reload (`otel-collector-self`, `sticky-relay` jobs) | **Not applied.** Prometheus last loaded its configuration on 2026-09-29; those jobs are absent from the active targets. A reload would also load the 40 alert rules added since, which is a larger change than this gate describes |
| **Gate C** — `OTEL_EXPORTER_OTLP_ENDPOINT` | **Not applied.** No `OTEL_*` variable in the running `auth-svc` or `telemetry-svc` environment; no collector span series |
| **Gate D** — cAdvisor image | **Not applied, and Phase 8 (2026-11-05) found it would not deliver what it promises.** The running container is `gcr.io/cadvisor/cadvisor:v0.49.1`. Run in isolation on this host, the pinned `v0.60.5` still emits an empty `name` label on snap Docker 29.8 (containerd snapshotter) — it needs `--containerd=/var/run/snap.docker/containerd/containerd.sock` just to register the Docker factory, and even then names stay empty. It also needs `DOCKER_ROOT_DIR=/var/snap/docker/common/var-lib-docker` (unset in `.env.prod`; the compose default `/var/lib/docker` does not exist here). Recommendation: **defer**; see the Phase 8 report §7. **Phase 9 (2026-11-05, read-only):** the *running* v0.49.1 is worse than "empty name" — it exports **no Docker container at all** (only systemd cgroups; its log shows `failed to identify the read-write layer ID` for every container, ~600 lines per 10 min, a 1.7 GB uncapped log). So all container-level alerts are blind; `ContainerTelemetryMissing` now reports it (Phase 9 report §9) |
| Phase 5.9 repository changes | Still repository-only for B, C and D; the compose image reference is in the working tree (uncommitted changes by others are present in that file) |
| `/auth/me` investigation | Unblocked in principle by the live Phase 5.6 metrics (§7 "Gate A" prerequisites are met); Gate C is still missing for span-level data |
| Deployed build | images tagged `99244974`, 8 commits behind `HEAD`; the frontend rework (`lazyRoute`, `connectionHealth`, `navPending`) and the `Retry-After` CORS fix are **not** in it |

## 1. Executive Summary

This phase is a read-only consolidation of Phases 1 through 5.9. No file
was changed, no service touched, no production configuration altered.
Its purpose is to produce one authoritative list of what is genuinely
done, what is implemented-but-undeployed, what remains unresolved, and
what blocks the single coordinated release.

**Headline numbers** (detail in the sections below):

- **15 phases completed** (Baseline, 1, 2, 3, 4, 5, 5.1–5.9).
- **1 confirmed-unresolved performance anomaly**: `/auth/me`'s periodic
  latency spike (p99 ~99ms → ~470–500ms, 20–40min duration, every
  1.5–2.5h). Root cause still unknown after two dedicated investigations
  (Phase 5.1 ruled out decryption cost; Phase 5.4 ruled out KMS/Vault).
- **1 probable-but-unproven finding carried forward**: the
  `GOMAXPROCS=2` anomaly on messaging-svc/notification-svc/ws-gateway
  (Phase 3) — confirmed real and reproducible, but its Go-runtime-internal
  root cause was never independently verified, and it has no measured
  performance impact.
- **3 real observability gaps**: billing-svc and sticky-relay have no
  tracing module at all (code gap, not a config gap); doc-converter was
  newly confirmed in this phase to have no tracing module either. None
  of the three is a release blocker on its own — see Section 6.
- **0 security or reliability issues found in this phase that block
  release** — Phase 5.6/5.9's implementation and configuration were
  re-inspected and remain sound (Section 8).
- **Remaining implementation work is entirely about *shipping* what
  already exists**, not writing new code: one bundled commit + the
  standard `make prod-deploy` is the only missing step for Phase 5.6 and
  5.9's work to reach production. No new application code is identified
  as required before release.

The system is **not** yet ready for final regression testing in
production, because none of the instrumentation or configuration this
project built over Phases 5.6–5.9 has been deployed. It **is** ready for
the coordinated release to be assembled and reviewed, pending the user's
decision on commit scope.

## 2. Complete Phase Completion Matrix

| Phase | Subject | Status | Deliverable |
|---|---|---|---|
| Baseline | Initial application performance audit | Complete | `PERFORMANCE_REMEDIATION_BASELINE.md` †, `BLISSWORK_APPLICATION_PERFORMANCE_AUDIT.md` † |
| 1 | Decrypt-inside-transaction / connection-release fixes | Complete, code present and tested (verified this phase, §8) | `PERFORMANCE_PHASE_1_REPORT.md` † + `services/messaging-svc/internal/store/phase1_connection_release_db_test.go` |
| 1.1 | Call-transcript connection-release fix | Complete, test present | `services/messaging-svc/internal/store/phase1_1_call_transcript_connection_release_db_test.go` |
| 2 | Container-aware GOMAXPROCS verification, resource audit | Complete; flagged the GOMAXPROCS=2 anomaly for Phase 3 | `PERFORMANCE_PHASE_2_REPORT.md` † |
| 3 | GOMAXPROCS anomaly deep-dive, sticky-relay CPU throttling, resource/service inventory | Complete; anomaly confirmed real but root cause unresolved (carried forward, §5/§9) | `PERFORMANCE_PHASE_3_REPORT.md` † |
| 4 | Distributed tracing instrumentation review + Go pgx tracer fix | Complete, code present (`dbtracing.go`, verified this phase) | `PERFORMANCE_PHASE_4_REPORT.md` † |
| 5 | App-wide benchmarking | Complete | `PERFORMANCE_PHASE_5_REPORT.md` † |
| 5.1 | `/auth/me` optimization attempt | **Implemented, benchmarked, reverted** — the `asyncio.to_thread` batching regressed performance; original code restored, regression tests kept | `PERFORMANCE_PHASE_5_1_REPORT.md` † |
| 5.2 | Tempo trace-ingestion diagnosis | Complete — root cause is a single missing env var, not a broken pipeline | `PERFORMANCE_PHASE_5_2_REPORT.md` † |
| 5.3 | Kafka partition-lag root cause | Complete — confirmed benign, by design (no active consumer group members in single-site mode) | `PERFORMANCE_PHASE_5_3_REPORT.md` † |
| 5.4 | DEK cache / KMS / encryption latency investigation | Complete — ruled out as the `/auth/me` spike cause | `PERFORMANCE_PHASE_5_4_REPORT.md` † |
| 5.5 | Observability gap-closure planning | Complete (planning only) | `PERFORMANCE_PHASE_5_5_REPORT.md` † |
| 5.6 | DEK-cache / DB-pool metrics implementation | **Implemented and unit/integration-tested; not deployed** | `PERFORMANCE_PHASE_5_6_REPORT.md` † |
| 5.7 | Production observability activation readiness planning | Complete (planning only; 4 gates defined, none granted) | `PERFORMANCE_PHASE_5_7_REPORT.md` † |
| 5.8 | Gate A execution attempt | **Not executed** — stopped on the deploy-pipeline conflict, by user choice | `PERFORMANCE_PHASE_5_8_REPORT.md` † |
| 5.9 | Observability configuration implementation | **Implemented (Prometheus job, cAdvisor image ref) and OTEL template re-verified; not deployed** | `PERFORMANCE_PHASE_5_9_REPORT.md` † |
| 5.10 | This audit | Complete (this document) | `PERFORMANCE_REMEDIATION_STATUS.md` |

† retired in the 2026-11-04 documentation cleanup; its unique facts are in Appendix A.

## 3. Current Service Inventory

Revalidated directly against `docker-compose.prod.yml`'s service list and
`docker ps` (not assumed from the previously-cited 14-service list, which
is revised below).

**Services actually defined in the production stack**
(`docker-compose.prod.yml`), with runtime and dependency classification:

| Service | Language | DB | Redis | Kafka | HTTP | WS | Crypto | Prometheus | OTEL module | Health check |
|---|---|---|---|---|---|---|---|---|---|---|
| auth-svc | Python | Yes | — | Producer | Yes | — | Yes (shared crypto) | Yes | Yes (`app/tracing.py`) | Yes |
| task-svc | Python | Yes | — | Producer+Consumer | Yes | — | Yes | Yes | Yes | Yes |
| notification-svc | Go | Yes | — | Consumer | Yes | — | — | Yes | Yes | Yes |
| messaging-svc | Go | Yes | — | Producer+Consumer | Yes | — | Yes (own Go crypto) | Yes | Yes (`internal/tracing`) | Yes |
| integrations-svc | Python | Yes | — | Producer+Consumer | Yes | — | Yes | Yes | Yes | Yes |
| billing-svc | Python | Yes | — | — | Yes | — | — | **Defined in compose but not running in production** (confirmed via `docker ps`; no container) | **No tracing module** | Unknown — not running |
| telemetry-svc | Python | Yes | — | Consumer | Yes | — | Yes | Yes | Yes | Yes |
| sticky-svc | Python | Yes | — | Producer | Yes | — | — | Yes | Yes | Yes |
| sticky-relay | Go | — | — | Consumer | Yes (healthz only) | — | — | Yes (job exists; confirmed resolved since Phase 3, see §9) | **No tracing module** | Yes |
| ws-gateway | Go | — | Yes | Producer+Consumer | Yes | Yes | — | Yes | Yes | Yes |
| delivery-svc | Go | — | — | Consumer | Yes | — | — | Yes (job defined; DNS resolves no targets while profile `routed` is inactive) | Yes (shares ws-gateway binary) | Shares ws-gateway image |
| graph-gw | TypeScript | — | — | — | Yes | — | — | Yes | Yes (`src/tracing.ts`) | Yes |
| email-worker | Python | — | — | Consumer | — | — | — | **Not scraped** (no HTTP listener; by design, per `prometheus.yml`'s own comment) | Yes | None (no listener) |
| doc-converter | Node/TS (confirm) | — | — | — | Yes | — | — | **Not scraped** (deliberate network isolation, per `prometheus.yml`'s own comment) | **No tracing module found** (newly confirmed this phase) | Yes |

**Infrastructure / exporter services** (unchanged roles, not
re-audited in depth this phase): postgres, redis, kafka, kafka-init,
otel-collector, prometheus, pushgateway, postgres-exporter,
redis-exporter, kafka-exporter, cadvisor, alertmanager, tempo, loki,
grafana, nginx, caddy, coturn, livekit, web-builder.

**Corrections to the previously-assumed inventory** (per this phase's
explicit instruction not to assume it is complete):

- **region-bridge exists in `docker-compose.prod.yml` only as part of the opt-in `crossregion` profile (merged in from the overlay `docker-compose.crossregion.yml` on 2026-12-07; when this was written it did not exist in that file at all).**
  It is only defined in `docker-compose.yml` (dev) and
  the `crossregion` profile of `docker-compose.prod.yml` (formerly `docker-compose.crossregion.yml`; a separate, not-currently-deployed
  cross-region topology). It is not part of the current single-region
  production stack, has no running container, and is out of scope for
  every gate in this project to date. Listing it alongside the 13
  production services in earlier phase prompts was inaccurate; it is
  called out here so it is not carried forward as a false blocker.
- **delivery-svc and billing-svc are defined in compose but have no
  running production container** — confirmed via `docker ps`: no
  `task-board-prod-delivery-svc-*` or `task-board-prod-billing-svc-*`
  container exists. delivery-svc is gated behind the `routed` Compose
  profile (inactive); billing-svc has never been added to the main
  stack's active service set despite having a compose block (consistent
  with Phase 5.7/5.8's finding that it only runs today under
  the `billing-staging` profile's isolated network in `docker-compose.yml`, formerly `docker-compose.billing-staging.yml`).
- **doc-converter's tracing status was not previously assessed** and is
  newly confirmed here: it has no tracing module in its source tree, and
  is also not a Prometheus scrape target (by deliberate network-isolation
  design, per `prometheus.yml`'s own comment, re-verified in Phase 5.9
  not to have changed).

## 4. Consolidated Findings Register

### 4.1 Confirmed performance bottlenecks

None remain confirmed and unaddressed. The three confirmed bottlenecks
from Phases 1–3 (decrypt-inside-transaction holding connections,
call-transcript connection leak, and the sticky-relay CPU-throttling
observation) are either fixed-and-tested (the first two) or
measured-but-inconclusive (the third — see §4.3).

### 4.2 Probable performance bottlenecks

| Finding | Phase | Component | Evidence | Status | Impact | Action | Priority | Blocks release? |
|---|---|---|---|---|---|---|---|---|
| GOMAXPROCS=2 on a 1-CPU-limit container | 3 | messaging-svc, notification-svc, ws-gateway | `go_sched_gomaxprocs_threads` = 2 for 10h straight (2,397 identical samples), reproduced on 3 services independently; a 0.50-CPU service correctly reports 1 | Still active, unverified root cause; no code-level override found | None measured — CPU utilization <2% of limit on all three | Needs Go-runtime-source-level investigation or an upstream report; not a user-facing issue today | Low | No |

### 4.3 Unresolved performance anomalies

| Finding | Phase | Component | Evidence | Status | Impact | Action | Priority | Blocks release? |
|---|---|---|---|---|---|---|---|---|
| `/auth/me` periodic latency spike | 5.1, 5.4 | auth-svc | p99 ~99ms baseline → ~470–500ms spike, lasting 20–40min, recurring every 1.5–2.5h; decryption cost (5.1) and KMS/Vault (5.4) both directly measured and ruled out | **Unresolved** — highest-priority open performance question in this project | Periodic user-facing latency increase on the most frequently called auth endpoint | See §7 for what instrumentation, once deployed, would be needed to isolate it further; do not guess a cause without that data | High | **Not a hard blocker** (pre-existing production behavior, not introduced by any of this project's changes), but should be prioritized for the next investigation phase after deployment |
| sticky-relay CPU throttling (~23–25%) | 3 | sticky-relay | Confirmed via host cgroup inspection, reproduced across two phases | Still unverified for actual impact — no Prometheus history existed at measurement time because sticky-relay was not yet a scrape target | Unknown — Phase 3 explicitly declined to propose a CPU change without data | Now that `prometheus.yml` has a `sticky-relay` job (confirmed present in this phase, §9 — the exact gap Phase 3 asked to be closed), revisit this once the job is actually scraping (requires Prometheus activation, Gate B) | Medium | No |

### 4.4 Completed remediations

| Finding | Phase | Component | Verified this phase? |
|---|---|---|---|
| Decrypt-outside-transaction fix | 1 | messaging-svc store layer | Yes — `phase1_connection_release_db_test.go` present and still matches the fix description |
| Call-transcript connection-release fix | 1.1 | messaging-svc | Yes — `phase1_1_call_transcript_connection_release_db_test.go` present |
| pgx query tracer (span emission on every SQL call) | 4 | messaging-svc | Yes — `internal/store/dbtracing.go` present, wired into both `New()` and `WithReplica()` |
| `/auth/me` batched-decrypt optimization | 5.1 | auth-svc | Yes — confirmed reverted; `app/service.py`'s `user_dto()` uses the original 3 sequential `await decrypt()` calls, with a comment explaining why; regression test suite kept |
| Tempo ingestion root cause identified (missing env var, not a broken pipeline) | 5.2 | otel-collector/Tempo | Not re-verified this phase (read-only finding, no code artifact to check) |
| Kafka lag root cause identified (benign, by design) | 5.3 | auth-svc routing | Re-confirmed this phase: `_routing_consumer_started = bool(settings.site_endpoint_map)` still present in `app/main.py` |

### 4.5 Implemented but undeployed changes

| Change | Phase | Files | Deployed to production? |
|---|---|---|---|
| DEK-cache hit/miss/duration metrics (Go) | 5.6 | `services/messaging-svc/internal/crypto/metrics.go`, `crypto.go` | No — confirmed absent from messaging-svc's live `/metrics` in Phase 5.8 and not re-deployed since |
| DEK-cache hit/miss/duration metrics (Python) | 5.6 | `services/shared/crypto/crypto.py` | No — same shared package also used by task-svc, integrations-svc, telemetry-svc; none rebuilt |
| auth-svc DB-pool acquire-duration histogram + timeout counter | 5.6 | `services/shared/db_pool_metrics/db_pool_metrics.py`, `services/auth-svc/app/db.py` | No |
| Prometheus `otel-collector-self` scrape job | 5.9 | `infra/observability/prometheus.yml` | No — live container's loaded config still differs from the tracked file (confirmed by MD5 comparison in Phase 5.9); requires a reload |
| cAdvisor image correction (`v0.49.1` → `ghcr.io/google/cadvisor:v0.60.5`, digest-pinned) | 5.9 | `docker-compose.prod.yml` | No — running container confirmed still on `v0.49.1` |
| OTEL endpoint template | Pre-existing (confirmed complete in 5.9, no new work) | `.env.prod.example` | N/A — repo template only; live `.env.prod` still has the variable unset (confirmed absent in Phase 5.7/5.8) |

### 4.6 Missing instrumentation

| Gap | Component | Intentional or accidental? | Blocks release? |
|---|---|---|---|
| No tracing module | billing-svc | Accidental gap, but moot — not deployed to production at all | No |
| No tracing module | sticky-relay | Accidental gap — a real, running production service with no tracing | No (see §6 — its request-response surface is minimal) |
| No tracing module | doc-converter | Accidental gap, newly confirmed this phase — a real, running production service | No (see §6) |
| No Prometheus scrape | email-worker | **Intentional** — no HTTP listener exists (Kafka consumer only); documented inline in `prometheus.yml` | No |
| No Prometheus scrape | doc-converter | **Intentional** — deliberate network isolation (`converter` network, not `taskboard`); documented inline in `prometheus.yml` | No |

### 4.7 Infrastructure and monitoring limitations

| Finding | Status | Blocks release? |
|---|---|---|
| cAdvisor cannot see any container's metrics (containerd-snapshotter incompatibility) | Root cause confirmed (Phase 5.5/5.7); fix identified and repo-side corrected (Phase 5.9); **not yet deployed** | No — pre-existing gap, not worsened by this project |
| Collector self-telemetry not scraped | Config fix implemented (Phase 5.9); not deployed | No |
| Tracing entirely inactive (Collector never receives spans) | Root cause confirmed (missing env var, Phase 5.2); fix is a one-line env addition at deploy time (Gate C) | No |

### 4.8 Known operational risks

| Risk | Status |
|---|---|
| `make prod-deploy` cannot deploy uncommitted code | Root-caused in Phase 5.9 (§10 below); resolution requires a human decision to commit a bundled change set, not a code or config fix |
| Deploying Phase 5.6/5.9 changes requires rebuilding 5+ services simultaneously | Documented in Phase 5.8's deployment matrix; no new risk found this phase |
| `DEPLOY_ALLOW_DIRTY=1` exists as an escape hatch but is explicitly documented as "never set in CI" | Not used anywhere in this project; correctly treated as a human-supervised exception only |

### 4.9 Deferred or intentionally accepted issues

| Issue | Why deferred |
|---|---|
| Kafka consumer lag on `auth-routing-site` (zero active members) | Confirmed benign and by design (single-site deployment; Phase 5.3). See §9 for the monitoring recommendation. **Phase 9 (2026-11-05):** re-confirmed (`SITE_ENDPOINT_MAP` unset everywhere; lag 17,436 and growing ~2.9k/day; group has 0 members) and acted on — `auth-routing-.*` is now excluded from `KafkaConsumerLagHigh` and `KafkaConsumerLagGrowing` (repository only, not yet loaded in production), because the alert would otherwise page every 4 h indefinitely. Remove the exclusion on a multi-site deployment. |
| GOMAXPROCS=2 anomaly | No measured impact; deferred pending a Go-runtime-level investigation that is out of scope for an application performance project |
| region-bridge, delivery-svc, billing-svc tracing/metrics | Not applicable — none of the three currently runs in production |

## 5. Remaining Performance Bottlenecks

Carried forward, unchanged by this phase (no new measurement was taken —
this phase is read-only review, not a new benchmarking pass):

1. **`/auth/me` periodic spike — still the single highest-priority open
   item.** See §4.3 and §7.
2. **sticky-relay CPU throttling — still unverified for impact.** See
   §4.3 and §9.
3. **GOMAXPROCS=2 anomaly — still unverified root cause, no impact.**
   See §4.2 and §9.

No new bottleneck was identified or invented in this phase.

## 6. Observability Coverage Matrix

| Service | HTTP instrumented? | Kafka producer spans? | Kafka consumer spans? | DB spans? | Context propagation? | Sampling | Graceful degradation (Collector down/unset)? | Sensitive-data exclusion? | Tracing material to its diagnosis? |
|---|---|---|---|---|---|---|---|---|---|
| auth-svc | Yes (`app/tracing.py`) | Yes | N/A (no consumer) | Not yet (no SQLAlchemy span wrapper found; HTTP+Kafka spans only) | Via OTel SDK context propagation (W3C), standard | Not configured beyond SDK default (not altered by this project) | Yes — gated on `OTEL_EXPORTER_OTLP_ENDPOINT` being set | Yes — crypto module never logs/traces plaintext or key material (confirmed in Phase 5.6's design) | **Yes** — this is the service whose own unresolved latency anomaly (§4.3) is exactly what tracing is needed to diagnose |
| messaging-svc | Yes | Yes | Yes | **Yes** — Phase 4's `dbtracing.go` pgx tracer, confirmed present | Yes | SDK default | Yes | Yes — no SQL args recorded, only the leading verb (Phase 4 design) | Yes — DB-query spans are exactly what would catch a slow-query regression |
| task-svc, integrations-svc, telemetry-svc, notification-svc, sticky-svc, ws-gateway, graph-gw | Yes (each has its own tracing module, confirmed present) | Where applicable | Where applicable | Not verified at the SQL-span level for each (out of scope for this phase; no evidence of a gap found) | Yes | SDK default | Yes | Not independently re-audited this phase; no issue surfaced in any prior phase | Yes — each is a real request-handling or consumer service where a slow dependency would otherwise be invisible |
| delivery-svc | Shares ws-gateway's tracing module | N/A | Yes | N/A | Yes | SDK default | Yes | N/A | Yes, once the `routed` profile is ever deployed |
| sticky-relay | **No** | N/A | N/A (consumer, but un-instrumented) | N/A (no DB) | N/A | N/A | N/A | N/A | **Marginal.** It is a single-replica background sweeper with one HTTP endpoint (`/healthz`) and no request-response surface to trace meaningfully — its own health signal is a liveness check, not a span. Its one open question (CPU throttling impact, §4.3) is a resource metric, not something tracing would illuminate. **Assessed: acceptable gap**, not a release blocker, but should get a tracing module eventually for consistency and to see its Kafka-consume-to-sticky-svc-call path. |
| billing-svc | **No** | N/A | N/A | N/A | N/A | N/A | N/A | N/A | Not applicable while it has no production container. If it is ever added to the production stack, tracing should be added before or alongside that, not after. |
| doc-converter | **No** | N/A | N/A | N/A | N/A | N/A | N/A | N/A | **Marginal-to-useful.** It does serve HTTP requests (confirmed in `docker-compose.prod.yml`) but is deliberately network-isolated and not Prometheus-scraped by design; adding tracing without also bridging it onto a scrape-reachable path would only partially help. **Assessed: acceptable gap for this release**, worth a dedicated follow-up decision (not this phase) on whether to extend the isolation boundary's exception to tracing specifically. |
| email-worker | Yes (confirmed tracing module present, §3) | N/A | Yes | Not verified | Yes | SDK default | Yes | Not independently re-audited | Yes — it is a pure background consumer; tracing is its only non-log observability signal |

**Remaining blind spots, explicitly identified rather than assumed away:**

1. sticky-relay, billing-svc, and doc-converter have no tracing at all —
   assessed above as individually acceptable, not release-blocking.
2. No service's DB layer other than messaging-svc's was checked for
   span-level coverage in this phase — absence of evidence is not evidence
   of absence; this is a gap in *this audit*, not necessarily in the
   services themselves, and should be explicitly checked (not assumed
   fine) before relying on tracing to diagnose a DB-side issue in any of
   the Python services.
3. Sampling configuration was not customized by this project anywhere —
   whatever the OTel SDK defaults to (typically always-on for a
   collector-fronted setup with no explicit sampler configured) is what
   will run once Gate C activates. This has not been load-tested; a
   sudden full-sample trace volume across 13 services could itself be a
   new resource cost worth watching immediately after Gate C activation.

## 7. `/auth/me` Investigation Readiness

Once Gate A (Phase 5.6 code) and Gate C (OTEL activation) are both live,
the following becomes newly visible and should be the first thing
checked against the next recurrence of the spike:

- **`db_pool_acquire_duration_seconds{service="auth-svc"}`** — directly
  tests the one hypothesis Phase 5.1/5.4 did not explicitly rule out:
  connection-pool contention during the spike window. If this histogram's
  p99 rises in step with the `/auth/me` p99 during a spike, pool
  contention is implicated; if it stays flat, it is not.
- **`db_pool_acquire_timeouts_total{service="auth-svc"}`** — a non-zero
  delta during a spike would be strong, independent evidence of pool
  exhaustion.
- **`dek_cache_hits_total` / `dek_cache_misses_total`** — Phase 5.4 already
  measured DEK/KMS cost directly and ruled it out, but having a live ratio
  during an actual spike (rather than a synthetic benchmark) is a cheap
  cross-check that costs nothing once deployed.
- **auth-svc's HTTP spans (Gate C)** — would show whether the extra
  latency is inside `/auth/me`'s own handler, in a specific downstream
  call it makes, or purely in network/queueing time outside the handler
  entirely — something no amount of in-process Python benchmarking
  (Phase 5.1/5.4's method) can distinguish.

**Still missing, not addressed by any phase to date:** nothing in the
request path currently times the handler's own wall-clock duration
broken down by sub-step (auth lookup vs. decrypt vs. response
serialization) independent of the DB-pool and crypto metrics. If the
spike turns out not to be pool- or crypto-related once the above is live,
the next investigation phase should consider adding a small number of
manual span attributes or timing points inside `user_dto()`/`GET
/auth/me`'s handler specifically — not proposed as an implementation here,
per this phase's "do not implement" constraint, but flagged as the likely
next step if the existing instrumentation doesn't localize it.

This phase did not reintroduce or suggest reintroducing the Phase 5.1
`asyncio.to_thread` batching approach.

## 8. Database and Crypto Verification

- **Phase 1 fix still present**: confirmed via the continued existence
  and content of `services/messaging-svc/internal/store/
  phase1_connection_release_db_test.go` and `phase1_1_call_transcript_
  connection_release_db_test.go` — both still exist as uncommitted,
  untouched files; no later phase modified or removed them.
- **No decrypt-inside-transaction loop has reappeared**: `app/service.py`'s
  `user_dto()` was re-read this phase (§4.4) — the decrypt calls happen
  after the row is fetched, outside any explicit nested transaction, matching
  the Phase 1-era fix's intent and the Phase 5.1-reverted state.
- **DEK rotation safety**: re-read `services/shared/crypto/crypto.py`'s
  Phase 5.6 diff — the instrumentation wraps the existing
  `_current_dek`/`_dek_for_version` logic in `try/finally` purely to time
  and count the call; it does not change the lock acquisition order, the
  cache-population logic, or the provisional-DEK mechanism. The existing
  `test_crypto.py` DEK-rotation tests were not modified by Phase 5.6 and
  remain in place alongside the new `test_crypto_metrics.py`.
- **Go/Python crypto metrics correctness**: re-confirmed this phase that
  both implementations record a hit/miss and a duration observation on
  every call path (`_current_dek`, `_dek_for_version` in Python;
  `currentDEK`, `dekForVersion` in Go), including the provisional-hit path
  in Python and the fail-closed error path in both — matching what Phase
  5.6's own test suite (`test_crypto_metrics.py`,
  `test_dek_cache_metrics.py`, `metrics_test.go`) asserts.
- **auth-svc DB-pool instrumentation correctness**: re-confirmed the
  `Pool._do_get` monkeypatch in `db_pool_metrics.py` wraps the original
  function in a closure that calls it unconditionally and observes
  duration/timeout in a `finally`/`except` — it cannot change which
  connection is returned or swallow an exception it didn't itself raise.
  Phase 5.6's own test (`test_db_pool_metrics.py`) includes a real
  pool-exhaustion check and a "no extra queries" check via a
  `before_cursor_execute` hook — both still present, unmodified.
- **No additional connection-pool starvation pattern found**: this phase
  did not re-run the Phase 1-era full-codebase sweep for the
  decrypt-inside-transaction anti-pattern; it relied on spot-checking the
  two services (auth-svc, messaging-svc) known to have had the issue,
  per the instruction not to repeat previously completed work without a
  specific reason. No new evidence suggests the pattern exists elsewhere.
- **No instrumentation-introduced regression found**: both the Go and
  Python metrics code paths were designed to add only a counter
  increment and a duration observation on the existing hot path, verified
  by inspection to add no new lock, no new DB round-trip, and no new
  I/O — consistent with Phase 5.6's own "no extra queries" test.
- **No cache-policy change was made or is recommended** — this phase
  found no new evidence that would justify changing DEK cache TTL,
  eviction, or the DB pool's sizing/timeout configuration.

## 9. Kafka and Messaging Assessment

- **auth-routing-site zero-member finding reconfirmed**: `app/main.py`'s
  `_routing_consumer_started = bool(settings.site_endpoint_map)` is still
  present and unchanged. Producers (the capacity reporter) still run
  unconditionally per Phase 5.3's finding.
- **Documentation**: not yet written up as a standing operational note
  anywhere outside the Phase 5.3 report itself — recommend this become a
  short dated note in the observability/runbook documentation (not
  performance docs) so a future on-call engineer does not mistake the
  permanent lag on this one consumer group for an incident. Not done in
  this phase (would be a documentation *change*, arguably in scope, but
  deferred to avoid conflating this audit phase with an editorial change
  not explicitly requested).
- **Monitoring exclusion recommendation**: if a lag-based alert rule
  exists that would fire on `auth-routing-site`'s permanent backlog, it
  should carry an explicit exclusion or a comment referencing Phase 5.3 —
  this phase did not find such a rule in `infra/observability/prometheus/
  rules/*.yml` (not exhaustively re-read line-by-line this phase; flagged
  as worth a dedicated check, not confirmed either way).
- **No alerting or configuration change was made** — consistent with this
  phase's "no production configuration changes" constraint and Phase
  5.3's own "no offset/config changes" constraint.
- **Messaging throughput, WebSocket resource consumption, replay payload
  sizes, Redis interactions**: no new measurement was taken this phase;
  no prior phase flagged any of these as a confirmed or probable
  bottleneck, and this phase found no new evidence to the contrary. Not
  re-benchmarked, per the instruction not to repeat completed work
  without a specific reason.
- **Database pool behavior**: see §8 — auth-svc's pool now has
  instrumentation ready to deploy; no other service's pool was flagged as
  a concern in any prior phase.
- **Consumer group health**: `kafka-exporter` is present and scraped
  (confirmed in `prometheus.yml`, unchanged); no new consumer-group issue
  was found beyond the already-understood `auth-routing-site` case.
- **sticky-relay's Prometheus gap is now closed**: Phase 3 explicitly
  recommended adding sticky-relay as a scrape target before any CPU
  decision could be made. `infra/observability/prometheus.yml` now
  contains a `sticky-relay` job (`static_configs: [{targets:
  ["sticky-relay:8010"]}]`) — confirmed present in this phase. This
  closes that specific recommendation at the configuration level; it
  still requires Gate B (Prometheus reload) to actually start collecting
  data, after which the Phase 3 CPU-throttling question can finally be
  answered with real history instead of a point-in-time cgroup read.

## 10. Infrastructure Assessment

| Finding | Resolved / Active / No longer relevant / Needs evidence / Needs change |
|---|---|
| GOMAXPROCS=2 anomaly | Active, root cause unverified, needs more evidence (Go-runtime-level); no change recommended |
| sticky-relay CPU throttling | Needs evidence — now obtainable once Gate B activates the newly-added scrape job (§9) |
| Resource allocations (CPU/memory limits across services) | No longer flagged as a concern by any phase since Phase 3; not re-audited this phase (no specific reason to) |
| cAdvisor containerd-snapshotter incompatibility | Version pin in the repository (Phase 5.9). **Phase 8 isolated test: the pin alone does not restore container names on this host** (see Gate D above); still active in production |
| Prometheus scrape coverage | Improved this project (sticky-relay added at some point before this phase, otel-collector-self added in Phase 5.9); still needs Gate B to take effect |
| Collector self-telemetry | Config fix implemented (Phase 5.9), needs Gate B |
| Tempo trace ingestion | Root cause understood (Phase 5.2), fix is Gate C (one env var) + the already-ready per-service tracing modules |
| Redis metrics | `redis-exporter` present and scraped; no gap identified in any phase | 
| Kafka producer metrics | `kafka-exporter` present; no gap identified beyond the understood `auth-routing-site` case |
| Histogram bucket quality | Not re-audited this phase; Phase 5.6's new histograms (`dek_cache_lookup_duration_seconds`, `db_pool_acquire_duration_seconds`) use bucket boundaries from 100µs to 10–30s, consistent with the latencies those two phases actually measured (sub-millisecond cache hits through multi-second pool contention) |

**cAdvisor pinned version/digest, verified unchanged (not modified) in
this phase**:

```
image: ghcr.io/google/cadvisor:v0.60.5@sha256:763aecf1c32c2be8a1a75f9abfc2fc461005c9dbbaa39cb356b354aac1296dbe
```

Confirmed present, byte-for-byte, in `docker-compose.prod.yml`. The
running `task-board-prod-cadvisor-1` container is confirmed still on
`gcr.io/cadvisor/cadvisor:v0.49.1` — unchanged, as expected, since Gate D
has not been executed.

## 11. Outstanding Implementation Work

No new code is required before the coordinated release. What remains is
entirely deployment and configuration activation of work already done:

| Item | Files/services | Change | Security implication | Performance implication | Tests required | Rollback | Deployment dependency | Mandatory or optional |
|---|---|---|---|---|---|---|---|---|
| Bundle and commit Phase 5.6 + 5.9 changes | All files listed in §4.5 | One git commit | None new — already reviewed in Phases 5.6/5.9 | None — instrumentation only | Already written (Phases 5.6); none new needed | Standard `make prod-deploy` rollback via `.deploy/last-good` | Must happen before any gate can execute | **Mandatory** for Gates A/B/D; Gate C also needs a live `.env.prod` edit, a separate action |
| Gate A: rebuild+recreate auth-svc, task-svc, messaging-svc, integrations-svc, telemetry-svc | Per Phase 5.8's matrix | Deploy only | None new | None expected — Phase 5.6 already benchmarked the instrumentation overhead as negligible | Already exist | Documented in Phase 5.8 | Needs the bundled commit above | Mandatory for the new metrics to appear |
| Gate B: Prometheus reload | `prometheus.yml` already updated | Reload only, no file change needed at deploy time | None | None — additive scrape job | `promtool` validation already done (Phase 5.7/5.9) | Revert file + reload again | Independent of Gate A | Mandatory for Collector self-telemetry visibility |
| Gate C: set `OTEL_EXPORTER_OTLP_ENDPOINT` in live `.env.prod` + recreate the 13 services in Phase 5.9 §4's table | `.env.prod` (live, not tracked) | One env var | None — no credential involved | Adds trace export overhead to 13 services simultaneously; not load-tested (§6, blind spot 3) | None new; graceful-degradation behavior already relied upon as the safety net | Unset the var + recreate | Independent of A/B | Mandatory for tracing to activate |
| Gate D: recreate cadvisor with the new pinned image | `docker-compose.prod.yml` already updated | Recreate only | None — mounts/permissions unchanged (Phase 5.9) | None expected | None applicable (third-party image) | Revert `image:` line + recreate | Independent of A/B/C | Mandatory for container-level metrics to return |
| Document the `auth-routing-site` zero-lag-is-expected behavior | Runbook/observability docs (not identified as existing) | New documentation | None | None | N/A | N/A | None | Optional, recommended |
| Add tracing to sticky-relay, doc-converter | Their respective source trees | New code | Must preserve each service's existing sensitive-data exclusion pattern | Negligible | New unit tests would be needed | N/A | None | Optional — assessed in §6 as acceptable gaps for this release |
| Investigate GOMAXPROCS=2 root cause further | N/A — Go runtime internals | Investigation only | None | None currently measured | N/A | N/A | None | Optional |
| Investigate sticky-relay CPU-throttling impact with real scrape history | N/A | Investigation only, once Gate B is live | None | None | N/A | N/A | Needs Gate B | Optional until data exists |
| `/auth/me` spike root-cause investigation round 3 | auth-svc | Investigation only, using the newly-deployed metrics | None | Unknown until diagnosed | N/A | N/A | Needs Gates A and C | High priority, but not a release blocker (pre-existing behavior) |

## 12. Mandatory Deployment Blockers

There is exactly **one** mandatory blocker, and it is procedural, not
technical:

- **No coordinated release can ship until a human decision is made to
  bundle Phase 5.6 + Phase 5.9's changes into one reviewed commit.**
  Every piece of code and configuration involved has already been
  written, tested (where applicable), and offline-validated. Nothing
  else in this audit identifies a missing implementation, a failing
  test, or a known-broken change that would block the release once that
  commit exists.

No security issue, no reliability issue, and no unresolved test failure
was found in this phase that blocks the release.

## 13. Optional Improvements

In priority order, none blocking:

1. `/auth/me` root-cause investigation round 3, once Gates A and C are
   live (§7).
2. sticky-relay CPU-throttling re-assessment with real history, once
   Gate B is live (§9).
3. Add tracing to sticky-relay and doc-converter (§6, §11).
4. Document the `auth-routing-site` zero-lag behavior in a runbook (§9).
5. Confirm (not assumed) whether any Prometheus alert rule needs an
   explicit exclusion for `auth-routing-site`'s permanent lag (§9).
6. GOMAXPROCS=2 root-cause investigation (§4.2).
7. Watch OTel sampling/trace volume immediately after Gate C activates,
   since it has never been load-tested with all 13 services tracing
   simultaneously (§6, blind spot 3).

## 14. Coordinated Release Dependency Map

```
                 ┌─────────────────────────────┐
                 │ One bundled, reviewed commit │
                 │ (Phase 5.6 + Phase 5.9 files)│
                 └───────────────┬─────────────┘
                                 │ push to origin/Prod-Sid
                                 ▼
                      make prod-deploy
            (derives IMAGE_TAG from new commit SHA;
             prev_tag = 6117c7b9, read from .deploy/last-good,
             preserved automatically until the new release
             passes health checks + smoke test)
                                 │
        ┌────────────┬──────────┼──────────────┬───────────────┐
        ▼            ▼          ▼               ▼               ▼
   Gate A         Gate B     Gate C          Gate D          (independent)
 rebuild+recreate  Prometheus  set OTEL env +   recreate       each gate's own
 auth/task/        reload      recreate 13      cadvisor       authorization,
 messaging/        (file       services         (image ref     per Phase 5.7's
 integrations/     already                      already        standing rule:
 telemetry-svc     updated)                      updated)       one gate's approval
                                                                 is not another's
```

Each gate remains independently authorizable, per the standing rule
established in Phase 5.7 and reaffirmed in every phase since: approving
one does not imply approving another. The bundled commit is a
precondition for all four, but the four gates themselves can be executed
in any order or independently once the commit lands and
`make prod-deploy` completes the base image rollout.

## 15. Rollback Readiness

- **Image-level rollback**: unchanged from Phase 5.9's analysis —
  `.deploy/last-good` currently records `6117c7b9`; the pipeline
  preserves it automatically until the new release's health checks and
  smoke test pass, and `make prod-rollback` / the pipeline's own
  automatic failure handler can restore it without any manual
  intervention.
- **Gate B rollback**: revert `prometheus.yml` to its pre-5.9 content and
  reload — no data loss, since the new job is purely additive.
- **Gate C rollback**: unset `OTEL_EXPORTER_OTLP_ENDPOINT` in `.env.prod`
  and recreate the 13 services — each falls back to its existing
  graceful-degradation no-op behavior, confirmed in every relevant
  tracing module.
- **Gate D rollback**: revert the `image:` line to
  `gcr.io/cadvisor/cadvisor:v0.49.1` and recreate — cAdvisor has no
  persistent state of its own in this deployment (no named volume), so
  this is a clean revert.
- **No rollback plan currently exists, or is needed, for Gate A's
  instrumentation itself** beyond the standard image rollback — the
  metrics code has no stored state and no migration; reverting the image
  removes it entirely.

## 16. Final Working-Tree and Stash Verification

`git status --short`, filtered for this phase, shows exactly one new file
(`docs/PERFORMANCE_PHASE_5_10_REPORT.md`) beyond the state left by Phase
5.9. No other file was modified, staged, or committed.

`git stash list` still shows `stash@{0}: recovered: WIP on Prod-Sid:
6117c7b9 (lost during concurrent stash pop)`, untouched.

No `git stash`, `git reset`, `git clean`, or destructive checkout was run.
`apps/mobile` was not touched. All concurrent-session changes
(`docs/SECURITY.md`, the ten `services/messaging-svc/internal/store/*.go`
files, `packages/shared/src/**`, `package.json`/`package-lock.json`)
remain present and untouched, as in every prior phase's final check.

No subagent was used in this phase.

---

## Appendix A — Facts carried over from the retired phase reports

Each bullet names the report it came from. Where §1–16 above already say the same thing, it is not repeated.

### Architecture facts (Baseline audit; the write-up is now `architecture/SERVICE_ARCHITECTURE.md`)
- 14 backend services: **5 Go** (`messaging-svc`, `notification-svc`, `region-bridge`, `sticky-relay`, `ws-gateway`),
  **8 Python** (the audit counted 7; `doc-converter` is Python by its Dockerfile — recounted 2026-11-05), **1 Node** (`graph-gw`). **No gRPC anywhere** — the `grpc`/`protobuf` entries in Go `go.mod` files are
  indirect, pulled in only by the OTLP trace exporter. Request path is REST/JSON; JSON (de)serialisation, not protobuf,
  is the serialisation cost.
- `messaging-svc` DB pools are deliberately small and a finite shared budget: **primary `MaxConns=10`, replica 5**;
  `notification-svc` 10. This is why holding a connection across CPU work hurts (below).

### Connection-pool starvation — closed (Baseline, Phase 1, 1.1)
- Pattern: per-row `Decrypt` while the result-set transaction is open. Fix: `PeekVersion` → `WarmVersions` (while the
  connection is open) → commit/close → `DecryptCached` for the whole batch with no connection held.
- Fixed and tested (`phase1_connection_release_db_test.go`, `phase1_1_call_transcript_connection_release_db_test.go`):
  `ChannelMessages`, `ChannelStarredMessages`, `getMailUncached` (+recipients/attachments), `ListMessages`,
  `ListThreadMessages`, `StarredMessages`, `ListUnresolvedDeadLetters`, `readTranscript`.
- **Deliberately left** (single-row, one AES-GCM op, bounded hold): `AppendCallChat`/`AppendCallNote`, `GetThread`,
  `GetAttachmentForDownload`, `attachmentForActivity`. Revisit only if pool pressure traces to one of them.
- Constraint when touching these again: several wrap their tx in `RetryOnSerializationFailure`; moving decrypt outside the
  closure changes what is retried on a serialisation failure — do it per call site, carefully.
- Known test-environment gap: `TestMigrate_UpgradeFromProductionSchema_0039_To_0042` needs `CREATE SCHEMA` on the scratch
  role; it fails on a role provisioned per the usual recipe. Environment, not code.

### Go runtime and CPU (Phases 2, 3)
- **No `automaxprocs` needed.** Go 1.26's built-in container-aware `GOMAXPROCS` is in effect for all five Go services; no
  disabling `GODEBUG`, no manual override anywhere. Adding the dependency would be unjustified.
- Anomaly (still open, no measured impact): `go_sched_gomaxprocs_threads` = 2 on a 1-CPU-limit container for
  messaging-svc, notification-svc, ws-gateway (10 h continuous, 3 services independently). Root cause unidentified — needs
  Go-runtime-level investigation. CPU is <2% of limit on all three.
- **sticky-relay** is CPU-throttled ~23–25% at its 0.25-CPU limit (reproduced across two phases, not GOMAXPROCS-related).
  No latency-impact evidence either way; it was not a Prometheus target at the time (a `sticky-relay` job exists in
  `prometheus.yml` now but needs Prometheus activation). Do not change the limit without trend data.
- Resource allocation (Phase 3, point-in-time, ~98 req/s, ~9 websockets — **a snapshot, not a load test**): no bottleneck
  anywhere; recommendation for every service is **no change**, except sticky-relay and sticky-svc replica 2 (one snapshot
  showed 33% vs 1% CPU; needs a trend) = "requires measurement"; Kafka at 62.6% of 1536M = "monitor"; billing-svc
  could not be assessed (no running container). Measurement gaps: no decryption-latency metric, no Kafka-lag pull.
- Monitoring gap found in Phase 3: cAdvisor exposed **zero Docker container metrics** (only host systemd cgroups). Phase 4's
  `DOCKER_ROOT_DIR` theory was **withdrawn** in Phase 5.5 (already in effect, did not fix it); a cAdvisor version bump is
  the remaining fix (Phase 5.9 pinned a new image; not deployed).

### Tracing (Phases 4, 5.2, 5.5)
- Tracing did not need building: all three Go HTTP/Kafka services, all seven Python services and `graph-gw` already init an
  OpenTelemetry `TracerProvider`, **gated on `OTEL_EXPORTER_OTLP_ENDPOINT` and a no-op when unset**, and propagate W3C
  `traceparent` over HTTP and Kafka headers (`internal/tracing` in Go, `services/shared/tracing/tracing.py` in Python).
  `docker-compose.prod.yml` runs an `otel-collector` and `tempo`; Grafana has the Tempo datasource.
- Phase 4 added the one missing piece: PostgreSQL query spans in `messaging-svc` (`dbtracing.go`, a `pgx.QueryTracer`
  recording only the leading SQL verb, never arguments).
- **Why Tempo had zero traces (Phase 5.2):** the live, git-ignored `.env.prod` has **no `OTEL_*` lines at all** (the tracked
  `.env.prod.example` has `OTEL_EXPORTER_OTLP_ENDPOINT=http://otel-collector:4317`), so every `TracerProvider` is the no-op
  default. A controlled non-production run proved collector→Tempo works end to end. Fix = one env var + recreate the 11–13
  services (Gate C below). Also: Prometheus scrapes the collector's `:8889`, not its self-telemetry port `:8888`.
- Still unimplemented: Redis spans in Go (`readcache.go`, ws-gateway Redis layer — a `redis.Hook`), **no sampling decision**
  (SDK default will apply the moment Gate C activates; unmeasured overhead across 13 services), frontend `traceparent`
  propagation (belongs in `ApiClient`/`WsClient`; CORS already permits it), tracing for sticky-relay/region-bridge/
  billing-svc/doc-converter.

### `/auth/me` latency — the main unresolved anomaly (Phases 5, 5.1, 5.4)
- Periodic p99 ~99 ms → ~470–500 ms, 20–40 min long, every 1.5–2.5 h, volume-uncorrelated. `/auth/me` is ~22k requests/h.
- Ruled out: decryption cost (µs per call), KMS/Vault (**prod runs `data_kek_provider = "dev"` — KMS/Vault is not active**),
  a DEK-cache thundering herd (possible in code, no evidence). The Phase 5.1 `asyncio.to_thread` batching "fix" regressed
  and was **reverted** (regression tests kept) — the lesson recorded there: do not optimise this path again without
  span-level data.
- Phase 5.6 built the missing instrumentation: `dek_cache_hits_total`, `dek_cache_misses_total`,
  `dek_cache_lookup_duration_seconds{outcome}` (Go and shared Python) and `db_pool_acquire_duration_seconds`,
  `db_pool_acquire_timeouts_total` (auth-svc via `services/shared/db_pool_metrics`). **A `dek_cache_entries` gauge was
  deliberately not added** (registration-safety problem inside the shared constructor — wire it from each service's own
  startup instead). The pool histogram wraps SQLAlchemy's private `Pool._do_get`: re-verify on every SQLAlchemy upgrade.

### Kafka lag on `routing.events.v1` (Phase 5.3)
- Consumer group `auth-routing-site-a` has **zero active members** and a lag that has grown ~2,880/day since 2026-10-30
  (flat 0 before). auth-svc's own `routing_consumer_skipped: no site_endpoints configured` — the consumer is deliberately
  not started on a single-site deployment, while `CapacityReporter` keeps producing. Benign for users (placement resolves
  from the local DB). Probably tied to the same 2026-10-30 `.env.prod` edit that dropped the OTEL variable.
- Open: **(P1)** alert on sustained consumer-group lag growth / zero members for a group that should have members — a
  4-day condition went unnoticed; **(P2)** an operator decision: declare single-site (document the lag as expected) or
  restore `SITE_ENDPOINTS` (consumer then drains the backlog from offset 51,836).

### Activation gates (Phases 5.7, 5.8, 5.9)
- Four independent gates, **none granted**: **A** deploy Phase 5.6 metrics (auth/task/messaging/integrations/telemetry),
  **B** reload Prometheus (adds `otel-collector-self` `:8888` job and the `sticky-relay` job), **C** set
  `OTEL_EXPORTER_OTLP_ENDPOINT` in the live `.env.prod` and recreate the services (watch collector/Tempo load live),
  **D** recreate cAdvisor with the pinned newer image (exact version not fully primary-source-confirmed — check its changelog).
- **Gate A conflict (5.8):** `make prod-deploy` requires a clean tree (or `DEPLOY_ALLOW_DIRTY=1`, "never in CI") and builds
  `IMAGE_TAG` from `git rev-parse --short HEAD`; the instrumentation existed only uncommitted. The only sanctioned path
  therefore needs the 5.6 + 5.9 changes committed as one reviewed commit — the single mandatory blocker in §12.

### Baseline audit findings F-01…F-06 — disposition (audit file retired 2026-11-05)
| ID | Original finding | Disposition |
|---|---|---|
| F-01 | `messaging-svc` decrypts per row while holding a pool connection (10 files) | **Fixed** at every list-style call site (Phases 1–1.1; see "Connection-pool starvation — closed" above) |
| F-02 | No `automaxprocs`, so `GOMAXPROCS` ignores the cgroup quota | **Refuted** — Go 1.26's built-in container awareness is in effect; the separate `GOMAXPROCS=2` anomaly is still open (§4.2) |
| F-03 | `messaging-svc` has the same CPU/memory limit (`1.00`, `384M`) as quiet services | **Open, unmeasured** — re-derive limits from observed `cadvisor` utilisation, not a guess |
| F-04 | No HTTP-path tracing | **Refuted** — tracing exists; it is gated on `OTEL_EXPORTER_OTLP_ENDPOINT`, unset in the live `.env.prod` (Gate C, §11) |
| F-05 | Small pgx pools (10/5) amplify any connection hold | By design; re-measure after the F-01 fixes before raising |
| F-06 | Polyglot backend: profile per runtime | **Open** — no pprof or py-spy infrastructure exists |

**Validation approach carried from the audit.** Use pgx pool `Stat()` gauges (`messaging_db_pool_max_conns`, acquired/idle/acquire-wait) as the direct signal for pool pressure; use container CPU-throttled-time from the deployed `cadvisor`/Prometheus for CPU questions; capture a fresh load baseline rather than assuming one (earlier load-test artefacts were deleted on purpose and must not be cited); drive end-to-end latency breakdowns from traces once tracing is switched on, not from the qualitative path descriptions. No numeric targets are set because no baseline exists to derive them from. A React Profiler pass on the channel/message list and an Electron per-build profile have **not** been done.

### Evidence carried from the retired detail reports (Phases 5.1, 5.4, 5.5, 5.9 — reduced to pointers 2026-11-05)

**`/auth/me` batching experiment (5.1) — do not repeat without span data.** Controlled, non-production benchmark (scratch Postgres, real `Cryptor`): isolated, warm cache, 200 calls — original three sequential `await decrypt()` **0.014 ms/call** vs `asyncio.to_thread` + `decrypt_batch_cached` **0.194 ms/call** (~14× slower); 50 concurrent calls on one event loop (the real one-worker shape) — p50/p95/p99 **0.011 / 0.055 / 0.065 ms** vs **6.902 / 11.452 / 11.923 ms**, and an unrelated coroutine sharing the loop completed 1 iteration instead of 21. `task-svc`'s `/tasks/inbox` batches up to ~300 fields, which does amortise the fixed thread-dispatch cost; `user_dto()` has 3. The production endpoint was never changed; the change was reverted and its regression tests (`test_user_dto_batch_decrypt.py`) were kept as a correctness net. **Edge case to handle if batching is ever retried:** when `update_display_name`/`update_avatar` in `update_me()`'s own transaction generates a brand-new org's first DEK (no `org_keys` row committed yet), `Cryptor._keep_until_commit` keeps it provisional — visible to `decrypt()`'s transaction-aware lookup but not to `decrypt_batch_cached`'s cache-only read — so a same-transaction `user_dto()` would raise `CryptoError: … is not warm`. The 5.1 candidates for the real cause that remain unexamined: a DEK-cache-expiry thundering herd (only if `DATA_KEK_PROVIDER` is not `dev`; prod reports `dev`), `roles_for_user()`'s separate query, and anything upstream of `user_dto()`.

**`/auth/me` observations (5.4).** The p99 is not continuously ~480 ms: it sits at baseline (~99 ms bucket ceiling) and jumps to a repeatable ~470–500 ms plateau for 20–40 minutes, 2–3 times in a 6-hour window. The sibling routes `/auth/directory` and `/auth/users`, which decrypt comparable or larger volumes, show **no** plateau in the same windows; the plateaus do not track `/auth/me` request rate or auth-svc CPU, and `db_pool_checked_out` showed no sustained exhaustion at 5-minute resolution. The Go and Python DEK caches are structurally equivalent (not language-specific). **Prometheus sees one auth-svc target (`auth-svc:8001`, a single DNS-resolved instance) although two replicas run**, so it is unknown whether the plateaus hit one replica, both, or alternate. Logs were not correlated with the plateau windows. *Zero-risk next step:* when p99 next crosses baseline, pull both replicas' logs for that window (GC markers, slow-query warnings, connection errors). Phase 5.6 closed the metrics gaps; tracing (Gate C) would give the span-level view.

**Activation procedures and checks (5.5, 5.9) — none executed.**
- *Gate B (Prometheus):* add the `otel-collector-self` job (`otel-collector:8888`; `:8889` stays) and reload Prometheus. Check `up{job="otel-collector-self"} == 1` and that `otelcol_receiver_accepted_spans` appears as a normal series. Rollback: remove the job, reload.
- *Gate C (tracing):* add `OTEL_EXPORTER_OTLP_ENDPOINT=http://otel-collector:4317` to the live `.env.prod` (endpoint and the `otel-collector` alias were verified in 5.5) and **recreate** the 13 services sharing `env_file: .env.prod` (a plain restart does not re-read it). Verify, in order: (1) `docker exec <container> printenv | grep OTEL` in every container; (2) `otelcol_receiver_accepted_spans` increments within minutes; (3) a real trace ID resolves in Tempo with the expected HTTP → middleware → DB span tree; (4) pull a trace from inside the next `/auth/me` plateau; (5) Kafka producer/consumer spans are correctly parented; (6) watch `otelcol_exporter_queue_size` and `otelcol_processor_dropped_spans` for the collector falling behind. Only after (1)–(6) call tracing operational. Rollback: remove the line, recreate; services fall back to the no-op tracer. `billing-svc` and `sticky-relay` have no tracing module.
- *Gate D (cAdvisor):* image pinned in `docker-compose.prod.yml` to `ghcr.io/google/cadvisor:v0.60.5@sha256:763aecf1c32c…` (digest resolved against ghcr.io's registry API in 5.9, not copied from a third party; the old `gcr.io` path lost tags). Reason: Docker's containerd snapshotter keeps layer data outside the classic graphdriver path, so older cAdvisor (`google/cadvisor#3643`) lost per-container filesystem metrics or collapsed them to host totals; the fix landed in `#3709` (merged 2025-12-02, first in v0.54.0) and v0.60.5 adds later security fixes. After recreating cAdvisor check, per container: non-zero increasing `container_cpu_usage_seconds_total` and `container_cpu_cfs_throttled_seconds_total`; `container_memory_working_set_bytes` tracking the container's own cgroup, not the host; `container_fs_usage_bytes` present and per-container; network rx/tx per container; a stop/restart reflected within one scrape; host root (`id="/"`) distinguishable from containers; exactly one series per container per metric. Rollback: revert the `image:` line to `v0.49.1`, recreate (no persistent state).
