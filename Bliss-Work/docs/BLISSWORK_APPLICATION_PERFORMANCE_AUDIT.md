# BlissWork Application Performance & Architecture Audit

Analysis-only audit. No application source, configuration, dependency, test, or
infrastructure files were modified in producing this report. This is the only
new file created.

Scope note on the brief's premise: the brief states "BlissWork uses Go for its
backend... and Protobuf/gRPC for service communication." This is only
partially true and is itself an architectural finding — see §B.

---

## A. Executive Summary

BlissWork is a **polyglot** microservice platform, not a uniform Go backend.
Of 14 backend services under `services/`, only 5 are Go
(`messaging-svc`, `notification-svc`, `region-bridge`, `sticky-relay`,
`ws-gateway`); 7 are Python (`auth-svc`, `billing-svc`, `email-worker`,
`integrations-svc`, `sticky-svc`, `task-svc`, `telemetry-svc`); 1 is Node
(`graph-gw`). There is **no gRPC service-to-service traffic** anywhere in the
repository — no `.proto` files, no `grpc.NewServer` call, no gRPC client
dial. The `google.golang.org/grpc` / `protobuf` dependencies present in Go
`go.mod` files are **indirect**, pulled in solely by the OpenTelemetry OTLP
gRPC trace exporter (`otlptracegrpc`). All inter-service and client-service
communication observed is plain HTTP/JSON over chi (Go) or
FastAPI/Flask-style routers (Python), plus Kafka for async eventing and a
bespoke WebSocket protocol for real-time push.

This matters: performance work aimed at "Protobuf/gRPC overhead" would be
investigating a mechanism that does not exist in this codebase. The actual
request path is REST/JSON, so JSON (de)serialization, not protobuf framing,
is the real serialization cost on every hot path.

**Most significant, evidence-backed concerns found:**

1. **Encryption-under-open-connection anti-pattern, only partially fixed**
   (Confirmed). `messaging-svc`'s own code comments (`internal/crypto/crypto.go`)
   document that per-row `Cryptor.Decrypt` calls made while iterating a result
   set hold a pooled Postgres connection open across AES-GCM CPU work, starving
   the deliberately small (`MaxConns=10`) primary pool under load. The fix — a
   batch "peek version → warm DEKs → decrypt with no connection held"
   (`PeekVersion`/`WarmVersions`/`DecryptCached`) — exists and is used in
   `conversations.go` and `hydrate.go`, but **at least 10 other call sites**
   (`mail_read.go`, `channels_read.go`, `message_stars.go`, `call_transcript.go`,
   `threads.go`, `attachments.go`, `forward_link.go`,
   `consumer_dead_letters.go`, `mail_attachment_download.go`, `mail_draft.go`)
   still call the connection-holding `Decrypt` inside per-row loops over full
   result sets.
2. **Go containers have no cgroup-aware GOMAXPROCS** (Confirmed). None of the
   Go services' `go.mod` files import `uber-go/automaxprocs` or set
   `GOMAXPROCS` explicitly, yet `docker-compose.prod.yml` caps every Go
   service's container at `cpus: "1.00"`–`"2.00"` on what is presumably a
   larger host. Go's default `GOMAXPROCS` is the host's logical CPU count, not
   the cgroup quota, so the runtime over-schedules OS threads relative to the
   CPU time it is actually given — this manifests as scheduling latency and
   CPU-throttling, not crashes, so it is easy to miss without profiling.
3. **The busiest service has no CPU headroom over idle services** (Confirmed
   from config; impact suspected). `messaging-svc`'s own code comment calls it
   "the busiest service in the platform," yet its `docker-compose.prod.yml`
   limit (`cpus: "1.00", memory: 384M`) is identical to much lower-traffic
   services like `notification-svc`, `billing-svc`, `integrations-svc`,
   `telemetry-svc`, `sticky-svc`. Combined with Finding 2, this is a plausible
   root cause of perceived slowness concentrated on messaging/chat/call
   endpoints specifically, rather than the platform uniformly.
4. **No tracing on the synchronous HTTP request path** (Confirmed). chi
   middleware stacks in `messaging-svc`/`notification-svc`
   (`RequestID`, `SecurityHeaders`, `recoverer`, `Metrics`, CORS) do not
   include an OpenTelemetry HTTP span middleware. `otel.Tracer`/`StartSpan`
   usage exists only in Kafka consumer/outbox code. This means there is
   currently no way to see where time is actually spent inside an HTTP
   request (DB vs crypto vs serialization vs downstream call) without adding
   instrumentation first — a profiling-readiness gap, not a bug.
5. **Primary DB pool is deliberately small and explicitly documented as a
   finite shared budget** (Confirmed, by design — not itself a defect, but a
   capacity-planning risk). `messaging-svc` MaxConns=10, replica MaxConns=5;
   `notification-svc` MaxConns=10. The code comments show this was a conscious
   platform-wide connection-budget decision (see `auth-svc/app/db.py` per the
   comment), which makes Finding 1 (connections held open during CPU work)
   proportionally more damaging than it would be with generous pool sizing.

**Areas requiring immediate investigation (profiling, not more code reading):**
CPU-throttling behavior of Go containers under real load (confirm/refute
Finding 2 with `cadvisor`/cgroup throttling metrics, already deployed per
compose); Postgres pool wait-time metrics during chat/mail/call read spikes
(to confirm Finding 1's real-world impact); and a first HTTP-path trace to
establish where request time actually goes before assuming DB, crypto, or
network is the bottleneck.

---

## B. Architecture Assessment

### B.1 Service inventory (verified against `services/*/go.mod`, `requirements*.txt`/`pyproject.toml`/`pytest.ini`, `package.json`)

| Service | Language | Role |
|---|---|---|
| `auth-svc` | Python | Auth, JWKS issuance, directory, connection-budget source of truth |
| `billing-svc` | Python | Billing |
| `doc-converter` | unclassified (sandboxed office-preview converter) | Document preview rendering |
| `email-worker` | Python | Outbound mail delivery worker |
| `graph-gw` | Node | Gateway (per memory: health/metrics routing) |
| `integrations-svc` | Python | Third-party integrations |
| `messaging-svc` | Go | Chat, mail, calls, channels — "busiest service in the platform" per its own code comments |
| `notification-svc` | Go | Notification bell/feed |
| `region-bridge` | Go | Cross-region bridging |
| `sticky-relay` | Go | Sticky/pin relay |
| `sticky-svc` | Python | Sticky/pin state owner |
| `task-svc` | Python | Tasks, projects |
| `telemetry-svc` | Python | Desktop/outside-activity telemetry |
| `ws-gateway` | Go | WebSocket fan-out gateway |

Frontend/clients: `apps/web` (React/Vite), `apps/desktop` (Electron), `apps/mobile`
(React Native), shared route/feature logic in `packages/app`.

### B.2 Communication architecture (verified, not assumed)

- **HTTP/JSON REST**, not gRPC, is the only inter-service and client-service
  transport found. Router libraries: chi (`go-chi/chi/v5`) in the two Go API
  services that expose HTTP (`messaging-svc`, `notification-svc`); Python
  services use their own framework routers (not individually re-verified here
  beyond confirming no chi/grpc dependency).
- **No `.proto` files belong to this application** — the only `.proto` files
  in the entire tree are vendored inside a Python virtualenv
  (`services/auth-svc/.venv/.../google/...`), which are third-party Google
  API definitions pulled in as a transitive dependency of some Python
  package, not BlissWork service contracts.
- **No `grpc.NewServer`** call exists anywhere in the Go codebase — confirmed
  by repo-wide grep. The `grpc`/`protobuf` Go dependencies are indirect,
  originating from `go.opentelemetry.io/otel/exporters/otlp/otlptrace/otlptracegrpc`
  (trace export to the OTel collector), not application RPC.
- **Kafka** is used for async eventing (outbox pattern observed in
  `messaging-svc/internal/kafka/outbox.go`, `notification-svc/internal/outbox`).
- **WebSocket** (`ws-gateway`) is a dedicated real-time push service with its
  own hub/fanout/presence/outbox subsystem (`internal/hub`, `internal/push`,
  `internal/presence`, `internal/store/outbox.go`), independent of the HTTP
  request path.
- **JWT verification** is JWKS-based with a client-side cache
  (`shared-jwtauth`, "~5 min refresh" per its own doc comment, re-exported
  identically by both `messaging-svc` and `notification-svc`), so
  authentication does **not** cost a network round trip per request — this is
  a correctly-implemented pattern, not a bottleneck.

### B.3 Request lifecycle (messaging-svc, representative)

`chi.NewRouter()` → `RequestID` → `SecurityHeaders` → panic `recoverer` →
Prometheus `Metrics` → CORS → (public routes: healthz/readyz/webhooks) →
`/api/v1` group: `PerIPMiddleware` (rate limit) → `verifier.Middleware` (JWT,
cache-backed) → `PerUserMiddleware` (rate limit) → handler → `store.Store`
(pgx pool, `MaxConns=10`) → optional `crypto.Cryptor` (AES-GCM per encrypted
column) → response.

The route table (`internal/api/api.go`) is flat (one `/api/v1` group with
sub-groups for body-size limiting), not deeply nested — chi route-matching
depth itself is not a contributor to latency here. The file's own top comment
calls out that route **registration order** matters (literal segments must
precede param segments to avoid chi shadowing them), which is a correctness
concern already being actively managed, not an unaddressed risk.

---

## C. Findings Register

| ID | Severity | Category | Location | Evidence | Problem | Impact | Confidence | Recommendation | Validation |
|---|---|---|---|---|---|---|---|---|---|
| F-01 | High | Backend/DB | `services/messaging-svc/internal/store/{mail_read.go,channels_read.go,message_stars.go,call_transcript.go,threads.go,attachments.go,forward_link.go,consumer_dead_letters.go,mail_attachment_download.go,mail_draft.go}` | Each file calls `s.crypto.Decrypt(ctx, tx, orgID, ...)` inside a `for _, r := range rows` loop, passing the live `tx`/pool connection; `crypto.go`'s own doc comment explicitly names this exact pattern as starving the pool "well before Go's own CPU is the limit," and shows the already-built fix (`PeekVersion`/`WarmVersions`/`DecryptCached`) is used in only `conversations.go` and `hydrate.go` | Per-row AES-GCM decrypt work is executed while holding a connection from the deliberately small (`MaxConns=10`) primary pool, so a page that renders N encrypted fields holds a connection for the duration of N decrypt operations instead of releasing it after the single `SELECT` | Under concurrent chat/mail/channel-read load, connection pool exhaustion → queued requests → tail-latency spikes on reads that have nothing to do with the query itself | Confirmed (code-level; the authors' own comments identify the mechanism) | Apply the same `PeekVersion → WarmVersions(while tx open) → DecryptCached(after tx closes/commits)` split already used in `conversations.go`/`hydrate.go` to the remaining call sites | Add a benchmark/load test that holds the pool near `MaxConns` concurrent reads of mail/channel history and measure p99 before/after; pool-wait-time metric (pgx pool already exposes `Stat()`, see `messaging_db_pool_max_conns` gauge in `cmd/server/main.go`) should flatten |
| F-02 | High | Backend/Infra | `services/messaging-svc/go.mod`, `services/notification-svc/go.mod`, `services/ws-gateway/go.mod`, `region-bridge/go.mod`, `sticky-relay/go.mod`; `docker-compose.prod.yml` (`cpus` limits on same services) | No service imports `uber-go/automaxprocs`; no `GOMAXPROCS` env var set in compose for these services; compose nonetheless hard-caps their containers at 1–2 CPUs | Go's runtime defaults `GOMAXPROCS` to the host's logical CPU count at process start, not the container's cgroup CPU quota. On a host with more cores than the container's limit, the Go scheduler runs more OS threads than the cgroup allows CPU time for, which under load causes CPU throttling and increased scheduling latency rather than a clean slowdown | Variable, load-dependent latency spikes under concurrency that won't reproduce on a lightly-loaded host and are easy to misattribute to "the database" or "the network" | Confirmed as a configuration gap; magnitude of impact is suspected pending profiling on the actual prod host core count | Add `go.uber.org/automaxprocs` (one-line `import _ "go.uber.org/automaxprocs"` in each `cmd/*/main.go`) to each Go service so `GOMAXPROCS` tracks the cgroup quota | Compare `runtime.GOMAXPROCS(0)` logged at startup before/after; watch container CPU-throttled-time (`cadvisor`, already deployed) before/after under the same load |
| F-03 | Medium | Backend/Infra | `docker-compose.prod.yml` — `messaging-svc` limit (`cpus: "1.00", memory: 384M`) vs its own code's claim of being "the busiest service in the platform" (`store.go` comment) | messaging-svc's CPU/memory allocation is identical to or smaller than several lower-traffic services (notification-svc, billing-svc, integrations-svc, telemetry-svc, sticky-svc all also get `cpus: "1.00"`) | The service doing the most concurrent work (chat + mail + calls + channels) has no more headroom than services handling a fraction of the traffic | Chat/mail/call endpoints specifically are the most likely to show saturation first, which matches a common complaint pattern of "the app feels slow" being chat-centric rather than uniform | Confirmed from config; real-world saturation is suspected pending CPU-utilization metrics per-container (already collected via `cadvisor`+Prometheus per compose) | Re-derive per-service CPU/memory limits from actual observed utilization (Prometheus/cadvisor data already being collected) rather than a uniform default; prioritize messaging-svc and ws-gateway | Compare container CPU utilization % and throttled-time for messaging-svc vs. its allocated limit over a real traffic window before resizing |
| F-04 | Medium | Backend/Observability | `services/messaging-svc/internal/api/api.go` middleware stack (`RequestID`, `SecurityHeaders`, `recoverer`, `Metrics`, CORS); `otel.Tracer`/`StartSpan` usage found only in `internal/kafka/consumer.go`, `internal/kafka/outbox.go` | The synchronous HTTP request path carries no distributed-tracing spans; only the async Kafka consumer/outbox path is instrumented | Cannot currently see, per request, how much time is spent in DB vs. crypto vs. downstream calls vs. serialization — any performance claim about the HTTP path is necessarily qualitative until this exists | This is a readiness gap, not a runtime defect | Confirmed (absence verified by code search) | Add `otelhttp` (or chi's own otel middleware) to the `/api/v1` chain, scoped to avoid span explosion on high-cardinality routes (route pattern, not raw path, as the span name) | Verify spans appear in the already-deployed Tempo/Grafana stack (`docker-compose.prod.yml` has `tempo`+`grafana` services) for a sampled percentage of real traffic |
| F-05 | Low | Backend/DB | `services/messaging-svc/internal/store/store.go` (`MaxConns=10`, replica `MaxConns=5`); `services/notification-svc/internal/db/db.go` (`MaxConns=10`) | Pool sizes are small and explicitly documented as a deliberate, platform-wide shared Postgres connection budget (comment references `auth-svc/app/db.py` for "the platform-wide arithmetic") | Not a defect by itself, but it means any code that holds connections longer than necessary (F-01) has an outsized effect, and horizontal scaling of messaging-svc replicas directly competes for the same fixed budget | Amplifies F-01's severity; constrains horizontal scaling headroom | Confirmed as designed; whether the current ceiling is still correct for current traffic is suspected, not evidenced here | Once F-01 is fixed, re-measure whether `MaxConns=10` is still the binding constraint before raising it (raising it without fixing F-01 would just relocate the same problem) | Pool-wait-time / connections-in-use metrics (gauge already exported) before and after any resizing |
| F-06 | Low | Architecture | Repo-wide (`services/*/go.mod`, `requirements*.txt`/`pytest.ini`/`pyproject.toml`, `package.json`) | 14 backend services: 5 Go, 7 Python, 1 Node/unclassified; brief's premise of a uniform Go/gRPC backend does not match the implementation | Performance characteristics (GC behavior, concurrency model, connection pooling idioms) differ per language; a single "Go performance" lens misses that most services — including `task-svc`, which owns tasks/projects — are Python (GIL-bound request handling, different connection-pool idioms) | A platform-wide "feels slow" complaint could originate disproportionately from the Python services' request-handling model, which was out of scope for a Go-only lens | Confirmed | Any follow-up profiling effort must be split by language/runtime — Go pprof/goroutine profiling for the 5 Go services, Python-appropriate profiling (py-spy, cProfile, asyncio event-loop-blocking detection) for the 7 Python services | N/A (architectural framing, not a fix) |

No findings are reported for Phases 4 (Protobuf/gRPC) beyond B.2, because that
communication layer does not exist in this codebase to audit — see B.2.
No findings are reported with fabricated benchmark numbers; every "Impact" or
"Confidence" above is qualified as Confirmed / plausible-pending-profiling,
per the brief's instruction not to invent performance figures.

---

## D. Critical Request Paths

### D.1 Reading a channel's message history (`GET /api/v1/channels/{id}/messages` analog — verified via `channels_read.go`)

1. chi router → rate-limit middlewares → JWT verify (cache hit, no network) → handler.
2. One `SELECT` against Postgres for the message rows (1 DB round trip).
3. **Per row**, if the message has an encrypted body: `crypto.Decrypt` — potentially a DEK cache miss triggers an *additional* DB round trip per distinct key version encountered while still holding the row-loop's connection (F-01). On a DEK cache hit this is pure CPU (AES-GCM) but still executed while the connection from step 2 is held.
4. JSON-encode the result, write response.

Verified redundant-operation risk: step 3 can turn "1 query" into "1 query +
0..K extra round trips" (K = distinct unseen key versions in the page) all
on the connection acquired in step 2, which is exactly F-01.

### D.2 Sending a chat message (`POST /api/v1/conversations/messages`, per route table)

1. chi → `MaxBytes` body-size middleware → rate limits → JWT verify → handler.
2. Encrypt body (`Cryptor.Encrypt`, CPU-bound, no DB round trip on the write path per `crypto.go`'s `Seal`/header logic).
3. Insert row(s) (conversation/message tables) — DB round trip(s), likely within a transaction given the outbox pattern used elsewhere in the service.
4. Outbox write for Kafka delivery (async fan-out to `ws-gateway` for live push) — this is the documented outbox pattern (`internal/kafka/outbox.go`), decoupling the synchronous response from WebSocket delivery, which is the *correct* pattern, not a bottleneck.
5. Response returned to sender before WebSocket fan-out to other recipients completes — confirmed desirable decoupling, not a defect.

No redundant internal service-to-service HTTP calls were found on this path;
delivery to other users goes through Kafka → `ws-gateway`, not a synchronous
chain of HTTP calls.

### D.3 WebSocket connection lifecycle (`ws-gateway`)

Hub-based design (`internal/hub/hub.go`) with a separate outbox/park/retry
subsystem (`internal/fanout`, `internal/push`) and presence broadcasting
batched through a `Broadcaster` (`internal/presence/presence.go`) rather than
one event per transition. This is consistent with memory of prior WebSocket
audits already performed on this service (see existing
`docs/WEBSOCKET_ENTERPRISE_AUDIT.md` and phase remediation docs) — this audit
did not find grounds to add new WebSocket-specific findings beyond what those
documents already cover, and did not duplicate that prior work in depth given
the time budget for this cross-cutting audit; a reader following up on
WebSocket performance specifically should start from those existing documents
rather than this one.

---

## E. Root Cause Analysis (ranked)

1. **F-01 (connection-holding decrypt loops) is the most likely concrete
   contributor to perceived chat/mail/call slowness**, specifically because
   the codebase's own authors already diagnosed and partially fixed this
   exact mechanism elsewhere — the remaining unfixed call sites are not a
   hypothesis, they are the known-bad pattern left in place in 10 files.
2. **F-02 (missing automaxprocs) is the most likely contributor to
   inconsistent, load-dependent slowness across all five Go services**,
   because it would not show up as a correctness bug, only as elevated
   scheduling latency precisely when the system is under the concurrent load
   that triggers user complaints of "slow," and it is invisible without
   explicitly checking for cgroup-aware `GOMAXPROCS`.
3. **F-03 (resource allocation not matched to load) would compound both of
   the above** on messaging-svc specifically, since it is both the busiest
   service and has no CPU allocation advantage over idle services.
4. **F-06 (polyglot architecture) reframes the whole investigation**: because
   7 of 14 services are Python, not Go, any instinct to blame "Go backend
   performance" uniformly is likely to look in the wrong 50% of the
   codebase for at least some share of the reported slowness. Task/project
   operations (task-svc) and auth (auth-svc) are Python and were not
   profiled here beyond language identification.
5. **F-04 (no HTTP-path tracing)** is ranked last as a root cause but first
   as a prerequisite: without it, further ranking here is necessarily based
   on code inspection, not measurement, and the brief explicitly asks this
   distinction be preserved rather than blurred.

---

## F. Remediation Roadmap

### P0 — Critical

- **Fix F-01**: migrate the remaining per-row `Decrypt` call sites in
  `messaging-svc/internal/store/` to the `PeekVersion`/`WarmVersions`/
  `DecryptCached` pattern already proven in `conversations.go`/`hydrate.go`.
  - Affected: `mail_read.go`, `channels_read.go`, `message_stars.go`,
    `call_transcript.go`, `threads.go`, `attachments.go`, `forward_link.go`,
    `consumer_dead_letters.go`, `mail_attachment_download.go`, `mail_draft.go`.
  - Benefit: directly reduces Postgres connection hold time on the service's
    busiest read paths.
  - Complexity: Low-Medium — the pattern is already written and proven
    elsewhere in the same package; this is mechanical application, not new
    design.
  - Risk: Low if each call site's tests are re-run (the brief disallows
    actually making this change now; flagging for the implementation phase).
  - Dependencies: None.
  - Validation: pool-wait-time metric under concurrent load, before/after.

### P1 — High-impact

- **Fix F-02**: add `go.uber.org/automaxprocs` to all 5 Go services.
  - Benefit: Go runtime scheduling matches actual allotted CPU, reducing
    throttling-induced tail latency.
  - Complexity: Trivial (one import line per `cmd/*/main.go`).
  - Risk: Very low; this is a widely-used, narrowly-scoped library.
  - Dependencies: None.
  - Validation: log `runtime.GOMAXPROCS(0)` at startup; compare container
    CPU-throttled-time metric before/after under load.
- **Add HTTP-path tracing (F-04)**: `otelhttp` middleware on the chi
  `/api/v1` group in `messaging-svc`/`notification-svc`.
  - Benefit: converts every subsequent "is X slow" question from a code-read
    exercise into a 5-minute trace lookup.
  - Complexity: Low; Tempo/Grafana are already deployed per compose.
  - Risk: Low — watch span cardinality (use route pattern, not raw path).
  - Dependencies: Already-deployed OTel collector/Tempo.
  - Validation: confirm sampled spans appear in Grafana/Tempo for real
    traffic.

### P2 — Medium-impact

- **Re-derive per-service compose resource limits (F-03)** from observed
  `cadvisor` CPU utilization rather than the current uniform defaults,
  prioritizing `messaging-svc` and `ws-gateway`.
  - Benefit: headroom proportional to actual load.
  - Complexity: Low (compose config change); Medium in that it needs a real
    observation window first, not a guess.
  - Risk: Low; purely a resource-limit adjustment.
  - Dependencies: F-02 should land first so CPU utilization numbers aren't
    muddied by GOMAXPROCS-induced throttling artifacts.
  - Validation: before/after container CPU utilization and p99 latency on
    messaging-svc's busiest endpoints.

### P3 — Long-term architectural

- **Split profiling effort by runtime (F-06)**: stand up Go pprof endpoints
  (guarded, internal-only) for the 5 Go services and Python-appropriate
  profiling (py-spy / async event-loop-blocking detection) for the 7 Python
  services, especially `task-svc` and `auth-svc`, which were out of scope for
  code-level inspection in this pass.
  - Benefit: closes the single biggest blind spot this audit has — most of
    the backend is Python and was not inspected at the same depth as the Go
    services.
  - Complexity: Medium — needs new, carefully network-restricted endpoints.
  - Risk: Medium if pprof endpoints are accidentally internet-exposed;
    must be bound to internal-only listeners/mTLS, consistent with how
    `/readyz`/`/healthz` are already scoped.
  - Dependencies: None blocking; independent of P0-P2.
  - Validation: a captured CPU profile from each service under realistic
    load, reviewed before drawing further conclusions.

---

## G. Performance Testing Strategy

- **API latency / throughput**: load-test messaging-svc's read endpoints
  specifically (channel history, mail list, call history) at concurrency near
  the primary pool's `MaxConns=10` to directly exercise F-01; compare p50/p99
  before and after the P0 fix. No current baseline exists in-repo (per
  memory, prior loadtest artifacts were deleted 2026-09-10) — a fresh
  baseline must be captured, not assumed.
- **Concurrent users**: ramp WebSocket connections against `ws-gateway` to
  validate hub/fanout behavior under load; existing `docs/WEBSOCKET_*` audit
  documents already define much of this strategy — reuse rather than
  duplicate it.
- **Database performance**: track pgx pool `Stat()` gauges (already exported,
  e.g. `messaging_db_pool_max_conns`) for in-use/idle connection counts and
  acquire-wait time during the above load tests — this is the direct signal
  for F-01/F-05.
- **CPU utilization**: track container CPU-throttled-time via the already-
  deployed `cadvisor` + Prometheus stack specifically around the F-02 fix;
  this metric is the only way to actually confirm or refute Finding 2's real-
  world impact rather than leaving it as a plausible-but-unverified claim.
- **Memory consumption**: watch per-container memory against the limits in
  §F-03's table for all Go services during load, since several are capped at
  only 384M.
- **Frontend rendering**: no evidence of unvirtualized large lists or
  pathological re-render loops was found in the `packages/app` polling
  survey done for this audit (polling intervals found are all ≥15s, which is
  not itself excessive), but this audit did not do a deep React
  render-profiling pass — recommend a React DevTools Profiler session on the
  channel/message list views specifically if frontend sluggishness is
  reported independently of backend latency.
- **Desktop performance**: not profiled in this pass; Electron main/renderer
  process overhead should be measured with Chromium's own performance tools
  per-build, consistent with existing project practice (per memory, real
  desktop E2E already has a working Xvfb-based harness that could host this).
- **End-to-end workflows**: once F-04 (tracing) lands, use that
  instrumentation to drive end-to-end latency breakdowns for the two
  request paths documented in §D, rather than treating this document's
  qualitative path descriptions as a substitute for measurement.
- Numeric targets are intentionally omitted — no current baseline exists to
  derive them from, and the brief explicitly prohibits fabricating one.

---

## Appendix: Confirmed vs. Suspected Summary

**Confirmed (code-level, cited)**: F-01, F-02 (config gap), F-03 (config),
F-04, F-05 (design, documented in-code), F-06.

**Suspected / requires runtime profiling**: the actual latency magnitude of
F-01 and F-02 under production load; whether task-svc/auth-svc (Python) carry
independent bottlenecks of their own, since this audit's code-reading depth
on the Python services was intentionally lighter than on the Go services
given the brief's own effort-prioritization toward Phases 2-7/10.

**Explicitly not found despite looking**: any gRPC/Protobuf service-to-service
traffic (the premise in the brief's title); any pprof/benchmark
infrastructure already in the repo; any HTTP-path distributed tracing.
