# BlissWork Performance Root Cause Analysis

Audit date: 2026-11-30. This report is source/config evidence only; no production latency, throughput, CPU, memory or database telemetry was collected. Where a count is derived from source it is labelled "source-derived"; where it is not measured it is labelled "not measured".

## Executive root cause

The slowdown is not explained by Rust compilation or language choice. `cargo check --workspace --all-targets` passes, all 1427 executed Rust tests pass, release profile uses `lto = "thin"`, `codegen-units = 4` and stripped symbols (`rust-services/Cargo.toml:106-110`), and the Rust code is a port of existing behavior.

The evidence points to a combination of:

1. **Deployment ambiguity** — two deploy paths can run different language implementations.
2. **Synchronous coupling** — DB transactions, advisory locks and global mutexes are held across Kafka, Redis, OAuth, FX and internal HTTP I/O.
3. **Kafka publish mechanics** — blocking metadata fetch and per-message acknowledged sends inside async outbox drains.
4. **Auth-path contention** — unbounded Argon2 blocking work, global authz publisher lock, and JWKS lock held across network fetch.
5. **Frontend cache amplification** — wide task-discussion URLs and replay bursts that rewrite whole caches outside the invalidation coalescer.

## Five most serious performance issues

| Rank | ID | Why it matters |
|---:|---|---|
| 1 | PERF-01 | Until the live fleet is verified, any Rust-vs-legacy comparison is unsound. `Makefile:456-469` makes six services Rust by default, seven are exceptions, and `scripts/ci/deploy-release.sh:42-43` makes registry deploys legacy-only. |
| 2 | PERF-02/PERF-03 | Outbox drains hold DB locks/transactions while Kafka publishes; the Kafka client blocks on metadata and sends one record per await. This creates write stalls and backlog growth under broker slowness. |
| 3 | PERF-04 | Every successful auth mutation serializes behind one mutex plus a DB scan and Redis set/publish; billing mutations also SCAN stale org keys. |
| 4 | PERF-05 | Login bursts have no semaphore around 64 MiB Argon2 `spawn_blocking` work and hold a DB transaction across verification. |
| 5 | PERF-18/PERF-19 | Frontend replay and task-discussion behavior can dominate interaction latency: ~74 KB GET URLs plus hundreds of whole-array cache rewrites. |

## Deployment and request path

Production is one host (`docker-compose.prod.yml:1-10`). Edge routing is in `infra/caddy/Caddyfile.internal:125-275`; app paths are origin-relative `/api/*`, `/ws`, `/graphql`.

### Active implementation matrix

| Service | Host-build `make prod-deploy` | Registry/preloaded release | Evidence |
|---|---|---|---|
| doc-converter, integrations-svc, telemetry-svc, sticky-svc, sticky-relay, email-worker | Rust | Legacy (`services/*/Dockerfile`) | `Makefile:461-469`; `scripts/ci/deploy-release.sh:42-43` |
| auth-svc, billing-svc, task-svc, notification-svc, messaging-svc, ws-gateway, graph-gw | Legacy exception | Legacy | `docs/migration/rust/RUST_APPROVED_EXCEPTIONS.txt:6-12` |

The host-build path refuses a dirty worktree unless `DEPLOY_ALLOW_DIRTY=1` (`Makefile:732-752`); at audit start the worktree had 121 modified, 69 untracked and 1 deleted file. This is not a latency defect by itself, but it makes "what is deployed" the first question in any performance investigation.

## Complete request lifecycle cost, by path

Counts below are conservative; "source-derived" means the number follows directly from code, "not measured" means runtime totals require tracing.

### 1. Chat message send and delivery

Flow: client → Caddy → messaging-svc → Postgres message+outbox → Kafka → ws-gateway → Redis replay → WebSocket fanout → client ack → delivered callback.

| Step | Evidence | Cost |
|---|---|---|
| Client→edge→messaging HTTP | `Caddyfile.internal:195-219` | 1 public HTTP round trip |
| Service-to-service calls | None on the initial send; delivery callback is client-initiated | 0 on send, 1 callback |
| DB writes | `docs/architecture/WEBSOCKET_ARCHITECTURE.md:39-53` | message + outbox in one transaction; source-derived 2 core writes |
| Kafka publish | Same doc; `bliss-kafka/src/producer.rs:143-166` | 1 metadata fetch + 1 acknowledged send per record; worker blocks on metadata |
| ws-gateway consume | `WEBSOCKET_ARCHITECTURE.md:82-95` | 1 Kafka consume; fanout loop at `ws-gateway/src/fanout.rs:632-675` is sequential per event |
| Redis replay | Same doc | 1 replay write/pipeline; exact op count not measured |
| WebSocket fanout | `gateway.rs:132-147,251-262` | N recipient sends under global hub mutex with per-connection `payload.to_vec()` |
| Ack + delivered | `WEBSOCKET_ARCHITECTURE.md:82-95` | 1 ack WS frame + 1 HTTP delivered call |
| Serialization | Kafka JSON event + WS payload + Redis replay member | not measured; each hop deserializes/serializes |
| External waits | Kafka broker; Redis | broker/Redis latency is synchronous before the next stage |
| Retries | Kafka `retry_deadline` default 10s at `producer.rs:13` | can stall a drain |

### 2. Auth refresh and authenticated request authorization

| Step | Evidence | Cost |
|---|---|---|
| Refresh request | `auth-svc/src/routes/auth.rs:253-289` | 1 HTTP |
| Token lookup | `auth-svc/src/service.rs:640-646` | `SELECT ... FOR UPDATE` |
| Replay/successor check | `service.rs:665-674` | 1 SELECT when rotated |
| Status/deletion/subscription checks | `service.rs:701-731` | at least 3 more queries on success path |
| New token/session | `service.rs:733-744` | token INSERT, `rotated_to` UPDATE, authz/user DTO queries, session mint |
| Password login variant | `auth-svc/src/routes/auth.rs:137-149`, `password.rs:49-51,110-139` | Argon2id 64 MiB × 3 passes × p=4 via unbounded `spawn_blocking`, inside DB tx |
| Per-service authorization | `bliss-authz/src/lib.rs:444-465` | 1 Redis `MGET` for sentinel/user/org; token verification may lock JWKS state |
| JWKS refresh | `bliss-auth/src/jwks.rs:167-190,212-243` | network+retry under state mutex when stale/unknown `kid` |
| Authz fail-fast | `bliss-authz/src/lib.rs:121-130,444-464` | `RearmOnReject` can keep strict requests failing after Redis recovery |
| Mutation flush | `auth-svc/src/middleware.rs:422-440`, `authz_publish.rs:232-244` | global mutex + DB scan + Redis `set_if_newer` + `publish_many` after every successful non-safe request |
| Serialization | JWT claims, session DTO, refresh token body, Redis Lua args | not measured |

### 3. Task creation / assignee add

| Step | Evidence | Cost |
|---|---|---|
| Create request | `task-svc/src/app.rs`, `task-svc/src/create.rs` | 1 HTTP |
| Derived title/project | `create.rs:1014-1100` | DB reads under tx; messaging HTTP at `:1050-1052` with 5s timeout at `messaging.rs:154-165` |
| Channel linking | `projects.rs:994-1015` | one messaging HTTP call per channel while tx is held |
| Assignee add | `participants.rs:353-389` | 3 sequential statements per added assignee (insert, DB clock, outbox insert) |
| Max batch | `participants.rs:41,250-254` | 500 assignees → source-derived ~1500 statements |
| Post-commit sync | `participants.rs:394-398` | 1 messaging HTTP sync |
| External wait | messaging-svc | up to 5s per call held inside tx |

### 4. Billing quote / purchase

| Step | Evidence | Cost |
|---|---|---|
| Quote/purchase request | `billing-svc/src/routes/purchases.rs:44-58,87-111` | 1 HTTP, tx opened before quote |
| FX TTL read | `billing-svc/src/fx.rs:121` | DB catalog query |
| FX cache | `fx.rs:125-141` | process-local `Mutex<HashMap>`; no single-flight |
| FX live fetch | `fx.rs:84-111,143-159` | external HTTPS call with 5s timeout under tx on stale TTL |
| Cache write | `fx.rs:150-157` | DB cache write |
| Stampede | `fx.rs:33-37,115-159` | all concurrent callers can fetch simultaneously at TTL expiry |

### 5. Task discussion badge list

| Step | Evidence | Cost |
|---|---|---|
| Assigned task pages | `client.ts:211-213,2445-2456` | up to 20 × 100 tasks |
| Discussion fetch | `client.ts:1119-1126` | all ids in query string; ~74 KB URL at max |
| Server parse | `messaging-svc/internal/api/task_discussions.go:72-88`, `store/task_discussions.go:146-188` | all ids parsed and used in `ANY($2)` |
| Refetch trigger | `queryBridge.tsx:538,729` | any message with a thread id invalidates whole `taskDiscussions` |
| Failure risk | contrast `client.ts:3074-3085` where ids are capped because of proxy URL limits | 414/431 possible with large lists |

### 6. Availability view

| Step | Evidence | Cost |
|---|---|---|
| Directory query | `useAvailability.ts:35`, cap 5000 at `responseLimits.ts:20-21` | 1 API call, up to 5000 users |
| Availability query | `useAvailability.ts:36-42` | 1 API call every 30s and on window focus |
| Transform | `useAvailability.ts:44-66` | build Map + Set, then filter/map directory three times on every render |
| Rendering | tasks "Available" view | CPU scales with entire directory, not visible roster |

## Layer-by-layer analysis

### Rust runtime

Confirmed hot-path anti-patterns:

- Blocking Kafka metadata in async (`bliss-kafka/src/producer.rs:114-123`), called at `:147` and `:177`.
- Sequential acknowledged sends per message (`producer.rs:149-166,179-195`).
- Tx/advisory lock held across publish (`bliss-outbox-worker/src/lib.rs:219-277`; auth `events.rs:276-344`; integrations `workers.rs:176-235`; sticky `workers.rs:111-198`; messaging `outbox_poller.rs:134-250`).
- Global mutex across DB+Redis in authz publisher (`auth-svc/src/authz_publish.rs:232-244`).
- Unbounded Argon2 `spawn_blocking` (`auth-svc/src/password.rs:110-139`) with default runtime (`auth-svc/src/main.rs:423-425`).
- JWKS state mutex across network retry (`crates/bliss-auth/src/jwks.rs:167-190,212-243`).
- Redis reconnect mutex serialize during outage (`crates/bliss-redis/src/lib.rs:147-188`).
- Bounded but lossy notification queue (2048/4) and OAuth token mutex (`notification-svc/src/push.rs:43-44,372-394,519-554`).
- Global WebSocket hub mutex and sequential fanout (`ws-gateway/src/fanout.rs:218-226,632-675`, `gateway.rs:132-147,251-262`).

Not confirmed as problems: `doc-converter` uses semaphore-bounded `spawn_blocking`; `sticky-relay` sweeps are batch-limited; local rate-limiter mutexes do not hold awaits; telemetry batch/reconcile paths were not flagged.

### PostgreSQL and Redis

- N+1s: task assignees (~3 statements/person, max 500), file audit (~5 statements/event, cap 100), auth roles per membership, bounded telemetry/call invite loops.
- Missing single-flight: FX cache, meeting-limit cache.
- Redis command amplification: auth rate limiter 1-3 commands/request; Lua helper exists but is not used on that path; suspended-org keyspace SCAN every 1s/2s.
- Connection budget: per-service pools at 68/replica set (`services/auth-svc/app/db.py:21-37`), two replicas ≈128 of `max_connections=200` (`docker-compose.prod.yml:535-551`), no pooler. Long transactions therefore consume a large share of the budget.
- Suspected but unmeasured: leading-wildcard admin searches without trigram indexes (`auth-svc/src/admin_reads.rs:773,858`), channel roster ordering without matching index (`messaging-svc/src/store/channel_moderation.rs:362-388`), complex call list CTE/window query (`messaging-svc/src/store/calls.rs:516-545`).
- Stale sizing: Redis comment assumes 7-day/2000-entry replay (`docker-compose.prod.yml:663-698`) while Go outbox now uses 24h/100 (`services/ws-gateway/internal/store/outbox.go:14-56`).

### Frontend

- Replay events patch caches immediately (`WsClient.ts:640-649`) while coalescing only wraps `invalidateQueries` (`queryBridge.tsx:123-130`, `coalesceInvalidations.ts:55-70`). Each event can copy/sort a whole thread, map whole conversation/channel lists, and flatten/re-chunk the inbox.
- Task discussions use an unbounded query-string fan-out and are invalidated globally on any thread message.
- Mobile hooks return a new array each render (`useMessages.ts:31`, `useChannels.ts:53`), invalidating memoized expensive parses on every render.
- Availability transform is O(directory) on every render with a 30s poll.
- Web chat parses structured envelopes twice per media bubble (`useChatMedia.tsx:607-617`, `ChatThread.tsx:634-642`).
- Existing `apps/web/dist` totals 6.1 MB; largest chunks are `exceljs.min` 918 KiB (lazy via `packages/app/src/lib/xlsx/workbook.ts:45-46`), `index` 790 KiB, `AddPeopleDialog` 575 KiB, `EmojiPicker` 329 KiB, react 259 KiB. Bundle sizes are from an existing build artifact and must be re-measured after a clean production build.

### Infrastructure

- No CPU or hard memory limits on application services; several services only declare `memory.low` reservations (`docker-compose.prod.yml:726-731`). On a shared host, noisy builds or batch jobs can throttle the application.
- Redis `noeviction` at 2GB (`docker-compose.prod.yml:699-702`) is deliberate for replay durability, but a full outbox also fails presence, node registry and rate-limit writes.
- Single Postgres, single Redis, single Kafka broker RF=1, single ws-gateway and single LiveKit SFU: no HA path for latency spikes during restarts.
- TLS terminates at an external shared proxy (`Caddyfile.internal:34-50,278-280`), so HSTS/reuse tuning outside this repository is unverified.

## What is not supported by evidence

- There is no reliable Rust-vs-Go/Python latency comparison. The only genuinely usable historical data is ws-gateway pprof scaling (`docs/architecture/rust-target/mixed_fleet_and_rollback_strategy.md:400-406`) and one outbox latency measurement (`services/messaging-svc/migrations/0042_outbox_wakeup_and_backoff.sql:6`).
- No evidence that Rust compilation/profile settings are the cause: build and unit tests pass; release profile is optimized.
- No evidence that adding concurrency inside transaction-bound or ordered paths would be safe. The recommendations above preserve ordering and consistency requirements.

## Instrumentation required before claiming improvement

1. Edge and per-service p50/p95/p99 request latency by route and implementation digest.
2. DB transaction duration, advisory-lock wait, `FOR UPDATE` wait, pool wait and `pg_stat_activity` snapshots.
3. Outbox claim-to-publish lag, Kafka metadata/send latency, broker ack latency.
4. Redis command latency by command/key prefix, connection lock wait, reconnect count, `INFO memory`, sampled `ZCARD`.
5. Frontend long tasks, React render counts, `setQueryData` invocations, request URL lengths and refetch reasons.
6. Container CPU throttling, memory pressure and network retransmits.

Verification criteria for each remediation are listed in `BLISSWORK_OPTIMIZATION_ROADMAP.md`.
