# BlissWork Complete Codebase Audit

Audit date: 2026-11-30. Repository root: `/home/blisswork/projects/Bliss-Work`. Application root: `Bliss-Work/`. HEAD `59570c3c`. Audit was read-only; no production, database, deploy, or source changes were made.

## Executive verdict

The repository was structurally discovered in full (4,714 tracked files across 13 top-level areas). Deep inspection was concentrated on production configurations, all Rust workspace members, all legacy service implementations, all migrations, Redis paths, the four frontend surfaces, deployment/CI, and high-signal code identified by static scans. Locale files, generated/build artifacts, test fixtures and binary media were inventoried but not manually read line by line.

No P0 defect was confirmed. The slowness is not explained by "Rust is slow". The dominant evidence points to four causes:

1. Two deploy paths can run different implementations (six Rust defaults vs seven approved legacy exceptions; registry deploys are legacy-only). Verify the live fleet before blaming Rust.
2. Pervasive synchronous coupling: DB transactions, advisory locks and global mutexes are held across Kafka publishes, Redis calls, OAuth/JWKS fetches, FX provider calls and internal HTTP calls.
3. Kafka publishing blocks async workers and serializes large outbox batches one record per ack.
4. Frontend cache/event amplification turns ordinary updates into wide URL fetches and repeated whole-array cache rewrites.

## Scope, method and coverage

- Structural discovery: full tracked tree via `git ls-files`, directory walking and file-type counts.
- Static analysis: `git grep`/ripgrep-equivalent scans, scripts, AST-like targeted reads, manifest cross-references, compiler diagnostics.
- Runtime verification: repo-pinned Rust toolchain in Docker; existing Node scripts; no live service, DB, Redis, deploy or network production probe.
- Audit streams were non-overlapping: architecture/deploy, Rust runtime, DB/Redis, frontend, functional/security parity, dead code/cleanup. A persistent ledger was kept at `/tmp/opencode/audit_ledger.md`.

Top-level tracked inventory:

| Area | Tracked files |
|---|---:|
| `services/` (legacy + shared libraries) | 1612 |
| `packages/` (app/shared/ui) | 1027 |
| `rust-services/` | 817 |
| `apps/` (web/desktop/mobile) | 784 |
| `docs/` | 159 |
| `scripts/` | 93 |
| `loadtest/` | 85 |
| `infra/` | 83 |
| `.github/` | 11 |
| Other root files | 43 |

File-type inventory (all workspace files, including untracked/build artifacts): 780 `.ts`, 740 `.py`, 676 `.tsx`, 627 `.go`, 498 `.rs`, 447 `.json`, 357 `.js`, 193 `.sql`, 135 `.md`, 103 `.sh`, 75 `.yml`, 49 `.toml`.

## Production architecture inventory

The production stack is a single-host Docker Compose deployment (`docker-compose.prod.yml:1-10`, project `task-board-prod` at `:105`). There is no Kubernetes chart.

| Service | Language / runtime | Active state | Responsibility | Dependencies / protocol | Deployment evidence |
|---|---|---|---|---|---|
| `web-builder` | Node 22 / Vite | Host-build path; profile-gated in registry path | Builds web SPA, stamps `VITE_BUILD_SHA` | Static output to `web_dist` | `docker-compose.prod.yml:190-225`; `docker-compose.registry.yml:17-19,29-44` |
| `nginx` | nginx 1.27 | Active | Static SPA, downloads, update manifests | HTTP from Caddy | `docker-compose.prod.yml:227-257`; `infra/nginx/default.conf:38-83,139-142` |
| `caddy` | Caddy + Coraza WAF | Active | TLS edge, routing, WAF | HTTP to all services; WebSocket to ws-gateway | `docker-compose.prod.yml:259-346`; `infra/caddy/Caddyfile.internal:125-275` |
| `coturn` | coturn | Active | TURN for 1:1 media | Host network UDP 30000-49999 | `docker-compose.prod.yml:348-412` |
| `livekit` | LiveKit SFU | Active | Group calls | Host network 7880, RTC UDP 50000-50200 | `docker-compose.prod.yml:414-509`; `infra/livekit/livekit.yaml:1-34` |
| `postgres` | PostgreSQL 17 | Active | Database-per-service | TCP 5432, private network + host firewall | `docker-compose.prod.yml:512-623`; `infra/postgres/init/01-create-databases.sql:1-29` |
| `redis` | Redis 7.4 | Active | Replay outbox, presence, node registry, rate limits | Password, no TLS, `maxmemory 2gb`, `noeviction` | `docker-compose.prod.yml:625-732` |
| `kafka` | KRaft single broker | Active | Event bus | PLAINTEXT, RF=1 | `docker-compose.prod.yml:734-812` |
| `kafka-init` | Shell | Active once | Creates topics | Kafka | `infra/kafka/create-topics.sh:65-135` |
| `auth-svc` | Python/FastAPI | Active legacy exception | Auth, JWT/JWKS, sessions, donation hand-over | Postgres, Kafka; calls billing | `docker-compose.prod.yml:832-877`; `RUST_APPROVED_EXCEPTIONS.txt:7` |
| `task-svc` | Python/FastAPI | Active legacy exception | Tasks/projects/assignments | Postgres, Kafka, auth, messaging | `docker-compose.prod.yml:909-938`; exception file `:11` |
| `notification-svc` | Go | Active legacy exception | Notification fan-out | Postgres, Kafka, auth | `docker-compose.prod.yml:940-968`; exception file `:8` |
| `messaging-svc` | Go | Active legacy exception | Messages, channels, calls, media tokens | Postgres, Kafka, auth, doc-converter | `docker-compose.prod.yml:970-1020`; exception file `:6` |
| `billing-svc` | Python/FastAPI | Active legacy exception | Subscriptions, Razorpay donations, reconciliation | Postgres, Kafka, auth | `docker-compose.prod.yml:1107-1143`; exception file `:9-10` |
| `ws-gateway` | Go singleton | Active legacy exception | WebSocket hub, replay, presence, TURN credentials | Redis, Kafka, auth | `docker-compose.prod.yml:1250-1297`; exception file `:12` |
| `doc-converter` | Rust | Active default | Untrusted Office document sandbox | Internal-only network | `docker-compose.prod.yml:1022-1074`; `Makefile:461` |
| `integrations-svc` | Rust | Active default | Integrations, `/ext/*`, AEIV callbacks | Postgres, Kafka, auth | `docker-compose.prod.yml:1076-1105`; `Makefile:461` |
| `telemetry-svc` | Rust | Active default | Telemetry ingestion/query | Postgres, Kafka, auth | `docker-compose.prod.yml:1145-1172`; `Makefile:461` |
| `sticky-svc` | Rust | Active default | Desktop sticky projection state | Postgres, Kafka, auth | `docker-compose.prod.yml:1174-1213`; `Makefile:461` |
| `sticky-relay` | Rust | Active default | Desktop delivery watchdog | Kafka, sticky-svc | `docker-compose.prod.yml:1215-1248`; `Makefile:461` |
| `email-worker` | Rust | Active default | Outbound mail consumer | Kafka; calls auth/messaging/integrations | `docker-compose.prod.yml:879-907`; `Makefile:461` |
| `graph-gw` | Node | Active legacy exception | Read-composition GraphQL gateway | Calls auth/messaging | `docker-compose.prod.yml:1370-1411`; exception file `:8` |
| Observability | OTel/Prometheus/Grafana/etc. | Present but excluded from core deploy lists | Metrics/logs/traces | Loopback-bound | `docker-compose.prod.yml:1354-1369,1413-1620`; `Makefile:415-420` |

Effective Rust/legacy split: `Makefile:461-462` sets six Rust defaults (`doc-converter integrations-svc telemetry-svc sticky-svc sticky-relay email-worker`); `docs/migration/rust/RUST_APPROVED_EXCEPTIONS.txt:6-12` approves seven legacy exceptions. `Makefile:460` states registry/preloaded deploys are legacy-only. `scripts/ci/deploy-release.sh:42-43` confirms that divergence.

Non-production/conditional artifacts: `docker-compose.yml` (dev), `docker-compose.billing-staging.yml` (staging), `docker-compose.extmail.yml` (opt-in but auto-included by `Makefile:90-91`), `docker-compose.recording.yml` (disabled by `RECORDINGS_ENABLED=false`), `docker-compose.crossregion.yml` (opt-in NATS mesh), `docker-compose.registry.yml` (registry overlay), `delivery-svc` behind `[routed]` profile, and several Caddy/Compose backup files.

## Request lifecycle

Browser/desktop → origin-relative `/api/*` → shared nginx-proxy → Caddy private listener `192.168.30.200:8088` (`infra/caddy/Caddyfile.internal:34-50,114-121`) → service → Postgres/Redis/Kafka → response → React Query cache patch/invalidate → render.

Important paths:

- Chat send: client → messaging-svc → Postgres transaction (message + outbox) → Kafka `acks=all` → ws-gateway → Redis replay ZSET → WebSocket fan-out → client ack → `POST /internal/messages/delivered`. Evidence: `docs/architecture/WEBSOCKET_ARCHITECTURE.md:39-53,82-95`.
- Auth refresh: `/api/auth/*` → auth-svc → Postgres (token rotation, RLS bypass for pre-org lookup) → Redis authz sentinel/user version/org flag via `MGET` → response.
- Task discussion badges: assigned-task list → `GET /api/v1/tasks/discussions?taskIds=...` → messaging-svc → Postgres `ANY($2)` query. Evidence: `packages/shared/src/api/client.ts:1119-1126`, `services/messaging-svc/internal/api/task_discussions.go:72-88`.
- Donation checkout (legacy only): frontend → auth-svc hand-over → billing-svc Razorpay donation state machine; Rust billing lacks these routes.

Observed round-trip costs are evidence-backed in the dedicated performance report; no live latency/throughput numbers were measured because no production probe or load test was authorized.

## Findings catalog

Severity definitions follow the request. "Complexity" is S/M/L; "Risk" is regression risk. Verification is the method that would confirm a change in a safe environment.

### Confirmed performance findings

| ID | Sev | Category | Affected / exact evidence | Impact | Fix; complexity; risk; verification |
|---|---|---|---|---|---|
| PERF-01 | P1 | Architecture | Two deploy paths: `Makefile:456-469`, `scripts/ci/deploy-release.sh:42-43`; dirty tree blocks host deploy at `Makefile:732-752` | Live implementation may be Rust, legacy, or mixed; migration slowdown cannot be attributed without fleet verification | Verify live digests first, then unify rollout path; M; M; `docker compose ps`, image digest manifest, health/readiness check |
| PERF-02 | P1 | Rust/DB/Kafka | `crates/bliss-outbox-worker/src/lib.rs:219-277`; `auth-svc/src/events.rs:276-344`; `integrations-svc/src/workers.rs:176-235`; `sticky-svc/src/workers.rs:111-198`; `messaging-svc/src/outbox_poller.rs:134-250` | DB connections, `FOR UPDATE` rows and advisory locks held across broker latency; write stalls and backlog growth | Publish after claim/commit or use short claim lease + batched completion; never hold tx across broker I/O; L; H; DB lock/tx duration + outbox lag under broker slowdown |
| PERF-03 | P1 | Rust/Kafka | `crates/bliss-kafka/src/producer.rs:114-123` blocking `fetch_metadata(... retry_deadline)` in async; `:143-166` per-message `send().await`, 10s deadline at `:13` | Broker degradation blocks Tokio workers up to 10s; batches stretched by one ack RTT per record | Cache partition count asynchronously, use bounded concurrent sends/pipelines, separate metadata blocking; M; M; instrument metadata/send latency with 500-row backlog |
| PERF-04 | P1 | Rust/auth | `auth-svc/src/middleware.rs:422-440`; `auth-svc/src/authz_publish.rs:232-244` lock held across `scan()` and `publish()`; `:125-152` DB scan per flush; `:156-174` Redis set+publish | All successful mutations serialize behind one mutex plus DB/Redis round trips; billing adds SCAN/fanout | Batch/coalesce flushes, release lock before I/O, skip scan when watermark unchanged; M; M; concurrent mutation load + lock/DB/Redis timing |
| PERF-05 | P1 | Rust/auth | `auth-svc/src/password.rs:49-51,110-139`; `auth-svc/src/routes/auth.rs:137-149`; runtime has no blocking-thread cap (`auth-svc/src/main.rs:423-425`) | Login bursts can exhaust blocking threads (~64 MiB per verify) and hold DB pool connections during hashing | Add semaphore/admission control around verification, move verify outside tx, tune blocking pool; M; M; varied-IP login load, RSS, blocking threads, pool wait |
| PERF-06 | P1 | Rust/billing | `billing-svc/src/fx.rs:33-37,115-159` no single-flight; `billing-svc/src/pricing.rs:87-139`; `routes/purchases.rs:44-58,87-111` hold tx across `compute_quote()` | TTL expiry/provider outage causes concurrent 5s external calls under open DB tx | Single-flight per currency, pre-fetch/cache before tx, bounded fallback; M; M; expire cache under concurrent quotes, count provider calls |
| PERF-07 | P2 | Rust/authz | `crates/bliss-authz/src/lib.rs:121-130,444-464`; `RearmOnReject` enabled in six services | After Redis recovers, steady traffic can keep 503ing because every reject re-arms the fail-fast window | Use `ProbeAfterWindow` unless exact Python parity is contractually required; S; M; Redis blip + steady traffic test |
| PERF-08 | P2 | Rust/auth | `crates/bliss-auth/src/jwks.rs:167-190,212-243` state mutex held across retry-backed network fetch | JWKS expiry/outage serializes all token verification behind one fetch | Double-checked refresh with single-flight; release lock during network I/O; M; M; stale cache with concurrent token checks |
| PERF-09 | P2 | Redis | `crates/bliss-redis/src/lib.rs:59-65,147-169,171-188` reconnect mutex held across 250ms connect; failure clears connection | Outage creates a reconnect queue; recovery contention | Single-flight reconnect with generated connection handle; S/M; M; fault-inject Redis outage under authz load |
| PERF-10 | P2 | Rust/task | `task-svc/src/create.rs:1014-1100`, `projects.rs:574-599,994-1015`; `messaging.rs:154-165` 5s HTTP timeout | Messaging slowness holds DB tx/locks up to 5s per member lookup | Resolve external data before opening tx or use bounded pre-fetch phase; M; H; throttle messaging and measure tx duration/pool wait |
| PERF-11 | P2 | Rust/notification | `notification-svc/src/push.rs:43-44,372-394,519-554` queue 2048/4 workers, `try_send` drop, token mutex across OAuth | Bursts lose pushes; slow OAuth stalls all workers | Bounded backpressure with retry/dead-letter, refresh token under single-flight outside worker lock; M; M; enqueue >2048 and slow token endpoint |
| PERF-12 | P2 | Rust/WS | `ws-gateway/src/fanout.rs:59-63,218-226,377-409,632-675`; `gateway.rs:132-147,251-262` global hub mutex + `payload.to_vec()` per connection | Large recipient sets pause Kafka consumption and serialize live delivery | Shard hub/locks, avoid per-recipient copies, batch fanout; L; H; high-recipient load, fanout lag/lock timing |
| PERF-13 | P2 | DB/task | `task-svc/src/participants.rs:353-389`; `app.rs:617-623,652-669`; max 500 at `participants.rs:41,250-254` | Up to ~1500 sequential statements for a 500-assignee add | Batch insert with `unnest`, one clock read, one outbox insert per event set; M; M; 50/500-assignee staging test + statement counts |
| PERF-14 | P2 | DB/auth | `auth-svc/src/routes/internal.rs:374,463-499`; `audit.rs:97-137`; Python twin `services/auth-svc/app/service.py:1578-1619` | 100-event batch holds tx/org advisory lock across ~400-500 statements | Batch dedup/last-chain/clock reads, keep one append per event; M; H; 100-event batch + `EXPLAIN (ANALYZE, BUFFERS)` |
| PERF-15 | P2 | DB/auth | `auth-svc/src/service.rs:932-984`; call sites `routes/auth.rs:403-443`, `members.rs:513-523`; batch helper exists at `service.rs:277-299` | One roles query per membership | Use `roles_by_user_id` for whole result set; S; L; identity with many memberships, count queries |
| PERF-16 | P2 | Redis/auth | `services/auth-svc/app/rate_limit.py:220-239`; `rust-services/auth-svc/src/ratelimit.rs:101-139,173-190`; Lua helper at `crates/bliss-redis/src/lib.rs:385-410` | 1-3 commands/request, crash window leaves TTL-less key, mixed fleet can double allowance | Use one Lua increment+expiry, align Rust/Python semantics; M; M; Redis command trace + crash injection |
| PERF-17 | P2 | Redis/task | `services/shared/authz_version/authz_version.py:216-229`; `task-svc/app/schedule_worker.py:29,248-252,502`; `deadlines.py:49,212-221,285`; auth-svc reconcile `:137-138` | Whole-keyspace `SCAN orgsusp:*` every 1s/2s plus ~20s auth reconcile | Maintain a set/index of suspended orgs; publish deltas; M; L; instrument SCAN cursor/latency with many keys |
| PERF-18 | P2 | Frontend | `packages/shared/src/api/client.ts:1119-1126`; `routes/TasksAssignedBucket.tsx:85-90`; `queryBridge.tsx:538,729`; server parse uncapped at `messaging-svc/internal/api/task_discussions.go:72-88` | URL can reach ~74 KB; thread messages trigger repeated wide fetch; risk 414/431 and repeated DB work | Cap/paginate ids or POST body; invalidate only affected task ids; M; M; 500-2000 tasks, log URL length and refetch count |
| PERF-19 | P2 | Frontend | `packages/shared/src/ws-client/WsClient.ts:640-649`; `queryBridge.tsx:123-130,497-513,688-707`; `inboxPatch.ts:42-89` | Replay bursts perform hundreds of whole-thread/list rewrites outside invalidation coalescer | Coalesce `setQueryData`, batch replay dispatch, cap work per frame; M; M; replay 100-200 events, profile JS |
| PERF-20 | P2 | Frontend/mobile | `apps/mobile/src/hooks/useMessages.ts:31`, `useChannels.ts:53`; screens `ChatConversationScreen.tsx:154-191`, `ChannelConversationScreen.tsx:166-199` | New array each render invalidates memoized parsing/filtering; long threads get expensive on every state change | Stabilize hook output identity; keep transformations memoized on real data changes; S; L; profile keystroke with several loaded pages |
| PERF-21 | P2 | Frontend | `packages/app/src/lib/useAvailability.ts:35,39,44-66`; directory cap 5000 at `packages/shared/src/api/responseLimits.ts:20-21` | Every render builds maps/sets and filters directory 3 times; 30s poll repeats it | Memoize transforms on `users`/`data`, compute visible slice only; S; L; 5k-user fixture + React Profiler |
| PERF-22 | P2 | Infrastructure | `docker-compose.prod.yml:512-623` Postgres, `:625-732` Redis, `:734-812` single Kafka, `:1250-1297` single ws-gateway; `memory.low` reservations not limits at `:726-731`; pool budget 68/replica set in `services/auth-svc/app/db.py:21-37` | One host and one broker/gateway are SPOFs; Redis `noeviction` failure affects presence/routing/rate limits; no CPU throttle | Move stateful/hot components off host, add CPU/memory limits, re-derive pool sizes from metrics; L; H; staged capacity test + resource dashboards |
| PERF-23 | P3 | Go/DB | `services/messaging-svc/internal/store/store.go:79-90`; `notification-svc/internal/db/db.go:33-56` no `RuntimeParams`/`statement_timeout`; Rust uses 30s in `crates/bliss-db/src/config.rs:1-3,78-87` | Slow Go queries can outlive request deadlines under incidents | Set server-side `statement_timeout`; S; L; `pg_stat_activity` during fault injection |
| PERF-24 | P3 | Rust/DB/Redis | `telemetry-svc/src/activity.rs:342-407`, `beacon.rs:482-512`; `messaging-svc/src/store/calls_invites.rs:236-259`; `meeting_limits.rs:241-268`; `email-worker/src/health.rs:45-59` | Bounded N+1s, cache stampede and small blocking fs per poll; lower impact but real | Batch where bounded loops are hot; single-flight meeting limit; move heartbeat fs to blocking task if measurement warrants; S/M; L; max-size request tests |

### Confirmed functional and security findings

| ID | Sev | Category | Affected / exact evidence | Impact | Fix; complexity; risk; verification |
|---|---|---|---|---|---|
| FUNC-01 | P2 (P1 if enabled) | Migration parity | Rust still serves retired AEIV hosted donation: `rust-services/auth-svc/src/routes/billing.rs:383-399,449-483,512-543`; Python retired it at `services/auth-svc/app/routes/billing_donation.py:1-32`; Rust billing lacks modern routes in `billing-svc/src/app.rs:41-141`; frontend expects them in `billingClient.ts:209,284,296` | Enabling Rust auth/billing breaks donation checkout/verify/refund/reconcile | Keep legacy until full Razorpay/AEIV state machine is ported; L; H; mocked Razorpay + AEIV differential and route matrix |
| FUNC-02 | P2 (P1 if enabled) | Webhook parity | Python disables direct webhook by default (`services/billing-svc/app/routes/razorpay_webhook.py:81-85`, `config.py:133`); Rust always exposes it (`rust-services/billing-svc/src/app.rs:111`, `routes/webhook.rs:79-93`) and requires secret whenever Razorpay enabled (`config.rs:182-204`) | Readiness failure without secret or duplicate registered webhook if secret set | Port `RAZORPAY_DIRECT_WEBHOOK_ENABLED` and readiness semantics; M; M; flag-off/flag-on contract tests |
| FUNC-03 | P2 (P1 if enabled) | Migration parity | `rust-services/task-svc/src/create.rs:16-21` and `deferred.rs:667-672` return 501; exception at `RUST_APPROVED_EXCEPTIONS.txt:11` | Timed recurring deadlines unavailable if Rust task-svc enabled | Keep Python until time-zone resolver lands; L; H; differential recurring-task test with time zones |
| FUNC-04 | P2 | API contract | Python always emits `reason` (`services/auth-svc/app/routes/auth.py:398-419`); Rust omits it when equal to `code` (`rust-services/auth-svc/src/routes/auth.rs:225-234,272-282`) | `reused`/`expired`/`deactivated`/`unknown` responses differ; clients/tests expecting parity can break | Emit reason for all Python-shaped rejections; S; L; body-equality test against Python vectors |
| FUNC-05 | P2 | Security/session | OPEN race documented at `docs/migration/rust/R7-refresh-token-reuse-race.md:3-40`; Rust `service.rs:634-745` uses `DEFAULT now()` (transaction start) for successor `issued_at`; burst repro observed 3 successes of 8 | More than one tolerated grace sibling can be minted during a concurrent stolen-token burst; family eventually revoked | Add `replay_granted_at` under existing row lock in both Python and Rust; M; H; differential 8-way burst in both implementations |
| FUNC-06 | P2 | Deploy reliability | Rate-limiter models incompatible (`Makefile:463-467`); rollout drains at `:1021-1037`; rollback at `:1298-1320,1381-1399` does not drain | Rollback can leave mixed fleet with doubled effective rate limits | Call `rust_drain` before rollback; assert `RUST_ACTIVE`; S; M; rollout/rollback simulation |
| FUNC-07 | P2 | Tenant isolation hardening | `npm run check:migrations` fails: `services/auth-svc/migrations/0032_invite_batches.sql:29-38`, `services/messaging-svc/migrations/0046_ext_mail.sql:300-303`, `0047_ext_mail_hardening.sql:210-213` inline RLS policy; central helper at `auth-svc/migrations/0013_org_isolation.sql:57-95`; `0032` lacks `schemaname = current_schema()` at `:31` | Drift from single policy definition; historical copies lost schema guard; migration CI fails | Replace blocks with `SELECT apply_org_isolation('<table>')`; add schema-qualified guards where needed; S/M; M; re-run `npm run check:migrations` and RLS cross-schema test |
| FUNC-08 | P3 | CI | `.github/workflows/rust-services.yml:16-28` triggers on `check-rust-first.sh` but not `.test.sh`, though `:70-71` runs the self-test | Self-test changes may not trigger CI | Add test path to workflow filter; S; L; workflow trigger test |
| FUNC-09 | P2 | Migration reliability | Duplicate migration numbers: messaging `0014`, `0022`, `0029`, `0034`; task `003`, `014` (examples at `services/messaging-svc/migrations/0014_forward_link.sql`, `0014_message_features.sql`) | Migration runner ordering/ledger ambiguity across environments | Verify runner semantics, renumber with compatibility ledger if required; M; H; fresh DB migration + checksum comparison |

### Suspected / verification-required security findings

| ID | Sev | Category | Evidence | Concern | Verification |
|---|---|---|---|---|---|
| SEC-01 | P2 | WAF exposure | `infra/caddy/Caddyfile.internal:144-154` routes attachment/media/recordings before `coraza_waf` at `:156-167`; deliberate comment at `:145-147` | Upload/playback endpoints bypass OWASP CRS body rules; acceptable only if service-level auth, content-type and size validation are complete | Confirm messaging-svc attachment handlers enforce auth, tenant ownership, MIME/size limits; add WAF-equivalent checks if gaps exist |
| SEC-02 | P2 | Network exposure | `docker-compose.prod.yml:594-609` publishes Postgres on `0.0.0.0:5432`; safety depends on `infra/host/db-allowlist.sh` DOCKER-USER rule | Host firewall mistake exposes database directly | Verify live iptables/DOCKER-USER and external scan; prefer binding to private interface |
| SEC-03 | P2 | Credential handling | `Makefile:732-752` allows `DEPLOY_ALLOW_DIRTY=1`; 121 modified/69 untracked files at audit start; `.env.prod` and `keys/` are untracked, not committed | Dirty-tree override could deploy unreviewed security changes | Require clean tree or explicit reviewed artifact digest; verify deployed digest matches reviewed commit |
| SEC-04 | P3 | Redis transport | `docker-compose.prod.yml:628-643,644-703` password but no TLS; private compose network only | Accepted design with documented custom-CA blocker; residual risk if network isolation fails | Verify Redis is not published off-host and private network is enforced |

No confirmed SQL injection, command injection, user-controlled SSRF, secret logging, or missing WebSocket authorization was found in the audited paths. Secret values were not read or reported.

### Cleanup findings

| ID | Sev | Classification | Evidence | Action |
|---|---|---|---|---|
| CLEAN-01 | P3 | Safe after verification | `services/auth-svc/app/billing/donation.py:1-11` retired AEIV module; `docker-compose.prod.yml.bak.20261113053126`; `infra/caddy/Caddyfile.waf.bak.20261113053126`; `loadtest/k6/tokens.json` empty tracked blob; `loadtest/results_prodlimits/*`; `.npmrc` empty tracked file | Verify no external consumer, then remove/archive |
| CLEAN-02 | P3 | Requires architectural decision | `rust-services/auth-svc/src/donation.rs:1-25`, `routes/billing.rs:376-543`; `donation_hints.py` vs `billing_contract.py`; stale migration docs; duplicate assets/fixtures; complex functions listed in cleanup report | Owner decision: port parity vs retire; consolidate docs; deduplicate assets |
| CLEAN-03 | P3 | Must retain | `services/auth-svc/app/routes/billing_donation.py:1-36` compatibility shim; dynamic routes in `packages/app/src/App.tsx:72-96`; config-driven `Makefile:461-462`, `docker-compose.rust.d/*.yml`; `apps/mobile/ios_backup/**`; `loadtest/pprof_profiles/**`; per-service `services/shared/**` copies | Do not remove without explicit architectural change |
| CLEAN-04 | P3 | Dependency hygiene | `cargo deny check` reported 23 warnings (mostly duplicate crate versions); `npm audit` fails on invalid comparator `npm:@stackline/deepmerge@^1.1.0`; installed ESLint 6.4 cannot read `eslint.config.mjs`; `git diff --check` fails at `services/billing-svc/app/schemas.py:164` | Normalize manifest, align installed tooling to package.json, fix blank line |

## Verification results

Executed successfully:

- `bash scripts/ci/check-rust-first.sh`: OK — 13 services, 6 Rust defaults, 7 approved exceptions.
- `bash scripts/ci/check-rust-first.test.sh`: 11 passed, 0 failed.
- `cargo check --workspace --all-targets --offline`: exit 0.
- `cargo test --workspace --lib --bins --offline`: 1344 passed, 0 failed, 2 ignored across 50 suites.
- `cargo test --workspace --offline`: 1427 passed, 0 failed, 283 ignored across 131 suites.
- `cargo audit --no-fetch`: exit 0; one allowed unmaintained warning (`ttf-parser` RUSTSEC-2026-0192).
- `cargo deny check`: exit 0; 23 warnings, no errors.
- `npm run i18n:check`: OK — 8 locales, 23 namespaces, 3208 keys/plural groups.
- `npm run check:office-readers`: OK.

Executed but failed:

- `cargo fmt --all -- --check`: exit 1; formatting diffs in `auth-svc/src/service.rs` and auth-svc Postgres tests.
- `cargo clippy --workspace --all-targets --offline -- -D warnings`: exit 101; 3 lints in `auth-svc/tests/postgres/{billing.rs,common.rs,complimentary.rs}`.
- `npm run check:migrations`: 3 inlined org-isolation policy blocks (see FUNC-07).
- `git diff --check`: new blank line at `services/billing-svc/app/schemas.py:164`.
- `npm run check:migration-backcompat`: blocked — `origin/main...HEAD: no merge base`.

Blocked:

- `npm run typecheck`, `npm run lint`, `npm test`, and production frontend build: installed `node_modules` lacks `tsc`, `vitest` and `jest`; installed ESLint is 6.4.0 while root config is ESLint 9 format. No dependency installation was performed.
- Go tests: `go` is not on PATH; an offline container run of `services/shared/jwtauth` failed because modules were not cached (`proxy.golang.org` unreachable with `--network none`).
- Python tests: `pytest`, `fastapi`, `sqlalchemy`, `asyncpg`, and `aiokafka` are not installed in host Python.
- Live DB/Redis/Kafka, p50/p95/p99, CPU/memory and WebSocket profiling: no live service probe or load test was authorized.

## Benchmarks and instrumentation status

Reliable historical data is limited to:

- `loadtest/pprof_profiles/`: genuine ws-gateway Go profiles at 0/500/1500/2400 simulated connections (validated in `docs/architecture/rust-target/mixed_fleet_and_rollback_strategy.md:400-406`).
- `services/messaging-svc/migrations/0042_outbox_wakeup_and_backoff.sql:6`: dated 2026-10-23 outbox-to-Kafka baseline p50 159 ms, p95 425 ms, max 482 ms.

Everything else in `docs/architecture/rust-target/` is explicitly marked provisional and sandbox-idle. No Rust-vs-Go/Python latency comparison is available. Required instrumentation: edge and per-service p50/p95/p99, DB transaction/lock durations, outbox lag, pool utilization, Kafka publish latency, Redis command/lock latency, frontend long tasks and request waterfalls.

## Conclusion

The application has real, evidence-backed hot spots, but the first remediation step is measurement and fleet verification, not a rewrite. Fix transaction/network coupling, Kafka publish behavior, auth serialization and frontend cache amplification before considering broader service migration. Preserve the existing architecture and approved exceptions until parity gaps are closed.

Detailed evidence is split across `BLISSWORK_PERFORMANCE_ROOT_CAUSE.md`, `BLISSWORK_BUG_AND_SECURITY_AUDIT.md`, `BLISSWORK_CODE_CLEANUP_REPORT.md`, `BLISSWORK_OPTIMIZATION_ROADMAP.md`, and `BLISSWORK_AUDIT_COVERAGE.json`.
