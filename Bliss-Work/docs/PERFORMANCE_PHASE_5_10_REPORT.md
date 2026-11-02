# Phase 5.10 — BlissWork Consolidated Performance Gap Audit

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
| Baseline | Initial application performance audit | Complete | `PERFORMANCE_REMEDIATION_BASELINE.md`, `BLISSWORK_APPLICATION_PERFORMANCE_AUDIT.md` |
| 1 | Decrypt-inside-transaction / connection-release fixes | Complete, code present and tested (verified this phase, §8) | `PERFORMANCE_PHASE_1_REPORT.md` + `services/messaging-svc/internal/store/phase1_connection_release_db_test.go` |
| 1.1 | Call-transcript connection-release fix | Complete, test present | `services/messaging-svc/internal/store/phase1_1_call_transcript_connection_release_db_test.go` |
| 2 | Container-aware GOMAXPROCS verification, resource audit | Complete; flagged the GOMAXPROCS=2 anomaly for Phase 3 | `PERFORMANCE_PHASE_2_REPORT.md` |
| 3 | GOMAXPROCS anomaly deep-dive, sticky-relay CPU throttling, resource/service inventory | Complete; anomaly confirmed real but root cause unresolved (carried forward, §5/§9) | `PERFORMANCE_PHASE_3_REPORT.md` |
| 4 | Distributed tracing instrumentation review + Go pgx tracer fix | Complete, code present (`dbtracing.go`, verified this phase) | `PERFORMANCE_PHASE_4_REPORT.md` |
| 5 | App-wide benchmarking | Complete | `PERFORMANCE_PHASE_5_REPORT.md` |
| 5.1 | `/auth/me` optimization attempt | **Implemented, benchmarked, reverted** — the `asyncio.to_thread` batching regressed performance; original code restored, regression tests kept | `PERFORMANCE_PHASE_5_1_REPORT.md` |
| 5.2 | Tempo trace-ingestion diagnosis | Complete — root cause is a single missing env var, not a broken pipeline | `PERFORMANCE_PHASE_5_2_REPORT.md` |
| 5.3 | Kafka partition-lag root cause | Complete — confirmed benign, by design (no active consumer group members in single-site mode) | `PERFORMANCE_PHASE_5_3_REPORT.md` |
| 5.4 | DEK cache / KMS / encryption latency investigation | Complete — ruled out as the `/auth/me` spike cause | `PERFORMANCE_PHASE_5_4_REPORT.md` |
| 5.5 | Observability gap-closure planning | Complete (planning only) | `PERFORMANCE_PHASE_5_5_REPORT.md` |
| 5.6 | DEK-cache / DB-pool metrics implementation | **Implemented and unit/integration-tested; not deployed** | `PERFORMANCE_PHASE_5_6_REPORT.md` |
| 5.7 | Production observability activation readiness planning | Complete (planning only; 4 gates defined, none granted) | `PERFORMANCE_PHASE_5_7_REPORT.md` |
| 5.8 | Gate A execution attempt | **Not executed** — stopped on the deploy-pipeline conflict, by user choice | `PERFORMANCE_PHASE_5_8_REPORT.md` |
| 5.9 | Observability configuration implementation | **Implemented (Prometheus job, cAdvisor image ref) and OTEL template re-verified; not deployed** | `PERFORMANCE_PHASE_5_9_REPORT.md` |
| 5.10 | This audit | Complete (this report) | `PERFORMANCE_PHASE_5_10_REPORT.md` |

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

- **region-bridge does not exist in `docker-compose.prod.yml` at all.**
  It is only defined in `docker-compose.yml` (dev) and
  `docker-compose.crossregion.yml` (a separate, not-currently-deployed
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
  `docker-compose.billing-staging.yml`'s isolated network).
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
| Kafka consumer lag on `auth-routing-site` (zero active members) | Confirmed benign and by design (single-site deployment; Phase 5.3). See §9 for the monitoring recommendation. |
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
| cAdvisor containerd-snapshotter incompatibility | **Resolved at the repository-configuration level** (Phase 5.9); **still active in production** until Gate D deploys it |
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
