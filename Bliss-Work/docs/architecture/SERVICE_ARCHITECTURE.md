# Service architecture and the GraphQL gateway

**Purpose.** How BlissWork's backend services are put together: what they are written in, how they talk to each other and to clients, what a representative request does, and the optional GraphQL read-composition gateway (`graph-gw`).
**Scope.** Service-level structure and request paths. Not covered here: sessions and tokens (`AUTHENTICATION_AND_SESSION_MANAGEMENT.md`), the WebSocket gateway (`WEBSOCKET_ARCHITECTURE.md`), Redis (`REDIS_AND_SCALABILITY.md`), deployment (`../operations/DEPLOYMENT_AND_INFRASTRUCTURE.md`), per-service performance status and the observability matrix (`../PERFORMANCE_REMEDIATION_STATUS.md` §3, §6).
**Provenance.** Sections 3–4 were written in the 2026-11-02 baseline performance audit (the only write-up of these flows) and carried here on 2026-11-05; section 5 is the former `GRAPH-GATEWAY.md`. Both former files are recoverable with `git show 8e2fe50a:Bliss-Work/docs/<FILE>`.
**Last verified:** 2026-12-30 against the working tree (HEAD 275ae9a5) for the inventory, compose/Caddy facts, graph-gw configuration defaults and file/test names (corrections are marked "corrected 2026-12-30" below); nothing was checked against a running system. Earlier verification, 2026-11-05: spot-checked in code that day: chi in `messaging-svc` and `notification-svc` only; no `grpc.NewServer` anywhere; no application `.proto` files; the middleware order in `messaging-svc/internal/api/api.go`; `MaxConns = 10` (primary) and 5 (replica); the JWKS cache in `services/shared/jwtauth` (~5 min refresh). Sections 3–4 were not re-traced end to end, and nothing was checked against a running system.

## 1. Service inventory (counted 2026-11-05)

`services/` holds **14 backend services**: **5 Go** (`messaging-svc`, `notification-svc`, `ws-gateway`, `region-bridge`, `sticky-relay`), **8 Python** (`auth-svc`, `task-svc`, `integrations-svc`, `billing-svc`, `telemetry-svc`, `sticky-svc`, `email-worker`, `doc-converter`) and **1 Node** (`graph-gw`), plus `services/shared/*` libraries. `delivery-svc` is a second binary built from the `ws-gateway` module and run from its image. `region-bridge` is in `docker-compose.prod.yml` only under the opt-in `crossregion` profile, so it is not part of the default production set (corrected 2026-12-30: was "not in `docker-compose.prod.yml`"). `billing-svc` is **decommissioned** (legacy prepaid-credit ledger; removed from compose/deploy/Caddy/Jenkins, source retained under `services/billing-svc`; subscriptions are `auth-svc` + AEIV — `../billing/AEIV_SUBSCRIPTION_INTEGRATION.md`), so 7 of the 8 Python services are deployed. A Rust port of most backend services is in progress under `rust-services/` (`../migration/rust/MIGRATION_STATUS.md`); `graph-gw` and `region-bridge` have no Rust counterpart. Clients: `apps/web` (React/Vite), `apps/desktop` (Electron), `apps/mobile` (React Native), with shared route and feature logic in `packages/app`. Which services are actually *running* in production, with their dependencies, tracing and health checks, is `PERFORMANCE_REMEDIATION_STATUS.md` §3 — it was checked against `docker ps` and this document was not.

Because most services are Python, performance work has to be split by runtime: Go profiling for the five Go services, and Python-appropriate profiling (`py-spy`, `cProfile`, event-loop-blocking detection) for the eight Python services. No pprof or py-spy infrastructure exists in the repository today.

## 2. Evidence labels

Statements here are **verified in code** unless marked otherwise; none was measured at runtime. Latency magnitudes are not claimed.

## 3. Communication and request lifecycle

### 3.1 Communication (verified in code, not assumed)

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

### 3.2 Request lifecycle (messaging-svc, representative)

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

## 4. Critical request paths

### 4.1 Reading a channel's message history (`GET /api/v1/channels/{id}/messages` analog — verified via `channels_read.go`)

1. chi router → rate-limit middlewares → JWT verify (cache hit, no network) → handler.
2. One `SELECT` against Postgres for the message rows (1 DB round trip).
3. **Per row**, if the message has an encrypted body: `crypto.Decrypt` — potentially a DEK cache miss triggers an *additional* DB round trip per distinct key version encountered while still holding the row-loop's connection (baseline finding F-01, since fixed at every list-style call site — see `PERFORMANCE_REMEDIATION_STATUS.md`). On a DEK cache hit this is pure CPU (AES-GCM) but still executed while the connection from step 2 is held.
4. JSON-encode the result, write response.

Verified redundant-operation risk: step 3 can turn "1 query" into "1 query +
0..K extra round trips" (K = distinct unseen key versions in the page) all
on the connection acquired in step 2, which was exactly F-01.

### 4.2 Sending a chat message (`POST /api/v1/conversations/messages`, per route table)

1. chi → `MaxBytes` body-size middleware → rate limits → JWT verify → handler.
2. Encrypt body (`Cryptor.Encrypt`, CPU-bound, no DB round trip on the write path per `crypto.go`'s `Seal`/header logic).
3. Insert row(s) (conversation/message tables) — DB round trip(s), likely within a transaction given the outbox pattern used elsewhere in the service.
4. Outbox write for Kafka delivery (async fan-out to `ws-gateway` for live push) — this is the documented outbox pattern (`internal/kafka/outbox.go`), decoupling the synchronous response from WebSocket delivery, which is the *correct* pattern, not a bottleneck.
5. Response returned to sender before WebSocket fan-out to other recipients completes — confirmed desirable decoupling, not a defect.

No redundant internal service-to-service HTTP calls were found on this path;
delivery to other users goes through Kafka → `ws-gateway`, not a synchronous
chain of HTTP calls.

### 4.3 WebSocket connection lifecycle

See `WEBSOCKET_ARCHITECTURE.md`. The hub, fan-out, push and presence subsystems live in `services/ws-gateway/internal/{hub,fanout,push,presence}` and are independent of the HTTP request path.

## 5. The GraphQL gateway (`graph-gw`)

A **read-composition** gateway in front of the REST services. It is not a new
API for the platform and it is not a migration target — it fronts a handful of
screens that were paying to assemble their data in the browser, and everything
else keeps talking to the services directly.

```
Frontend ──(a few reads)──> graph-gw ──> REST APIs ──> services
Frontend ──(everything else)───────────> REST APIs ──> services
```

That second line is the important one. This is a **selective** gateway, not a
three-tier pipeline where every request passes through all three layers.

### What it fronts, and what it must never front

| Traffic | Route | Why |
|---|---|---|
| Inbox peers + their accounts | **graph-gw** | The composition this was built for |
| Meeting roster / card names | **graph-gw** | Knows its participant ids up front |
| Incoming-call caller name | **graph-gw** | One id, on the most latency-sensitive path in the product |
| Writes / mutations | REST | They carry idempotency keys and optimistic patches wired into the WebSocket event stream. Re-expressing them buys nothing and risks all of it. |
| Realtime | ws-gateway | Replay, UUIDv7 dedup, presence and WebRTC signaling already work. GraphQL subscriptions would be a weaker second copy. |
| Attachment upload, `/media/*` | REST | 100 MB bodies with a deliberate WAF bypass at the edge. A resolver cannot stream these. |
| Auth, refresh, JWKS | REST | The refresh token rotates and must stay single-flight. |
| `.xlsx` exports | REST | Streamed binary. |

#### The call and meeting features specifically

Most of what a call does never touches REST, so most of it has nothing to do
with this gateway. The test is not "is it new" — it is **"does it fetch people
it could have named"**.

| Feature | Transport | On the graph? |
|---|---|---|
| Raise hand | LiveKit room data messages | No — never hits REST |
| Shared notes | LiveKit room data messages | No |
| Recording notice | LiveKit room data messages | No |
| Start/stop recording | REST mutation | No — writes stay on REST |
| Room member list | LiveKit participants | No — live SDK state, not a query |
| Screen-share state | LiveKit + REST mutation | No |
| Attachments / media | Batched signed-URL mint | No — already one request, and the payload is binary |
| **Meeting roster sheet + card** | was `GET /auth/directory` | **Yes** — it has `call.participants` in hand |
| **Incoming-call caller name** | was `GET /auth/directory` | **Yes** — one id |

The last two were downloading up to 5,000 users to read a handful of names. The
incoming-call one is the worst case in the app: a ringing phone is the least
patient moment in the product, and it was fetching the entire organisation to
put a name on it.

### Why it exists

`GET /auth/directory` is called from seventeen places and returns up to 5,000
users. Screens that needed a name and an address for the dozen rows on screen
had no way to ask for a dozen, so they fetched the whole organisation and joined
it in the browser. The gateway lets a screen ask for exactly what it renders:

```graphql
inboxPeers { peerId displayName user { displayName email } }
```

One request from the browser, two calls inside the datacenter, and the user
lookups for every row collapsed into one by a DataLoader.

### Invariants

These are load-bearing. A gateway is exactly the kind of component that quietly
breaks them.

- **It holds no credential.** Every upstream call carries the end user's
  `Authorization` header exactly as it arrived. Each service derives
  `orgId`/`userId` from the JWT it verifies itself and applies RLS from that. A
  service account here would defeat every tenant boundary at once.
- **It accepts no identity from the client.** No resolver takes an org or user
  id as an argument for scoping. There is no code path where a resolver runs
  without a caller — `createContext` refuses the request first.
- **It owns no database.** Every field resolves through a service's HTTP API.
  Task titles, for instance, are encrypted and only task-svc can read them.
- **Loaders are per request.** DataLoader's cache is keyed by id alone and
  carries no tenant, so a loader that outlived a request would serve one org's
  users to the next caller. `createLoaders` is called once per request and its
  result is never hoisted.
- **Only registered operations execute.** See below.

### Trusted documents

The gateway executes the operations in
`packages/shared/src/graphql/operations.ts` and refuses everything else. Clients
send the operation **name**, not the document:

```
GET /graphql?operationName=InboxOverview&variables={"kinds":["MAIL","THREAD"]}
```

Both sides import that registry from the same workspace, so there is only one
copy of each document and nothing for a content hash to prove — which is why the
id is a readable name rather than a sha256. It stays legible in a URL, an access
log and a CDN cache key.

Three things follow, and all three are the point:

1. The document is not on the wire; only a name and variables are.
2. It is a **GET with a stable URL**, so browsers and CDNs can cache it. A
   POST-only `/graphql` would throw away the HTTP caching the REST endpoints
   behind Caddy already get — which would make the gateway a net downgrade.
3. Query-depth and query-injection abuse is removed as a class rather than
   mitigated.

#### Scoping a screen to the people it draws

`useUserLabels(ids)` takes the id list when the caller knows it:

```ts
const { nameOf } = useUserLabels(call.participants.map((p) => p.userId));
```

With a gateway configured that resolves exactly those people; without one — or
called with no argument — it uses the directory exactly as before. So callers
can be converted one at a time, and a screen whose ids only arrive over a socket
(a paginated feed) keeps calling it bare.

#### Adding an operation

Add it to `GRAPHQL_OPERATIONS`, then call it:

```ts
api.graphql("MyOperation", { some: "variable" }, MyZodSchema)
```

There is no manifest to regenerate and no build step. The name of the export must
match the operation name inside the document; a test asserts it.

### Configuration

Both safety switches default to **off** and `loadConfig` refuses to boot
production with either enabled.

| Variable | Default | Notes |
|---|---|---|
| `PORT` | `8007` | |
| `AUTH_BASE` | — | In-network, e.g. `http://auth-svc:8001`. Required in production. |
| `MESSAGING_BASE` | — | e.g. `http://messaging-svc:8004`. Required in production. |
| `UPSTREAM_TIMEOUT_MS` | `5000` | Must stay below the browser client's 30s so the gateway fails first and can answer with a partial result. |
| `BREAKER_THRESHOLD` | `5` | Consecutive 5xx before a service's breaker opens. 4xx does not count — that is the caller's fault. |
| `BREAKER_RESET_MS` | `10000` | Then one probe is admitted. |
| `GRAPHQL_MAX_DEPTH` | `10` | Belt-and-braces behind the allow-list. |
| `GRAPHQL_ALLOW_ARBITRARY_QUERIES` | `false` | **Cannot be enabled in production.** |
| `GRAPHQL_INTROSPECTION` | `false` | **Cannot be enabled in production.** |

Only the exact string `true` enables a flag, so a typo fails safe.

### Turning it on for the frontend

The frontend takes its REST path unless `VITE_GRAPH_BASE` is set at build time:

```bash
docker build -f apps/web/Dockerfile \
  --build-arg VITE_GRAPH_BASE=https://$DOMAIN/graphql .
```

Unset means every screen behaves exactly as it did before, which is what makes
the rollout reversible by configuration rather than by deploy.

### Degradation

The gateway is a hard dependency for every screen that moves onto it, so it
fails loudly and partially rather than hanging:

- Per-upstream timeout below the client's own.
- A circuit breaker per service; one service's outage cannot trip another's.
- A resolver error nulls its field and reports which service failed, leaving the
  rest of the response intact. A screen missing one panel beats a screen that
  spins.
- `traceparent` and `x-request-id` are forwarded to every upstream call, so the
  gateway does not break the distributed traces the platform already collects.

### Running it in production

#### Deploying

It is in `docker-compose.prod.yml` (2 replicas, a 160 MB memory *reservation* and no CPU/memory limit — container caps were removed 2026-11-26; read-only
root filesystem and `cap_drop: ALL` inherited from `x-svc-defaults`; no published ports — reached only through
Caddy). (Corrected 2026-12-30: this paragraph formerly cited 1 CPU / 512 MB limits and a Helm chart's `values.yaml` with HPA/PDB; no Helm chart or `values.yaml` exists in the tree. **Unverified:** whether any Helm chart is maintained outside this repository.)

```bash
# compose
sudo docker compose -f docker-compose.prod.yml up -d --build graph-gw
```

The edge route is `handle /graphql` in `infra/caddy/Caddyfile.internal` (the file `docker-compose.prod.yml` mounts as `/etc/caddy/Caddyfile`; `Caddyfile.waf` carries the same route and is kept on disk as the rollback artifact — corrected 2026-12-30: was "`Caddyfile.waf` (the file prod mounts)"). **Caddy will not pick it up on a reload** — the Caddyfile is
a single-file bind mount, so the container has to be recreated.

#### Deploying it dark

`VITE_GRAPH_BASE` is empty in `.env.prod.example` on purpose. With it unset the
gateway runs, is scraped and is reachable, but no browser calls it, because the
bundle takes its REST paths. Set it and rebuild the web bundle to move the
screens onto it.

That is also the entire rollback: unset it, rebuild the bundle. No service to
stop, no traffic to drain, no migration to reverse.

#### Metrics

Scraped at `graph-gw:8007/metrics` (`job_name: graph-gw` in
`infra/observability/prometheus.yml`).

| Series | Why it is there |
|---|---|
| `http_requests_total`, `http_request_duration_seconds` | Same names and buckets as the Go services, so existing panels work unchanged |
| `graphql_operations_total{operation,outcome}` | `outcome` separates `ok` / `partial` / `error` — a partial result is the designed degradation, not an outage |
| `graphql_upstream_calls_total{service,outcome}` | `outcome` distinguishes `http_503` from `timeout` from `breaker_open` |
| `graphql_upstream_duration_seconds{service}` | Which backing service is slow |
| `graphql_upstream_breaker_open{service}` | 1 while a breaker is open |
| **`graphql_loader_batch_size{loader}`** | **The one that matters.** If p99 stays at 1 while pages grow, batching has regressed and the gateway is costing more than the client-side joins it replaced |
| `graph_gw_nodejs_eventloop_lag_seconds` | On a service whose whole job is fanning out I/O, loop lag moves before errors do |

The `operation` label is the REGISTERED name — an unknown operation is rejected
before execution — so no client can drive its cardinality.

#### Tracing

Gated on `OTEL_EXPORTER_OTLP_ENDPOINT`, exactly like the Python services: unset
means no provider, no exporter and no startup change.

Each upstream call gets its own span and injects the live trace context, so one
browser request is **one trace across three processes**:

```
GET (inbound)                 ← root
├─ GET messaging-svc          ← parent: the inbound span
└─ GET auth-svc
```

This is deliberate rather than automatic. The platform's HTTP instrumentation
patches `node:http`; this client uses `fetch`, so without the explicit spans in
`upstream.ts` the gateway would emit one span for the request and nothing for
the calls it fans out — traces stopping at exactly the hop it added.

#### Logging

One JSON object per line, `event` naming what happened, `request_id` correlating
with the upstream calls it caused. The logger **redacts credentials by key** at
any nesting depth: this process holds a bearer token on every request, and
`log.info("x", { caller })` would otherwise write live access tokens into Loki.

#### Shutdown

`SIGTERM` fails `/readyz` first, so the load balancer removes the replica before
the socket stops accepting; then in-flight requests drain for
`SHUTDOWN_GRACE_MS` (default 15s, and it must exceed `UPSTREAM_TIMEOUT_MS` or a
rolling deploy cuts requests still waiting on a legitimately slow upstream).

`/readyz` deliberately does **not** probe the upstreams. A gateway whose
readiness tracked auth-svc would take itself out of rotation during an outage it
is designed to degrade through — the partial-result path exists precisely so the
screen still renders. Upstream health is a metric, not a readiness signal.

### What this does NOT solve

Nothing in the bottleneck analysis's top three (a document since retired). There is still no read cache in
any of the eight services, Kafka still runs one broker at RF=1, and the staged
fan-out migrations still ship disabled. A gateway response cache would land the
first of those at one chokepoint instead of eight — that is the obvious next
step, and it is deliberately not in this change.

### Tests

```bash
npm run test -w @taskboard/graph-gw     # vitest: 4 files; 12 tests passed when run 2026-11-05 (a static count of `it(`/`test(` on 2026-12-30 finds 13 — not re-run)
npm run test -w @taskboard/shared       # includes the client transport
npm run test -w @taskboard/app          # includes the hook and label rules
cd services/auth-svc && pytest tests/test_directory_batch.py
```

The gateway's tests are `src/{loaders,resolvers,metrics,upstream.resourceLimits}.test.ts` plus `test/{routeLabels,shutdown-config}.node.mjs`. **Correction (2026-11-05):** the former gateway document claimed a `test/gateway.test.ts` that drives a real Yoga instance and counts upstream calls so that a reintroduced N+1 would fail, and "72 tests". Neither exists in the tree: there is no test that exercises a real Yoga instance or asserts upstream call counts, so the N+1 guarantee rests on the loader unit tests only.

## 6. Known limitations

- **No HTTP-path tracing was the baseline finding (F-04); it was refuted later** — tracing exists and is gated on `OTEL_EXPORTER_OTLP_ENDPOINT`, which is unset in the live `.env.prod` (status document, Appendix A). Do not describe request-path latency as measured until it is switched on.
- Container CPU/memory *limits* for `messaging-svc` (baseline F-03 compared `cpus: "1.00"`, `384M` with lower-traffic services) no longer exist: caps were removed 2026-11-26 and `docker-compose.prod.yml` now sets only a 32M memory reservation (corrected 2026-12-30). Whether the service is resource-constrained remains unmeasured; use observed `cadvisor` utilisation.
- Connection pools are deliberately small, a shared Postgres budget (`messaging-svc` 10/5, `notification-svc` 10; arithmetic in `auth-svc/app/db.py`). Re-measure whether `MaxConns = 10` still binds before raising it; raising it while a connection is held across CPU work only relocates the problem.

## Related documentation

[`WEBSOCKET_ARCHITECTURE.md`](WEBSOCKET_ARCHITECTURE.md) · [`AUTHENTICATION_AND_SESSION_MANAGEMENT.md`](AUTHENTICATION_AND_SESSION_MANAGEMENT.md) · [`REDIS_AND_SCALABILITY.md`](REDIS_AND_SCALABILITY.md) · [`../PERFORMANCE_REMEDIATION_STATUS.md`](../PERFORMANCE_REMEDIATION_STATUS.md) · [`../operations/DEPLOYMENT_AND_INFRASTRUCTURE.md`](../operations/DEPLOYMENT_AND_INFRASTRUCTURE.md).
Merged into this document: `BLISSWORK_APPLICATION_PERFORMANCE_AUDIT.md` (architecture sections B, D; its findings register and roadmap are in the status document), `GRAPH-GATEWAY.md`.
