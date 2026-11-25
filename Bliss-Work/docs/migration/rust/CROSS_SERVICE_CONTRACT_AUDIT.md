# Cross-service contract audit (source level)

STATUS: derived by reading legacy and Rust SOURCE in the working copy. Nothing was compiled, executed or observed on a running system. "Matches" below means "intended to match, per the cited source"; none of it is parity-validated.
Last updated 2026-11-23. Legend: OK = Rust source reproduces the legacy contract; GAP = known difference; OPEN = needs an owner decision or a dev-host check.

## 1. Authentication tokens and claims

| Contract | Producer (legacy / Rust) | Verifiers | State |
|---|---|---|---|
| Access JWT: EdDSA, header `alg,kid,typ`; claims `sub, org_id, roles, username, plan, jti, iss, iat, exp` + optional `memberships` (<=24 of `{o,u}`), `sid`, `av` (integer); TTL 300 s; no `aud` | auth-svc `keys.rs` (round-trip unit test through `bliss_auth::jwt::decode`) | every service through `bliss-auth` (`verify_bearer[_with_claims]`) | OK in source. `bliss-auth` refuses any truthy `aud`; JWT `aud` policy still OPEN (owner-decisions register: needs the legacy verifier check). `av` is always an integer so D-07 (float `2.0`) does not arise at mint. |
| JWKS: current key plus previous key during rotation (`JWT_PUBLIC_KEY_PATH_PREVIOUS`, `JWT_KID_PREVIOUS`); `kid` lookup | auth-svc `/.well-known/jwks.json` | all verifiers (JWKS cache, breaker/retry in `bliss-auth`) | OK in source. Rotation not exercised. |
| Go `jwx` verifier (messaging-svc, notification-svc, graph-gw peers) vs `bliss-auth` (PyJWT semantics): tokens without `kid`, accepted algorithms, `exp:0`, missing `iat`/`sub` | Go services | notification-svc and messaging-svc Rust ports use `bliss-auth` | OPEN (BW2-03). notification-svc: Go required only `exp`; `bliss-auth` also requires `iat` and `sub` (auth-svc mints both, so real tokens are unaffected). messaging-svc: equivalence unproven; `auth.rs` reproduces the Go failure bodies. |
| Authz version guard: Redis `authz:v:<user>` (set-if-newer Lua, 2 h TTL), `authz:ready`, `orgsusp:<org>`, pub/sub `authz:changed`, `orgsusp:changed` | auth-svc `authz_publish.rs` (reconcile every 20 s; request middleware flushes before response, 503 `AUTHZ_PROPAGATION_PENDING` on failure) | `bliss-authz` in every service; ws-gateway pub/sub watcher | OK in source. Fail-fast window policy: Python `RearmOnReject` for Python-replacing services, Go `ProbeAfterWindow` default (D-05 confirm). Metric label `service="go-http"` is kept by notification-svc and messaging-svc (legacy label; rename is a question). |
| Internal calls: per-callee `X-Internal-Token` (constant-time compare, fail closed) | auth-svc, billing, messaging, integrations, task, telemetry internal routes | `bliss-internal-auth` | OK in source. Billing/auth/telemetry/task internals still take `org_id` from the URL (D-01 trust-boundary question). |
| ws-gateway signed internal push: Ed25519 JWT, body-bound, roles `delivery-svc` / `ws-gateway-peer` | delivery-svc `pushclient.rs` | ws-gateway `push.rs` | OK in source; `WS_GATEWAY_PUSH_SIGNING_KEY` / `WS_GATEWAY_PUSH_VERIFY_KEY_DELIVERY_SVC` must be provisioned (the non-production redrive overlay uses the legacy flag). |

## 2. Kafka

| Topic | Producer(s) | Consumer group(s) | Key / partitioner | State |
|---|---|---|---|---|
| `auth.events` | auth-svc outbox poller (lock `taskboard:auth:outbox-drain`, strips secrets for 7 event types, adds `outboxId`) | `email-worker` (earliest), `task-svc`, `notification-svc`, `messaging-svc`, `telemetry-svc` | key `userId`; legacy Python: **murmur2** | OK in source. |
| `task.events.v1` | task-svc outbox (lock `taskboard:task:outbox-drain`) | `notification-svc`, `email-worker-relay`, `messaging-svc-inbox-tasks`, `sticky-svc`, `telemetry-svc` | key = task id; **murmur2** | OK in source. |
| `messaging.events.v1` | messaging-svc outbox poller (LISTEN `outbox_wake` + 500 ms poll) | `delivery-svc`, `notification-svc`, `email-worker-relay`, `task-svc` | key = conversation/channel/call id; Go: **FNV-1a (kafka-go Hash)** | OK in source. |
| `billing.events.v1`, `billing.pricing_changed.v1` | billing-svc outbox (lock `taskboard:billing:outbox-drain`) | `notification-svc` | key `orgId` / `orgId:userId` / pricing key; **murmur2** | OK in source. Payloads carry no `eventId`. |
| `notification.events.v1` (+ `.dlq`) | notification-svc outbox (Go) | `delivery-svc` | key = recipient; FNV | OK in source. |
| `sticky.*` (pin/status events) | sticky-svc outbox, sticky-relay | task-svc consumers per legacy | **murmur2** for sticky-svc; sticky-relay stays FNV (legacy kafka-go) | see 2.1 |
| `routing.events.v1`, `region-bridge-dlq` | auth-svc capacity reporter (producer only in prod) | auth-svc routing consumer (dormant in prod); region-bridge | n/a | topics exist in prod `kafka-init`; no bridge deployed (region-bridge BLOCKED) |
| `email-worker-dlq`, `ws` park topic, `consumer_dead_letters` (DB) | email-worker (Python legacy: murmur2), delivery-svc park (Go: FNV) | operators | event id key | OK in source. |

### 2.1 Partitioner finding (found in this phase; shared-crate change applied)
`bliss_kafka::Producer` hard-coded kafka-go's `Hash` (FNV-1a). The Python legacy producers (aiokafka `DefaultPartitioner`, Java murmur2 seed `0x9747b28c`) agree with FNV for only ~8.6 % of UUID keys at 12 partitions, so a mixed rollout or a rollback would split a key's events across partitions and lose per-key ordering. Applied in source: `bliss_kafka::partitioner::Partitioner::{KafkaGoHash (default), Murmur2}`, `Producer::partitioner(..)`, `bliss_outbox_worker::KafkaPublisher::partitioner(..)`, with Kafka's published murmur2 vectors as unit tests. Wired to `Murmur2`: task-svc, sticky-svc, integrations-svc, billing-svc, email-worker DLQ, auth-svc events poller (requested). Stays FNV: sticky-relay, ws-gateway/delivery park, notification-svc, messaging-svc (Go legacy). **Must be verified against a real broker with the legacy images** (no producer parity run has done so; the integrations differential could not see it because its two keys coincide under both functions at 3 partitions).

Other Kafka facts: acks=all + idempotent producer is new vs kafka-go (check the production ACL for `IDEMPOTENT_WRITE`); consumers commit after the whole batch, seek back on a transient failure; one `StuckTracker` per consumer task created outside the reconnect loop and zeroed only on a deliberate stop (alert `for: 30m`); outbox: broker ack precedes marking published, 600 attempts / 1 MiB quarantine, advisory-lock single drainer (notification-svc/messaging-svc legacy used concurrent `SKIP LOCKED` drainers — a difference).

## 3. Redis keys

| Namespace | Owner / users | Note |
|---|---|---|
| `authz:*`, `orgsusp:*` | auth-svc writes; all guards read | see 1 |
| `presence:u:<userId>` (zset, members `<nodeId>:<connId>`), `presence:o:<orgId>` (zset) | ws-gateway writes; email-worker reads (`ZRANGEBYSCORE`, 70 s staleness in email-worker vs 120 s gateway stale window — keep in step) | untagged keys only: neither Rust gateway nor delivery-svc supports Redis Cluster; both refuse a comma-separated URL at startup (Go builds a cluster client) |
| `outbox:user:*`, `node:*` (address cache) | delivery-svc writes; gateway reads | same untagged rule |
| `authrl:<METHOD>:<path>:<ip>` | auth-svc sensitive limiter | bucket-compatible with Python replicas |
| slowapi default buckets | Python services | **not** reproduced (D-06): Rust uses `<svc>:ratelimit:<label>:<user:ID|ip:ADDR>:<minute>` (sticky/task/telemetry/auth default); mixed rollout can allow up to the sum of both limits |
| `mc:up:{org}:{user}` | messaging-svc name cache (10 min) | |
| `rl:*` | Go messaging shared limiter | not ported (per-pod limits) |

## 4. HTTP conventions
* Python-replacing services: FastAPI `{"detail": ...}`, pydantic 422 shapes, Python `isoformat`; Go-replacing services (notification-svc, messaging-svc): `{"error":{code,message,requestId}}`, Go `http.Error` plain bodies for bearer failures, chi-style plain 404/405 in messaging-svc.
* `bliss_http_metrics::instrument` outermost for Python-style services; `go::instrument` for Go-style (notification-svc, ws-gateway where the layer is innermost as in Go).
* Security headers, CORS, request-id, body cap: ported per service (telemetry, task, sticky, integrations, notification, messaging, billing, auth, ws-gateway). OpenAPI (`/docs`) only sticky-svc; integrations/telemetry/others answer 404 (GAP).

## 5. Operational contracts
* Health/readiness: `/healthz`, `/readyz` per service (3 s bounds added to task-svc, ws-gateway, notification-svc, telemetry-svc); email-worker uses file heartbeats + `healthcheck` subcommand.
* Metrics: `http_requests_total`, `authz_check_total`, `kafka_consumer_*` stuck gauges, `db_pool_*` (integrations-svc added in this phase; **check other services**), `ws_*`, `outbox_*`. sticky-svc/integrations request/response size summaries are service-local pending a shared wiring.
* Tracing: OpenTelemetry is not ported anywhere (needs `opentelemetry*` crates not in the lock). W3C `traceparent` is produced only when `OTEL_EXPORTER_OTLP_ENDPOINT` is set (legacy default is none); sticky-svc previously produced an invalid `traceparent` (u128 span id) — fixed in source.
* Dockerfiles non-root: new Dockerfiles (auth, billing, email-worker, notification, messaging) were modelled on the sibling files; **not built** and the non-root/read-only-fs claim has not been verified.
* DB role: `bliss-db` refuses a privileged / `BYPASSRLS` role outside `TB_ENV=development`. Billing staging connects as the bootstrap superuser and email-worker/notification/messaging production roles are unconfirmed — first start can be refused.
* Migrations: services run legacy migrations through `bliss_db::migrate` with the legacy lock keys; no new migration was written anywhere (RLS migrations await D-01/D-02).

## 6. Cross-service gaps that need action
1. Verify the partitioner choice against a real broker (2.1).
2. Rate limiting: D-06 decides bucket compatibility; until then every Rust limiter is a different store from slowapi.
3. Redis Cluster: unsupported in `bliss-redis`; Go services configured with several `REDIS_URL`s cannot be replaced until a cluster client exists.
4. JWT `aud` and Go-vs-Rust verifier equivalence (BW2-03).
5. New crates needed for full parity (cannot be hand-added to `Cargo.lock`): OpenTelemetry set, `lettre` (SMTP; email-worker refuses to start without it), a font/PNG renderer (auth captcha), S3/LiveKit clients (messaging), a NATS client (region-bridge, if migrated), and a time-zone crate (D-T1).
6. `meeting_stints` / `activity_*` purge gap in telemetry-svc is a legacy gap copied as-is.
