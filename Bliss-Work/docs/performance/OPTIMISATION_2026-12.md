# Platform optimisation programme 2026-12: status, verification and open actions

## Purpose

Audience: engineers and the owner deciding what to port, deploy or approve. This is the single record of the two-phase platform optimisation programme run on 2026-12-09 (branch `Prod-Sid`, HEAD `e280d680`, working tree dirty with other sessions' uncommitted work): verdicts, the verified architecture, the four implemented changes with their measurements and rollbacks, the Phase 2 verification results, the regression matrix, corrections to Phase 1, blockers and owner decisions, the host-level findings (backups, Postgres exposure, file permissions), the non-production load-test plan and next actions.

The 137-finding register, the stale-claims register and the remediation-patch reconciliation are in [OPTIMISATION_2026-12_FINDINGS.md](OPTIMISATION_2026-12_FINDINGS.md). Earlier measurements and bottleneck history are in [PERFORMANCE_PROFILING_AND_BENCHMARKS.md](PERFORMANCE_PROFILING_AND_BENCHMARKS.md). Raw scripts and outputs (evidence, kept in place) are in `docs/optimisation-2026-12/bench/` (indexed in section 12).

## Scope and evidence labels

* **Nothing was committed, pushed, deployed or restarted. No production service, database, firewall rule, compose file or file mode was changed.** Production was touched only by read-only commands (`docker ps/inspect/port/stats/images/system df`, `ss`, `ip`, `stat`, `ls`, `systemctl list-timers`, `free`, `df`, `sha256sum -c` on existing backup files).
* Phase 1 = broad static audit plus four isolated, measured changes. Phase 2 = deeper verification of those changes, a backup/Postgres-exposure/permissions investigation (read-only, no sudo), shutdown and `pg_stat_statements` measurements, patch reconciliation, load-test plan.
* Labels: **MEASURED** (ran, number cited, isolated/synthetic unless stated) · **VERIFIED** (observed on this host, or code and DDL both read) · **REPO** (read from source) · **UNVERIFIED** (needs root, an off-host vantage point, a dev host, or a measurement) · matrix status words **COMPLETED / FAILED / BLOCKED / UNTESTED**.
* Grading rule from the brief: *no claim without a measurement; an unmeasurable improvement is an unverified optimisation.*
* The brief's GRC modules (Asset, Risk, Control, Framework, TPRM, Evidence, Incident, Change, Policy, Audit, Entity Hierarchy, Data Catalog...) **do not exist** in this repository; none of the discovery agents found source, routes, tables or migrations for them. Real modules: Tasks, Mail, Chats/Channels, Meetings (LiveKit), Members, Org, Subscription, Analytics, Activity, Notifications. The brief's Nginx/HAProxy edge is actually Caddy (section 3).
* Constraints observed: no production deploy/restart/DB/DNS/proxy/secret change; no load against production; no commit or push; no new environment files (the web build used process-environment placeholders only); other sessions' uncommitted work preserved (my edits touched only files with no prior local modification).

## 1. Verdicts

| Phase | Verdict | Reason |
|---|---|---|
| Phase 1 (audit + 4 changes) | **PARTIALLY COMPLETE** | 137 findings recorded and 4 isolated optimisations implemented and measured at micro level. Platform-wide measured improvement is **not** demonstrated and must not be claimed (0 service-level load tests; 0 production changes; 0 commits/pushes). Coverage is broad, not exhaustive: input validation and upload handling, dependency scanning, fallback (non-live) Python services, `email-worker`, telemetry analytics SQL, ext-mail/blob/egress code and the Rust services were skimmed or not reviewed. |
| Phase 2 (critical remediation + verification) | **PARTIALLY COMPLETE** | Everything that could be verified in isolation was verified; the four changes passed deeper tests with no regression. The two P0s (IN-1 backups, DB-20/IN-2 Postgres exposure) are **still open and still unverified**: they cannot be closed from inside the restrictions (root and owner approval needed). Tests passing says nothing about a production host with no demonstrable backup. This is not a pass. |

### Phase 2 task status

| Task | Status | One-line result |
|---|---|---|
| T1 Patch reconciliation | COMPLETED (analysis) | patch is at `~/archive/projects/Bliss-Work-remediation.patch`, not `~/projects/`; 529 files classified; not applicable as a whole; port by topic on a dev host; nothing ported (findings doc, section 4) |
| T2 Backup/DR | BLOCKED on root (analysis complete) | no installed schedule; backup dir unreadable; RPO 14 days (verified copy); RTO undocumented/never measured; plan + rollback written (section 9.1) |
| T3 Postgres exposure | BLOCKED on root and off-host check (analysis complete) | `0.0.0.0:5432` verified; allowlist very likely absent; no authorised host-side connector identified (section 9.2) |
| T4 `.env` / `ca.key` perms | COMPLETED (analysis); change awaiting approval | `.env` 0664 with prod secrets; `ca.key` 0664; `chmod 600` safe for both (section 9.3) |
| T5 ws-gateway shutdown | COMPLETED (measured, isolated) | worst measured 8.0 s; code bound 23 s; recommend `stop_grace_period` 30 s; IN-5 downgraded P1 to P2 (section 5.4) |
| T6 pg_stat_statements | COMPLETED (measured, isolated) | available, not loaded, needs restart; -2.3...-4.1 % TPS worst case; `track_utility=on` stores role passwords (section 5.6) |
| T7 verify four optimisations | COMPLETED | limiter fail-open/recovery, admin-login browser, connection reuse, shutdown, concurrent index build, rollback all verified; one new trap found (section 5) |
| T7 frontend dependency mismatch | COMPLETED | 176 missing / 37 wrong / 31 extra (section 5.7) |
| T8 regression testing | PARTIAL | section 6 |
| T9 load-test plan | COMPLETED (plan) | blocked on an owner-named non-production host; no run (section 10) |

## 2. Scorecard (14 acceptance criteria, evidence-graded)

Grades: **MEASURED** (before/after number, isolated), **UNVERIFIED** (change exists, effect not measured), **NONE** (nothing done).

| # | Criterion | Grade | Evidence |
|---|---|---|---|
| 1 | API response times | NONE at service level; MEASURED for one internal query | audit last-row query 171-267 ms to 0.13 ms (synthetic 1M rows); no endpoint p50/p95/p99 measured |
| 2 | Frontend loading speed | MEASURED (payload) / UNVERIFIED (speed) | entry JS -20.2 % raw, -16.7 % gzip, CSS -1.3 %; no LCP/TTI/INP/CLS run |
| 3 | Database query efficiency | MEASURED (synthetic) | DB-1 plan Parallel Seq Scan to Index Scan; about 1,500x on 1M rows; not applied to prod |
| 4 | CPU utilisation | NONE | idle baseline only (about 4.4 GiB RSS, <= 4.5 % of a core per busy app container) |
| 5 | RAM utilisation | NONE | ClamAV about 950 MiB identified as reclaimable (IN-10), not changed |
| 6 | Database connection efficiency | NONE | pool arithmetic about 140-160 of 1000; not a constraint |
| 7 | Redis efficiency | NONE | findings only (RD-1..RD-6); one reliability bound (PY-1) |
| 8 | Kafka processing | NONE | findings only (KF-1..KF-9); MaxWait work from 2026-12-07 confirmed present |
| 9 | Concurrent user handling | NONE | no load tests; GO-7 reduces connection churn in a micro-benchmark (72 to 16) |
| 10 | System reliability | MEASURED (one mechanism) | limiter stall bound: unbounded to 0.25 s. P0s IN-1/DB-20 open |
| 11 | Error recovery | NONE (limiter recovery verified at ASGI level in Phase 2) | other recovery tests not run |
| 12 | Scalability | NONE | no capacity numbers produced; earlier multi-process results are historical and uncommitted |
| 13 | Security | No regression; no improvement implemented | 2 P0 + 31 P1 findings, mostly host actions |
| 14 | Maintainability | UNVERIFIED | stale-claim registers produced; no refactor; 137-item register with IDs |

| Metric | Value |
|---|---|
| Findings recorded | 137 (P0 2, P1 31, P2 62, P3 42), IN-5 re-graded P1 to P2 in Phase 2 |
| Findings implemented | 4 (one partially: PY-1) |
| Implemented and measured | 4 of 4 (micro-level, isolated) |
| Service-level load tests run | 0 |
| Production changes / commits / pushes | 0 / 0 / 0 |

What would change the verdict: (1) a non-production host with pinned resources and a load generator (section 10); (2) owner approval for the host/compose items in section 8, starting with backups; (3) a browser run (Lighthouse/Playwright) of the built bundle for LCP/INP/CLS.

**Deployment recommendation:** do **not** push these changes to `Prod-Sid` as-is. Push = deploy, single tag, and the working tree contains other sessions' uncommitted work (billing-svc decommission, auth/task capacity changes). If deployed: ship through the release process, create `audit_log_org_seq_desc` out of band with `CONCURRENTLY` first and verify `indisvalid` (section 5.5), run the browser check for `/admin/login`, keep the section 4 rollbacks at hand. Pushing any workflow change to `Prod-Sid` is itself the existing auto-deploy hazard.

## 3. Verified architecture (code over documents)

```
Internet
  -> shared nginx-proxy 192.168.30.2   (outside this repo: TLS, Let's Encrypt cert, HSTS)
     -> Caddy (caddy-waf: xcaddy + Coraza + OWASP CRS, paranoia 1, SecRuleEngine On) 192.168.30.200:8088, plain http
          /ws, /presence*, /turn-credentials   -> ws-gateway:8080 (Go, singleton)
          /livekit/*                           -> LiveKit :7880 (host network)  [SFU media, not via ws-gateway]
          /api/auth|tasks|notifications|messaging|integrations|telemetry|sticky/* -> service ports 8001..8008
          /graphql                             -> graph-gw:8007 (Node/tsx)
          /ext/*                               -> integrations-svc
          /.well-known/jwks.json, AEIV webhook -> auth-svc (webhook body cap 1 MB)
          /api/billing/*                       -> 404 tombstone
          */internal/*, */metrics, docs        -> 404 at the edge
          everything else                      -> nginx:80 (static origin: SPA from web_dist volume, /downloads)
```

* HAProxy: not present (two documents only). nginx inside the stack is only an internal static origin. Caddy 80/443 are vestigial (Caddy has never stored a certificate; ACME fails on every start).
* WAF bypassed (terminal routes before `coraza_waf`) for `/ws`, `/livekit`, `/downloads`, messaging attachments/media/recordings.
* Upstream policy: dynamic-A upstreams (`refresh 10s`), `least_conn`, `lb_retries 2`, `lb_try_duration 5s`, passive `max_fails 2 / fail_duration 30s`. No per-route timeouts or transport tuning (IN-11).
* Mounted Caddy file is `infra/caddy/Caddyfile.internal` (not `Caddyfile`, `.waf`, `.proposed`). Marketing site is served by Caddy from bind `/home/ubuntu/BlissWork/Bliss-Website/dist`.
* Networks: `task-board-prod_taskboard` (bridge 172.20.0.0/16, all services), `task-board-prod_converter` (internal=true), `task-board-prod_extmail-scan` (clamav + messaging-svc); coturn and livekit are `network_mode: host`. Host-published ports: Caddy 80/443/443udp/8088 (LAN IP), **Postgres 0.0.0.0:5432**, host-net coturn (3478, 30000-49999/udp, 9641) and livekit (7880, 7881, 50000-50200/udp, 7882).

### Services

| Service | Language | Live in prod | Replicas | Role |
|---|---|---|---|---|
| auth-svc | Python (FastAPI/uvicorn) | yes | 2 | identity, orgs, sessions, MFA, directory, admin, AEIV webhook, audit log (hash chain), authz publisher |
| task-svc | Python | yes | 2 | tasks, projects, schedules/deadlines, analytics, availability |
| messaging-svc | Go (chi, pgx) | yes | 2 | DMs, channels, threads, mail, calls/meetings, attachments; busiest (~160 routes) |
| notification-svc | Go | yes | 2 | Kafka to notifications table to outbox; REST list/read; FCM push |
| ws-gateway | Go | yes | **1 (singleton by design)** | WebSocket hub, Kafka fan-out, Redis replay outbox, presence |
| graph-gw | Node (tsx) | yes | 2 | GraphQL gateway |
| integrations-svc, telemetry-svc, sticky-svc, sticky-relay, email-worker, doc-converter | **Rust** (`.deploy/rust-active`) | yes | 2 / 2 / 2 / 1 / 1 / 1 | OAuth + mail sync; activity ingest + rollups; sticky pins; sticky relay; email; document conversion |
| billing-svc | Python | still running; decommission pending in tree (uncommitted) | 2 | legacy empty credit service |
| delivery-svc, region-bridge (+NATS), livekit-egress | Go | not running (profiles `routed`, `crossregion`, `recording`) | - | alternative fan-out, cross-region bridge, recording |
| Postgres 17 | - | yes | 1 | nine databases, one role per service, RLS everywhere |
| Redis 7.4 | - | yes | 1 | authz versions (hard dependency), rate limits, replay outbox, presence, captcha |
| Kafka 3.9 (KRaft) | - | yes | 1 broker, RF=1 | 12 topics (+DLQs); transactional outbox in every producer |
| coturn, LiveKit, ClamAV | - | yes | 1 | TURN, SFU, malware scan (only used by external mail, which is OFF) |
| Observability stack (otel, prometheus, alertmanager, grafana, loki, tempo, exporters, cadvisor) | - | **not running** | - | - |

32 containers were running (28 prod containers + 4 non-prod: `bliss-itest-{kafka,pg,redis}`, `test-pg`). Python source for the six Rust-active services is only the fallback image path; a Rust port also exists for auth/task/messaging/notification/ws-gateway but is not what runs. Compose layout: `docker-compose.yml` (dev) + `docker-compose.prod.yml` + `docker-compose.rust.d/*.yml` (10 per-service overrides layered by `make prod-deploy`); the compose consolidation to 2 files is documented elsewhere.

### Data stores

* **Postgres**: single instance, `max_connections=1000`, `shared_buffers=1536MB`, `effective_cache_size=4GB`, `work_mem=16MB`, `maintenance_work_mem=512MB`, `random_page_cost=1.1`, `max_wal_size=4GB`, `ssl=on`; nine databases (auth, task, messaging, notification, email, telemetry, integrations, sticky, billing). RLS (`FORCE ROW LEVEL SECURITY`, `app.org_id` per transaction) on nearly all org-scoped tables. Pools 5+5 per Python process, 10/2 per Go replica: roughly 140-160 backends; connection count is not the constraint. No pgbouncer, no `pg_stat_statements`, no slow-query log. Partitioned only: `inbox_items` (HASH 64) and `activity_events` (RANGE daily). Next free migration numbers: auth 0045, task 022, messaging 0053, telemetry 0016, integrations 0024, sticky 007, email-worker 0006, notification 009, billing 0014 (deferred in `migrations-deferred/`).
* **Redis**: `appendonly yes`, `requirepass`, **no maxmemory** (removed by the owner 2026-12-05; CI forbids re-adding).
* **Kafka**: single KRaft broker, RF=1, 12 partitions per topic, `retention.bytes` 512 MiB/partition (about 55 GiB theoretical ceiling on 141 GiB free), auto-create off; producers `acks=all`, idempotent (Python) / `RequireAll` (Go); no compression anywhere.

### Principal flows

| Flow | Path | Sync/async |
|---|---|---|
| Login / refresh | web, Caddy, auth-svc (Argon2id m=19456,t=2,p=1), Postgres (+Redis limits/authz) | sync |
| Every authenticated request | JWT verify + one Redis `MGET` of authz keys (`AuthzGuard`, every role) + per-IP and per-user limiters | sync; Redis hard dependency for writes |
| Realtime | web, ws-gateway WebSocket; services write outbox, Kafka, ws-gateway consumer (one group per node, all partitions of 5 topics), sockets; Redis replay buffer 24 h | async |
| Message send | messaging-svc tx (row lock, seq, insert, outbox), Kafka, ws-gateway + notification-svc | sync write, async fan-out |
| Task create | task-svc, HTTP to messaging-svc inside the DB transaction (PY-3), outbox, Kafka, notification/sticky/messaging consumers | mixed |
| Meetings | web to LiveKit SFU directly (host network); signalling/call state via messaging-svc | sync + async |
| Notifications | Kafka, notification-svc (one tx per <= 200-message batch, per-member rows), outbox, Kafka, ws-gateway; FCM via 4 workers | async |

### Frontend

React 19 SPA (`apps/web` shell + `packages/app` + `packages/ui` + `packages/shared`), Vite 6, React Router 7, TanStack Query (staleTime 10 s, invalidations coalesced 250 ms), Zustand session store, one `WsClient` (access token in the WS URL: FE-5), zod validation of every response. About 30 `/app/*` routes lazy; admin routes were eager before FE-1. Desktop (Electron) and mobile (Expo) shells share `packages/app`. First-load JS+CSS about 1.33 MB raw / 371 KB gzip (2026-12-08 dist, before FE-1); `dist` 6.2 MB across 336 files; no web fonts, no source maps.

### Deploy and runtime facts that shape every optimisation

* `make prod-deploy` is single-tag and **a push to `Prod-Sid` auto-deploys**; per-service Rust/legacy fallback via `.deploy/rust-active`. The web bundle is built **on the prod host** from the live working tree by the one-shot `web-builder` (IN-20).
* Only `doc-converter` has container resource limits (1.25 GiB, 2 CPU, 256 pids); other services' memory reservations are inert (IN-8). The owner removed caps deliberately (2026-11-26, 2026-12-05).
* The prod VM is the only host and has been powered off twice by the hypervisor after heavy parallel work (ballooned RAM, no swap): all verification here ran one container job at a time with a MemAvailable >= 10 GiB guard.
* Host `/tmp` is a 19 GB RAM-backed tmpfs (4.9 GB used when sampled); contents belong to other sessions: do not delete blind.

### Live baseline (idle, single sample, 2026-12-09 about 07:15 UTC)

`docker stats --no-stream` plus `docker inspect`; load average 1.34/1.55/2.21 on 32 vCPU; 25.5 GB RAM (docker reports 26.6 GB), no swap; `/` 290G, 149G used (52 %), 141 G free; Docker 29.1.3. **Idle, not a load baseline.** All prod containers: RestartCount 0, OOMKilled false, restart policy `unless-stopped` (kafka-init `no`); 28/28 healthy. Containers "Up 19h" were recreated 2026-12-08 about 12:00 by the e280d680 deploy.

| Container | CPU % | MEM used | Log cap |
|---|---|---|---|
| postgres-1 | 2.49 | 386.5 MiB | none |
| redis-1 | 0.83 | 12.6 MiB | none |
| kafka-1 | 3.9-4.5 | 1.088 GiB | none |
| caddy-1 | 0.26 | 97.6 MiB | 10m x3 |
| nginx-1 | 0.00 | 26.9 MiB | 10m x3 |
| clamav-1 | 0.01 | **950.8 MiB** | none |
| coturn-1 / livekit-1 | 0.20 / 0.25 | 28.6 / 29.5 MiB | none |
| auth-svc-1 / -2 | 1.3-1.5 (spike 15.9) | 144 / 138 MiB | 10m x3 |
| task-svc-1 / -2 | 2.0 | 134 / 139 MiB | 10m x3 |
| notification-svc-1 / -2 | 0.8 / 1.6 | 13 / 23 MiB | 10m x3 |
| messaging-svc-1 / -2 | 0.2 | 15.7 / 16.6 MiB | 10m x3 |
| integrations-svc-1 / -2 (Rust) | 4.1 / 4.5 | 15.5 / 16.7 MiB | 10m x3 |
| telemetry-svc-1 / -2 (Rust) | 4.0 / 4.3 | 19.4 / 23 MiB | 10m x3 |
| sticky-svc-1 / -2 (Rust) | 0.2 | 15.6 / 22.3 MiB | 10m x3 |
| sticky-relay-1 / email-worker-1 (Rust) | 0.9 / 2.2 | 7.1 / 13.6 MiB | 10m x3 |
| doc-converter-1 (Rust) | 0.0 | 1.1 MiB / 1.25 GiB limit | 10m x3 |
| ws-gateway-1 (Go) | 1.3 | 19.7 MiB | 10m x3 |
| graph-gw-1 / -2 (Node) | 0.5 / 3.9-4.5 | 102 / 145 MiB | 10m x3 |

Sum of prod container RSS about 4.4 GiB (Kafka 1.09, ClamAV 0.95, Postgres 0.39, every app container < 150 MiB). Host `used` 12 GB / `shared` 5.3 GB / buff-cache 12.9 GB: the gap is host processes (the 19G `/tmp` tmpfs with 4.9G used, two JVMs 1.15 GB and 0.41 GB RSS, transient `docker run` test containers from other sessions), not prod containers. Docker disk: images 16.9 GB (24), volumes 862 / 56.95 GB (52.4 GB reclaimable, 16 active), build cache 14.6 GB (422 entries); prod data volumes small: kafkadata 3.7 GB, pgdata 452 MB. Healthchecks (compose overrides Dockerfile): app services 10s/5s, start_period 20s, retries 20; kafka 10s/10s/r30; postgres 10s/5s/r20. Postgres connection counts, Redis memory and Kafka consumer lag were **not obtainable** (no read access, no exporters).

### Documentation drift found

Compose header comments still describe `max_connections=200`, 8 cores, "Postgres 6144M limit", "Redis 2gb KEPT"; real values are 1000 / 32 vCPU / no limit / no maxmemory (DB-21, IN-14). `docs/operations/memory-reservations.md` says reservations are not applied (they are, but inert: IN-8). `BLISSWORK_RESOURCE_EFFICIENCY_REPORT.md`, cited elsewhere, does not exist. `vite.config.ts` comments say the entry chunk is about 239 kB (it was 877 kB before FE-1, 700 kB after). `docs/PERFORMANCE_REMEDIATION_STATUS.md` F-03 ("messaging-svc has 1.00 CPU/384M limit") is stale. More in the findings document, section 3.

## 4. Implemented changes

Four changes; all uncommitted, undeployed, made only in files with no prior local modification (so `git checkout -- <file>` restores the original for modified files; new files are deleted). Revert commands assume nobody has since edited those files.

### 4.1 PY-1 (partial): bound the slowapi limiter's Redis calls (auth-svc, task-svc)

* Files: `services/task-svc/app/rate_limit.py`, `services/auth-svc/app/rate_limit.py` (modified); `services/task-svc/tests/test_rate_limit_stall.py`, `services/auth-svc/tests/test_rate_limit_stall.py` (new).
* Original: `Limiter(storage_uri=redis..., swallow_errors=True)` with no socket timeouts. slowapi's limiter is synchronous and runs on the event loop; redis-py's default `socket_timeout` is `None`. A Redis that accepts TCP but stops answering blocks the loop, so the whole replica freezes for every request.
* Now: `storage_options={"socket_timeout": 0.25, "socket_connect_timeout": 0.25}` (same 0.25 s used elsewhere in these services). The timeout error is swallowed by the existing `swallow_errors=True`: fail-open, bounded to 250 ms.
* Not done (owner decision): disabling `headers_enabled` (removes 2 of 3 Redis round trips per request) changes the `X-RateLimit-*` headers that Rust parity code/docs reference (API-visible); replacing the sync limiter with an async one (as `SensitiveRateLimitMiddleware` already is) is the proper fix.
* **Measured:** [bench/stall_limiter.py](../optimisation-2026-12/bench/stall_limiter.py) against a loopback socket that never replies: before, still blocked at the 4 s harness cap (unbounded); after, **254 ms**. Normal-path latency unchanged, not measured.
* Tests: 2 new tests x 2 services pass; task-svc unit suite 334 passed; auth-svc unit suite 1109 passed (sandbox runner, network-isolated Postgres + Redis); targeted overload/bulkhead/middleware suites pass. Integration (testcontainers) tests need the Docker socket and were not run.
* Behaviour change: a limiter call slower than 250 ms now fails open (request allowed; per-IP limit momentarily unenforced) instead of making the request wait. Dead Redis was already fail-open. Phase 2 verified this end to end (section 5.1).
* **Rollback:** `git checkout -- services/task-svc/app/rate_limit.py services/auth-svc/app/rate_limit.py`; delete the two `test_rate_limit_stall.py` files.

### 4.2 FE-1: lazy-load the Admin Panel routes (`packages/app/src/App.tsx`; web, desktop and mobile share `packages/app`)

* Original: `AdminLogin` and `AdminDashboard` were static imports, so every admin section (about 245 KB of source across 12 modules) and `adminTheme.css` were in the entry chunk downloaded and parsed by every visitor including signed-out ones (the file header says "everything behind login is lazy"; these two were missed).
* Now: both routes use the existing `lazyRoute(() => import(...), "Name")` helper (timeout, stale-chunk reload recovery). Same routes, same components.
* **Measured** (two production-mode Vite builds of the same scratch tree, one edit apart; Vite 6.4.5, about 20 s each; `react-router-dom` 7.18.4 cached copy vs manifest ^7.18.7, same in both; placeholder `VITE_*` URLs on the command line):

| Chunk (eager for every visitor) | Before | After | Delta |
|---|---|---|---|
| entry `index-*.js`, raw | 876,853 B | 699,660 B | -177,193 B (**-20.2 %**) |
| entry `index-*.js`, gzip -9 | 248,134 B | 206,615 B | -41,519 B (**-16.7 %**) |
| `index-*.css` raw / gzip | 131,695 / 21,020 B | 129,952 / 20,642 B | -1,743 / -378 B |

  New lazy chunks fetched only on `/admin/*`: AdminDashboard 159.9 kB (39.3 kB gzip), AdminLogin 5.7 kB, superAdminAuth 2.0 kB. Payload only; LCP/TTI not measured.
* Tests: `tsc --noEmit` (4 errors in Phase 1, all from one test file importing `apps/desktop`, absent in the scratch tree; 0 errors on the lockfile-exact tree in Phase 2); vitest for `AdminLogin`, `AdminDashboard`, `lazyRoute`, `SessionBootstrap`: 37 passed (4 files). Browser-tested in Phase 2 (section 5.2).
* `SessionBootstrap` already special-cases `/admin`, so no ordering dependence; admin auth gating lives inside `AdminDashboard` (re-checks the token on mount). First admin visit shows the blank route fallback during the chunk fetch.
* **Rollback:** `git checkout -- packages/app/src/App.tsx`.

### 4.3 GO-7: connection reuse for busy internal/FCM HTTP clients

* Files: new `services/ws-gateway/internal/httpx/httpx.go`, `httpx_test.go`; modified `services/ws-gateway/internal/delivery/delivery.go`, `internal/hydrate/hydrate.go`, `internal/blocklist/blocklist.go`, `services/notification-svc/internal/push/fcm.go`.
* Original: `&http.Client{Timeout: ...}` with nil Transport uses `http.DefaultTransport` (`MaxIdleConnsPerHost = 2`). Under concurrent calls to one host (8-way ack flushes, hydrate during reconnect storms, 4 FCM workers) every connection beyond 2 is closed after use: new TCP (and TLS for FCM) per request.
* Now: private transport cloned from the default (proxy/dial/TLS settings unchanged) with `MaxIdleConnsPerHost` 32 (ws-gateway; same as the existing `internal/push` client) / 16 (FCM), `IdleConnTimeout` 90 s. Timeouts unchanged.
* **Measured:** `httptest` server counting TCP connections for 5 rounds x 16 concurrent requests: **default 72 vs tuned 16**. Effect on production latency/TIME_WAIT not measured.
* Tests: `gofmt`, `go build ./...`, `go vet`, full `go test ./...` for both modules in the project's pinned Go image (`golang:1.26-alpine@sha256:3ad57304...`, offline module cache) all pass (ws-gateway `wsticket` once repo-level `contracts/` is mounted). `gofmt -l` lists 6 pre-existing unformatted ws-gateway files (`server/conn.go`, `server/server.go`, `server/wsticket_e2e_test.go`, `signal/signal.go`, `wsticket/envelope_test.go`, `cmd/ws-gateway/main.go`); none touched.
* Risk very low: idle connections to messaging-svc (<= 32) and FCM (<= 16) live up to 90 s; a server-restarted peer yields one stale-connection retry; ack POSTs already retry 3x with jitter. No endpoint/header/auth change.
* **Rollback:** `git checkout -- services/ws-gateway/internal/{delivery/delivery,hydrate/hydrate,blocklist/blocklist}.go services/notification-svc/internal/push/fcm.go`; delete `services/ws-gateway/internal/httpx/`.

### 4.4 DB-1: index for the audit hash-chain last-row lookup (auth-svc migration 0045)

* Files: new `services/auth-svc/migrations/0045_audit_log_last_row_index.sql`, `services/auth-svc/rollback/0045_audit_log_last_row_index_down.sql`, `services/auth-svc/tests/integration/test_audit_last_row_index.py`.
* Original: each audit write runs `SELECT seq, entry_hash FROM audit_log WHERE org_id = $1 ORDER BY seq DESC NULLS LAST, id DESC LIMIT 1` twice (app `service.py:1658-1668` + trigger `audit_log_chain_guard`, migration 0031) under the per-org advisory lock. The only seq index is partial and ascending (`audit_log_org_seq (org_id, seq) WHERE seq IS NOT NULL`), so the planner read the whole table and top-1 sorted; cost grows with audit history, which is never pruned.
* Now: `CREATE INDEX IF NOT EXISTS audit_log_org_seq_desc ON audit_log (org_id, seq DESC NULLS LAST, id DESC)`; no code or trigger change (ordering matches exactly).
* **Measured** ([bench/audit_idx_bench.sh](../optimisation-2026-12/bench/audit_idx_bench.sh), output [bench/audit_idx_bench.out](../optimisation-2026-12/bench/audit_idx_bench.out)): disposable PG 17 on an internal Docker network, tmpfs data, `fsync=off`; table shaped like `audit_log` with its three existing indexes; one org with 1,000,000 chained rows plus 40 orgs x 5,000 rows.

| | Before | After (`audit_log_org_seq_desc`) |
|---|---|---|
| Plan | Parallel Seq Scan of the whole table + top-N sort | Index Scan, 4 buffers |
| Execution time, 5 runs | 266.8, 210.5, 170.7, 175.0, 197.1 ms (median about 197 ms, 171-267) | 0.148, 0.123, 0.131, 0.116, 0.134 ms (0.12-0.15) |
| Index size | - | 67 MB per 1M rows (heap 242 MB) |
| Bulk insert of 100k rows (3 trials each) | 2.28, 2.12, 2.21 s | 2.81, 2.57, 2.89 s (about +25 %, 5-6 us/row) |

  Caveats: synthetic; the trigger was not installed in the benchmark (identical query text); cache state differs from production; real table size unknown (prod DB reads denied). The write-cost figure is a bulk insert, an upper bound on single-write cost.
* Tests: new integration test (index definition, plan has the index and no `Sort`, migration idempotent, rollback drops it, re-apply works) + existing audit-integrity suite (hash chain, privilege separation, archive) against the real migration chain incl. 0045: **23 passed** (3 new + 20 existing).
* **Deploy hazard:** auth-svc applies migrations at boot in one transaction, so 0045 is a plain `CREATE INDEX` taking a SHARE lock on `audit_log` for the build (writes wait). On a large production table create it out of band first with `CREATE INDEX CONCURRENTLY IF NOT EXISTS ...` (exact statement in the migration header) as the table owner (if `provision-audit-roles.sql` has been run, `audit_log` is owned by the audit role; unknown on prod). Pushing to `Prod-Sid` auto-deploys: do not push without that plan. See the invalid-index trap in section 5.5.
* **Rollback:** run `rollback/0045_audit_log_last_row_index_down.sql` (drops the index and its ledger row); on a large table use `DROP INDEX CONCURRENTLY` out of band.

### 4.5 Phase 1 verification summary

| Suite | Result |
|---|---|
| task-svc unit (`-m "not integration"`) | 334 passed |
| auth-svc unit (`-m "not integration"`) | 1109 passed |
| auth-svc integration, audit set (real Postgres via sandbox) | 23 passed |
| ws-gateway / notification-svc `go test ./...` | all packages ok |
| packages/app vitest (admin/lazyRoute/bootstrap) | 37 passed |
| Not run | whole-repo frontend suite, Playwright/e2e, API contract tests, Docker-socket integration tests, Rust tests, migration tests against a copy of production data, browser checks |

Side effects: pulled `golang:1.26-alpine@sha256:3ad57304...` (about 250 MB, the project's pinned builder digest); about 28 MB scratch files; disposable benchmark containers/networks removed on exit; no Docker volumes created; the existing `bw-ws-gm` Go module cache was mounted (may have had build metadata updated).

## 5. Phase 2 verification results

All checks ran in disposable containers, a scratch tree under `~/.cache`, or the network-isolated Python sandbox. Single runs unless stated; synthetic; not production figures.

### 5.1 PY-1 limiter: ASGI-level failure and recovery (COMPLETED, both services)

A real FastAPI app with `SlowAPIMiddleware`, `default_limits=["3/minute"]`, `headers_enabled=True`, `swallow_errors=True`, `storage_options` copied from the service, and a **freezable TCP proxy** in front of a real Redis.

| Phase | Result |
|---|---|
| healthy | requests 1-3 -> 200, request 4 -> **429** (limiter really enforces) |
| Redis frozen (proxy swallows traffic, TCP stays open: the dangerous case) | **every request 200 in < 2 s** (fail-open, bounded) |
| thawed | limits **return** within 10 s: again 200, 200, 200, 429 |

Test: `services/{task-svc,auth-svc}/tests/test_rate_limit_stall.py::test_requests_fail_open_quickly_while_redis_is_frozen_and_limits_return_after_recovery` (skips without `AUTHZ_TEST_REDIS_URL`; the sandbox provides it so it ran); about 1.5 s per service; 3 tests pass per file. Not shown: an inbound request storm during a stall (each request can still pay up to 0.25 s on the loop because slowapi is synchronous; the residual PY-1 item) and behaviour with production Redis password/TLS settings. The Phase 1 caveat "end-to-end ASGI path not exercised" is closed.

### 5.2 FE-1 admin login: Chromium browser test (COMPLETED)

Real Chromium 131 (Playwright `chromium_headless_shell` 1148, `playwright-core@1.49.1`), lockfile-exact build (section 5.7), small static server with SPA fallback, API origin stubbed with Playwright routes. Script [bench/admin_login_browser.mjs](../optimisation-2026-12/bench/admin_login_browser.mjs) (`node admin_login_browser.mjs <distDir> <label>`); raw `bench/admin_login_browser.{before,after}.out`. The host lacked five system libraries for Chromium and there is no sudo, so the `.deb`s were extracted into a private directory under `~/.cache` (no system change) with `LD_LIBRARY_PATH`.

| Path | Build | Final URL | Form inputs | JS files requested | Admin chunk | Console errors |
|---|---|---|---|---|---|---|
| `/admin/login` | before | `/admin/login` | 2 | 3 | no (in entry) | 0 |
| `/admin/login` | after | `/admin/login` (heading "BlissWork Admin Panel", Email, Password, Log in) | 2 | 6 | yes (lazy) | 0 |
| `/admin/dashboard/x` (deep link, signed out) | before | to `/admin/login` | 2 | 3 | no | 0 |
| `/admin/dashboard/x` | after | to `/admin/login` | 2 | **29** | yes | 0 |
| `/` (signed out) | before | to `/login?redirect=%2Fapp` | 3 | 3 | no | 2 (stubbed 401s) |
| `/` (signed out) | after | to `/login?redirect=%2Fapp` | 3 | 3 | **no** | 1 (stubbed 401) |

* Works: the admin form renders from the lazy chunk, the deep link redirects to login as before, a normal signed-out visit downloads **no** admin chunk.
* **Trade-off (new):** a signed-out deep link to an admin dashboard route now downloads the whole dashboard chunk graph (29 JS requests) before redirecting, because the route component loads before the auth guard runs; on loopback +0.7 s (308 to 1044 ms, single run). Costs super-admins only. Fix idea (not done): guard before the lazy import.
* Console errors on `/` are the stubbed `/auth/refresh` 401s.
* Entry payload on lockfile-exact deps: JS 883,284 to **706,079 B raw (-20.1 %)**; gzip-9 250,909 to **209,158 B (-16.6 %)** (agrees with Phase 1 within 0.1 pp). Not measured: LCP/INP/CLS, real network, mobile/desktop shells.

### 5.3 GO-7 connection reuse (mechanism verified)

Phase 1 micro-benchmark 72 vs 16 connections. Phase 2: `go vet ./...` + `go test -count=1 ./...` in ws-gateway (all ok incl. `internal/httpx`, `delivery`, `hydrate`, `blocklist`) and notification-svc (all ok, `push` 1.17 s), pinned image, offline. `-race` **BLOCKED** (offline pinned image has no C compiler; needs `gcc`/`musl-dev` or a normal Go toolchain). Reuse against a real upstream, soak and production load: UNTESTED.

### 5.4 Shutdown measurements (T5 and T7.4)

No shutdown code was changed; these verify Phase 1's shutdown concerns. All in disposable, network-isolated (`--internal`) stacks: throw-away Redis, single-node Kafka 3.9, Postgres 17.

**ws-gateway** (`services/ws-gateway/cmd/ws-gateway/main.go`). SIGTERM sequence and code bounds:

| Step | Behaviour | Bound |
|---|---|---|
| 1 | SIGTERM cancels the root context; Kafka consumer begins leaving its group concurrently | - |
| 2 | `GracefulShutdown`: closes every websocket with a close frame | 8 s budget |
| 3 | wait for the consumer goroutine to finish leaving | <= 5 s |
| 4 | `httpServer.Shutdown` | <= 10 s |
| 5 | deferred tracing shutdown | <= 5 s |

Code worst case **23 s (+5 s tracing = 28 s)**; ws-gateway has **no `stop_grace_period`** in `docker-compose.prod.yml` (the only one in the file, line 1531, is graph-gw's 20 s), so Docker's 10 s default applies.

Harness: new opt-in `services/ws-gateway/internal/server/shutdown_timing_test.go` (`WS_GATEWAY_SHUTDOWN_TIMING=1` plus broker/Redis env; skipped by default; gofmt-clean), driven by [bench/shutdown_timing.sh](../optimisation-2026-12/bench/shutdown_timing.sh) (`shutdown_timing.sh [sizes, e.g. 100,1000,5000]`, env `MIN_AVAIL_KB` default 10485760). It replays the `main.go` SIGTERM sequence against real websocket clients, Redis and Kafka. Raw: [bench/shutdown_timing_1000_5000.out](../optimisation-2026-12/bench/shutdown_timing_1000_5000.out), [bench/shutdown_timing_redis_hang.out](../optimisation-2026-12/bench/shutdown_timing_redis_hang.out).

| Scenario | Socket drain | Consumer left by | Total |
|---|---|---|---|
| 100 responsive | 32 ms | 574 ms | 574 ms |
| 1000 responsive | 84-114 ms | about 447-478 ms | about 450-480 ms |
| 5000 responsive | 324 ms | 324 ms | 324 ms |
| 100 or 1000, 10 % never read | about 5.01 s | 5.01 s | 5.01 s |
| 100 or 1000, all never read | about 5.02-5.08 s | 5.02-5.08 s | 5.02-5.08 s |
| 1000 responsive, **Redis hangs at SIGTERM** | 8.001 s (budget hit; hub count 0 afterwards) | 8.0 s | **8.001 s** |
| 1000 never-read, **Redis hangs at SIGTERM** | 8 s | 8 s | **8 s** |

* The 5 s plateau is the `coder/websocket` close-handshake timeout (a peer that never reads makes `Close` wait about 5 s); bounded, does not grow with connection count (closes run concurrently). When Redis stops answering the 8 s `GracefulShutdown` budget ends the drain; all sockets were still removed (hub reported 0 registered connections after every scenario).
* Signal wiring itself is verified by reading the code, not by test (a literal SIGTERM to the real binary was not sent: it needs its full dependency set).
* **Not tested:** a hung Kafka broker at SIGTERM (consumer-leave path would run to its 5 s cap), real WAN peers with loss or half-open sockets, production's 72 partitions and fan-out under load, combined Redis+Kafka hang.
* Result: **measured <= 8.0 s; code bound 23 s**; margin to the 10 s default is only 2 s in the worst measured case.

**notification-svc** black-box test of the real built binary ([bench/notification_shutdown.sh](../optimisation-2026-12/bench/notification_shutdown.sh), [bench/notification_shutdown.out](../optimisation-2026-12/bench/notification_shutdown.out)) against disposable Postgres, Redis, Kafka:

| Scenario | Stop time | Exit code | Notes |
|---|---|---|---|
| Idle | 0.53 s | 0 | clean |
| Mid-batch under load (40 events x 4000 members) | 1.09 s | 0 | batch abandoned, 0 notifications written, event redelivered (correct at-least-once) |
| Mid-batch with **Postgres frozen** at SIGTERM | **15.33 s** | 0 | log shows "notification-svc stopped" about 0.5 s after the signal; the extra about 14.8 s follows it |

* The 14.8 s tail is **inferred** (deferred `pgxpool` close waiting on a dead connection; pgx connection close has a 15 s timeout) from timing and log ordering, not a goroutine dump: cause likely, duration measured.
* 15.33 s exceeds Docker's 10 s default, so `docker stop` would SIGKILL. Benign for correctness (uncommitted batch redelivered) but a SIGKILL skips the Kafka consumer-group leave, causing a session-timeout wait before rebalance. The code bounds HTTP server shutdown and worker drain with one shared 10 s context.
* Not measured: messaging-svc, task-svc, auth-svc (Python graceful shutdown under uvicorn), region-bridge, Rust services.

**Recommendation (not applied; needs approval):**
```yaml
# docker-compose.prod.yml; takes effect on the next recreate of each service
  ws-gateway:
    stop_grace_period: 30s     # code bound 23 s + 5 s tracing; measured worst case 8 s
  notification-svc:
    stop_grace_period: 25s     # measured 15.3 s with a hung Postgres
```
A longer grace period costs nothing when the process exits early. **Rollback:** delete the two lines and recreate (no data impact). Optional code hardening (needs a dev host): cap the pgx pool close at about 3 s in notification-svc. Repo-only additions of this task: remove `shutdown_timing_test.go` and the `bench/` scripts to revert.

### 5.5 Concurrent index build, rollback and the invalid-index trap (T7.5/T7.6)

Harness [bench/audit_idx_concurrent.sh](../optimisation-2026-12/bench/audit_idx_concurrent.sh), output [bench/audit_idx_concurrent.out](../optimisation-2026-12/bench/audit_idx_concurrent.out): disposable PG 17 (tmpfs, `fsync=off`, 3 GB), 1,000,000 chained audit rows for one org + 40,000 for 8 others, and a `pgbench` write workload shaped like `write_audit` (8 clients, 30 s, per-org advisory lock, last-row lookup, insert), DDL fired at t = 10 s; per-transaction latency from `pgbench -l`. **One run per variant; synthetic.**

| Variant | DDL window | Transactions during DDL | p50 / max during | tps during |
|---|---|---|---|---|
| baseline (no DDL, no index) | - (1.01 s) | 88 | 4.1 ms / 1,147 ms | 87 |
| `CREATE INDEX CONCURRENTLY IF NOT EXISTS` | 2.23 s | 142 | 4.3 ms / **1,298 ms** | 64 |
| plain `CREATE INDEX` (what the migration runner does if not pre-created) | 1.54 s | **37** | 1.1 ms / **2,528 ms** | **24** |

With the index absent the write workload is slow anyway (about 60-90 tps, p99 about 1.1-1.2 s: every write scans the org's audit rows, the Phase 1 problem). During `CONCURRENTLY`, throughput and max latency stayed within the no-DDL baseline's range; the plain build cut throughput to about 24 tps and doubled the worst stall to 2.5 s (writes queue behind the SHARE lock), consistent with PostgreSQL's documented behaviour. After either build: p50 0.8 ms, p99 about 2.5 ms, about 5,000 tps (4,884 / 5,069 tps reported).

| Check | Result |
|---|---|
| `indisvalid` / `indisready` after `CONCURRENTLY` | both `t` |
| 0045 applied afterwards in one transaction (`psql -1`, as `app/db.py` applies it) | `NOTICE: relation "audit_log_org_seq_desc" already exists, skipping`: no-op, still exactly 1 index |
| `CREATE INDEX CONCURRENTLY` inside a transaction block | refused: `ERROR: CREATE INDEX CONCURRENTLY cannot run inside a transaction block` ([bench/concurrently_in_txn.out](../optimisation-2026-12/bench/concurrently_in_txn.out)); the runner cannot do it itself, so it **must** be created out of band first |
| **Invalid-index trap:** cancel `CREATE INDEX CONCURRENTLY` mid-build, then run 0045 | index left `indisvalid=f, indisready=f`; 0045 prints "already exists, skipping" and **succeeds**; migration recorded as applied; **the planner ignores the invalid index** (plan stays Parallel-Seq-Scan + Sort); the audit slowdown persists silently |
| Remedy | `DROP INDEX CONCURRENTLY audit_log_org_seq_desc;` then `CREATE INDEX CONCURRENTLY ...` then `ANALYZE`; plan returns to `Index Scan using audit_log_org_seq_desc` |

**Operational rule (add to the runbook):** after creating the index out of band, verify before deploying a build containing 0045:
```sql
SELECT indisvalid FROM pg_index WHERE indexrelid='audit_log_org_seq_desc'::regclass;   -- must be t
```
If `f`, drop and recreate.

**Rollback under live write load:**

| Test | Result |
|---|---|
| `rollback/0045_audit_log_last_row_index_down.sql` (plain `DROP INDEX IF EXISTS` + `DELETE FROM schema_migrations ...`) | DDL window **0.11 s**; 609 transactions during it, p99 44 ms, max **77 ms**; index count 0; `schema_migrations` row for 0045 removed (0 rows) |
| `DROP INDEX CONCURRENTLY` variant | DDL window 0.19 s; 782 transactions, p99 72.6 ms, max **203.7 ms** |
| Effect of rolling back | write throughput falls from about 5,000 tps to about 60-90 tps (the original slow path returns); correctness unaffected |
| Re-apply after rollback | covered by the integration test (up, down, up) |

At this size both drops are brief; `DROP INDEX CONCURRENTLY` waits for older transactions and can take much longer if a long transaction is open, while a plain `DROP INDEX` takes an exclusive lock for a very short time. In production prefer the concurrent form during low activity.

### 5.6 pg_stat_statements overhead and the track_utility password leak (T6)

Evaluated on disposable `postgres:17-alpine` containers on an isolated network; production Postgres was not restarted, queried or reconfigured (no production DB read access, none requested).

| Question | Answer | Basis |
|---|---|---|
| Available in the production image? | **Yes**: `postgres:17-alpine` ships extension v1.11 | MEASURED on the same image tag (prod pins a digest of it) |
| Loaded in production? | **No**: compose `command` has `-c ssl=on ... -c max_connections=1000 ...` and **no `shared_preload_libraries`**; nothing is collected | VERIFIED (`docker inspect` Cmd) + REPO |
| Needs a restart? | **Yes**: `shared_preload_libraries` has context `postmaster`; `CREATE EXTENSION` alone succeeds but collects nothing | MEASURED |
| Memory | about 15 kB view after the run at `max=5000` | MEASURED |

Method: [bench/pgss_eval.sh](../optimisation-2026-12/bench/pgss_eval.sh) (output [bench/pgss_eval.out](../optimisation-2026-12/bench/pgss_eval.out)): two disposable PG17 instances (with/without preload); `pgbench` scale 20, 16 clients, **3 alternating 20 s runs per mode**. [bench/pgss_leak.sh](../optimisation-2026-12/bench/pgss_leak.sh) ([bench/pgss_leak.out](../optimisation-2026-12/bench/pgss_leak.out)) is the authoritative leak test. (A line in `pgss_eval.out` printing count `1` after `track_utility=off` is the verification query's own `ILIKE '%secret%'` text matching itself, not a stored password.)

| Workload | OFF (TPS, 3 runs) | OFF mean | ON (TPS, 3 runs) | ON mean | Delta |
|---|---|---|---|---|---|
| select-only | 41,984 / 41,277 / 41,170 | **41,477** | 39,847 / 39,546 / 39,962 | **39,785** | **-4.1 %** (latency 0.386 to 0.402 ms) |
| tpcb-like | 7,189 / 6,884 / 6,798 | **6,957** | 6,892 / 6,861 / 6,642 | **6,798** | **-2.3 %** |

Caveats: loopback, cache-resident select-only is close to the worst case for per-statement bookkeeping, so relative overhead on real (heavier) queries should be lower (**hypothesis, not measured**); production idle load average 1.3 on 32 vCPU makes about 4 % affordable; one run set per workload per host; not tested with `max_connections=1000` contention.

**Security finding:** with `pg_stat_statements.track_utility = on` (the PG default) the view stores `CREATE ROLE ... PASSWORD '<literal>'` and `ALTER ROLE ... PASSWORD '<literal>'` statement text **in plaintext**; with `track_utility = off` nothing is stored. It is reloadable (`ALTER SYSTEM`/config + `SELECT pg_reload_conf()`, no restart). Reading other users' statement text needs `pg_read_all_stats` (or superuser); create the extension once in an admin database (the view is cluster-wide).

Already true today: `postgres-exporter` is configured in compose (superuser DSN, `sslmode=require`) but no exporters/Prometheus run, so there are no live DB metrics; Postgres has no `log_min_duration_statement`, `auto_explain` or `track_io_timing` (IN-14/DB-7), so slow queries are invisible after the fact.

**Safe enablement plan (needs approval and a maintenance window; nothing applied; do not restart prod Postgres until a verified backup exists, section 9.1 step 4):**
1. Rehearse on a disposable PG with the compose `command` plus the new flags (done in `pgss_eval.sh`).
2. Compose change:
   ```yaml
   command:
     - postgres
     - -c
     - shared_preload_libraries=pg_stat_statements
     - -c
     - pg_stat_statements.track_utility=off     # prevents plaintext role passwords being stored
     - -c
     - pg_stat_statements.max=5000
     # existing flags unchanged
   ```
3. Restart impact: recreating the postgres container interrupts every service for the restart (seconds plus pool reconnection); confirm each service tolerates it (rehearsal on the disposable stack is the proof).
4. After restart: `CREATE EXTENSION pg_stat_statements;` in one admin DB (superuser); grant `pg_read_all_stats` to a dedicated read-only monitoring role (do not reuse application roles).
5. Verify: `SELECT count(*) FROM pg_stat_statements;` increases; `SHOW shared_preload_libraries;`; watch CPU 24 h against the about 4 % ceiling.
6. **Rollback:** remove the flags and recreate (another restart); `DROP EXTENSION pg_stat_statements;`. Data directory unaffected.

Cheaper first step with no restart (documented PG behaviour, **not tested here**): `log_min_duration_statement` and `track_io_timing` are reloadable via `ALTER SYSTEM` + `pg_reload_conf()` (still a production DB change, so gated on approval). The Go `statement_timeout`/idle-in-transaction rollout (findings document, section 4) needs this data to pick thresholds ("roll out generous, tighten with evidence"). Disposable containers/networks were removed by trap on exit.

### 5.7 Frontend dependency drift (T7 extra)

The repository's installed `node_modules` has drifted from `package-lock.json` and cannot build the app.

| Measure (installed vs lockfile) | Count |
|---|---|
| lockfile packages missing from `node_modules` | **176** (mostly platform optional deps such as `@esbuild/*`) |
| installed with a different version than locked | **37** |
| installed but not in the lockfile | **31** |
| notable | `react-router-dom` (lock 7.18.7) **absent**, so a build from the repo tree fails |

The repo `node_modules` is root-owned (even Vite's temp-file write fails with `EACCES` for the normal user), which is why every verification used a scratch tree. Done: `npm ci --offline --ignore-scripts -w apps/web --include-workspace-root` from the npm cache into `~/.cache/bliss-opt-phase2/lockweb` (11 s). Resolved: react-router-dom **7.18.7**, react 19.3.1, vite 6.4.5, zod 4.6.7, typescript 5.9.3, vitest 4.1.12. The repo's zod patch was applied with `patch -p1` (`patch-package` crashed in the trimmed install). Build needs `VITE_*_BASE` values: placeholders on the command line, **no env file created**. Recommendation: whoever runs the production web build should `npm ci` into a clean directory; how the production web-builder obtains its dependencies was **not inspected**, so whether production builds are affected is unknown and should be confirmed before the next web release. Fixing the repo-owned tree needs root (`chown`/remove).

## 6. Regression matrix

| Layer | Check | Status | Evidence |
|---|---|---|---|
| Go | ws-gateway `go vet ./...` | COMPLETED, clean | pinned image, offline |
| Go | ws-gateway `go test -count=1 ./...` | COMPLETED, all ok (new opt-in shutdown test skips by default) | |
| Go | notification-svc `go vet`, `go test ./...` | COMPLETED, all ok | |
| Go | messaging-svc, region-bridge, sticky-relay tests | UNTESTED (unchanged; messaging-svc has other sessions' uncommitted edits) | |
| Go | `-race` on any module | **BLOCKED** (no C compiler in the offline image) | |
| Python | task-svc unit (`-m "not integration"`) | COMPLETED, **341 passed** (Phase 1: 334), 366 deselected; the +7 exceeds my one added test, so other sessions' concurrent test edits are likely involved (not investigated) | sandbox |
| Python | auth-svc unit | COMPLETED, **1117 passed** (Phase 1: 1109), 795 deselected (same caveat on +8) | sandbox |
| Python | `test_rate_limit_stall.py`, both services | COMPLETED, 3 passed each | sandbox |
| Python | auth-svc DB integration tier (`tests/integration`) | COMPLETED, 0 failures; about 884 tests, 7 skipped (counted from progress dots; `-q -q` hid the summary line, skip reasons not recorded) | sandbox, real PG17 + Redis, 7 m 27 s |
| Python | task-svc integration tier | UNTESTED (not required) | |
| Python | other services (messaging/notification Go; integrations/telemetry/sticky/email Rust or Python fallback) | UNTESTED | |
| Frontend | `tsc --noEmit -p packages/app` (lockfile-exact tree) | COMPLETED, **0 errors** | |
| Frontend | vitest `packages/app` full | COMPLETED, **270/270 files, 3094/3094 tests**, 0 failed, 0 skipped ([bench/vitest-full.summary.json](../optimisation-2026-12/bench/vitest-full.summary.json)); a first run showed 9 files / 79 tests failing, all scratch-tree gaps (tests read repo dirs `contracts/`, `services/*`, `apps/desktop`, `scripts` the scratch tree lacked); clean after linking the real read-only directories | |
| Frontend | production build before/after | COMPLETED (both build under lockfile-exact deps) | `~/.cache/bliss-opt-phase2/out/` |
| Frontend | `packages/shared`, mobile, desktop unit suites | UNTESTED | |
| Browser | admin-login smoke (Chromium 131) | COMPLETED (section 5.2) | |
| Browser | repo browser/e2e suite | UNTESTED by absence: the repo contains **no Playwright/Cypress suite** (a finding, not a skipped test) | |
| E2E | Docker-socket integration tests (testcontainers) | **BLOCKED** (no Docker socket in the sandbox; mounting it would grant root-equivalent access) | |
| E2E | full-stack e2e | UNTESTED (no suite; no isolated full stack) | |
| Rust | any `cargo` build/test | UNTESTED (Phase 2 changed no Rust; Rust builds are heavy and have shut this VM down before) | |
| Load | any service-level load test | UNTESTED by design (no load against production) | section 10 |

Side effects of Phase 2: in the repo, new tests appended to two `test_rate_limit_stall.py` files (Phase 1 additions, untracked: revert by removing the appended `test_requests_fail_open_quickly_while_redis_is_frozen_and_limits_return_after_recovery` function and its helper classes, or delete the files), new `shutdown_timing_test.go`, `bench/` files. Outside the repo: `~/.cache/bliss-opt-phase2` (scratch install, builds, Playwright, extracted `.deb` libs); five Ubuntu `.deb`s downloaded with `apt-get download` (not installed); scratch under the session scratchpad. No new images pulled. No production container, volume, file, firewall rule or database modified. No existing file of another session edited; only the four permitted env files exist.

## 7. Corrections to Phase 1 claims

| Phase 1 statement | Correction |
|---|---|
| IN-5 (P1): ws-gateway "killed mid-drain on every redeploy" | **Not supported.** Measured worst case 8.0 s < Docker's 10 s default; the 23 s figure is a code upper bound that needs several dependencies to hang at once (derived by summing code bounds against the default). **Downgraded to P2 (hardening).** Phase 1 audit file and scorecard were annotated. |
| Patch at `~/projects/Bliss-Work-remediation.patch` | It is at `~/archive/projects/Bliss-Work-remediation.patch` (1.8 MB, `diff -ruN`, base `aa98ba6f`, `-p1`). |
| PY-1: end-to-end ASGI path "not exercised" | Now exercised (freezable-proxy test; passed in both services). |
| FE-1 "not tested in a browser", tsc "4 errors" | Browser-tested (works; one new deep-link trade-off). The 4 tsc errors were a scratch-tree gap; **0 errors** on the lockfile-exact tree. Entry bytes agree within 0.1 pp. |
| DB-1 deploy note ("create it `CONCURRENTLY` first") | Confirmed by measurement, plus a new trap: an invalid index is silently skipped by 0045. |
| Remediation docs: "GnuPG backups, `install-host-timers.sh`, pre-migration gate" | These exist only in the unapplied patch; neither the tree nor the host has any of it ("PREPARED" means **no protection**). The tree's `backup-db.sh` uses openssl, not gpg; `scripts/ops/` holds only `region-bridge-dependency-check.sh`. |
| Patch reconciliation and stale-claims register | see findings document, sections 3-4 (the patch is a library of independent fixes, not applicable as a whole; the `RESOLVED-SRC` items in earlier audits are not in the tree) |

## 8. Blockers and owner decisions

### A. Needs a human with root on the production VM (read-only first)

| # | Blocker | Why it matters | Unblock | Approval |
|---|---|---|---|---|
| A1 | Is there any backup at all? `/var/backups/blisswork` is root-0700; contents unreadable | prod DBs, uploads, `.env.prod`/keys may have no recovery path; newest verified copy is a 14-day-old plaintext dump on the same disk | commands in section 9.1.6 | root |
| A2 | Is the Postgres allowlist actually installed? Live iptables unreadable; ufw disabled | Postgres on `0.0.0.0:5432`; the only possible gate is a DOCKER-USER rule | commands in section 9.2.3 | root |
| A3 | Real `pg_hba.conf` / `postgresql.conf` in the root-only volume | confirms `hostssl`/source rules (image default inferred) | `sudo grep -vE '^\s*#\|^\s*$' /var/lib/docker/volumes/task-board-prod_pgdata/_data/pg_hba.conf` | root |
| A4 | Upstream exposure (router/hypervisor NAT, port-forwards, security groups) | decides "LAN-only" vs "internet" exposure | ask the infrastructure owner; off-host: `nc -vz -w 5 <addr> 5432`, `nmap -Pn -p 5432 <addr>` | owner |
| A5 | Hypervisor snapshots / VM-level backups | could make A1 less severe | ask the infrastructure owner | owner |

### B. Owner decisions (production changes I must not make)

| # | Decision | Recommendation | Rollback |
|---|---|---|---|
| B1 | Close the published Postgres port: remove `ports: "0.0.0.0:5432:5432"` from `docker-compose.prod.yml` (or bind `127.0.0.1`) and recreate **only** postgres (brief outage for every service) | do it in a window **after a backup exists (A1/B2)**; admin via SSH tunnel | restore the `ports:` line, recreate (data volume untouched) |
| B2 | Create backup keys, an off-host target, install timers (key first, target second, installer third; manual stop-gap run first) | highest-priority production work; define RPO/RTO and run a DR drill | disable/remove timer units; backup dir untouched |
| B3 | `chmod 0600 .env` and `chmod 0600 infra/postgres/certs/ca.key` (low risk, no restart) | do both (section 9.3) | `chmod 0664` back |
| B4 | Rotate the secrets that sat world-readable in `.env` (REDIS_PASSWORD, TURN_SECRET, LIVEKIT keys, six `*_DB_PASSWORD`) if the host has other login users | decide after B3; non-trivial (ALTER ROLE + env + restarts) | previous env copies under `~/backups/*` (0600) |
| B5 | `stop_grace_period` 30 s (ws-gateway) / 25 s (notification-svc) | with the next planned recreate (section 5.4) | delete the lines |
| B6 | Enable `pg_stat_statements` (preload + `track_utility=off`) | needs a Postgres restart: schedule with B1, after a backup | remove flags, recreate |
| B7 | Host firewall: run `harden-host.sh` with `TASKBOARD_BRIDGE_SUBNET=172.20.0.0/16` (script default 172.22.0.0/16 is wrong for this host) | separate reviewed window; allow SSH from `10.0.30.0/24` first; also exposes 7880/7881/7882/9641 today | `sudo ufw disable` |
| B8 | Ratify the load-test SLO thresholds and name a non-production host | prerequisite for any performance claim | n/a |
| B9 | X-RateLimit headers (`headers_enabled=True`) cost 2 of 3 limiter round trips; disabling is API-visible | owner call; async limiter is the proper fix | n/a (not changed) |
| B10 | Patch topics: which of the four to port first | follow the port order (findings document, section 4.5); each on a dev host | n/a |
| B11 | Reconcile another session's proposed firewall/backup-monitoring artifacts (untracked; section 9.2.6, 9.1.8) with B1/B2 | review before any root work; do not apply both the old and new DOCKER-USER scripts | each has its own `remove`/rollback in its header |

### C. Needs a development/CI host (not this VM)

| # | Blocker | Detail |
|---|---|---|
| C1 | `go test -race` | offline pinned Go image has no C compiler; needs `gcc`+`musl-dev` or a normal Go toolchain |
| C2 | Docker-socket integration tests (testcontainers) | sandbox has no Docker socket by design |
| C3 | Rust build/tests | heavy builds have shut this VM down before |
| C4 | Porting the four patch topics and running their DB/broker tests | need a disposable PG **and** a real Kafka broker; the classification logic has never run against a broker |
| C5 | Core Web Vitals (Lighthouse) and a browser/e2e suite | the repo has no browser/e2e suite; the Phase 2 Chromium check was ad hoc |

### D. Open but not blockers

* **Invalid-index trap** (section 5.5): add the `indisvalid` check to the runbook.
* **Admin deep-link waterfall** (section 5.2): guard before the lazy import (super-admin-only cost).
* **Frontend dependency drift** (section 5.7): confirm how the production web-builder gets dependencies; build from a clean `npm ci`.
* **Docs/code drift:** docs claim GnuPG backups, `install-host-timers.sh`, `deploy-gates.sh` and a pre-migration backup gate; they exist only in the unapplied patch.
* **`ca.key` is visible inside the postgres container** (whole certs dir mounted `compose:669`): mount only `server.crt`, `server.key`, `ca.crt` at the next planned recreate.
* Unchanged Phase 1 findings (ClamAV 950 MiB while External Mail is deferred, idle CPU, etc.): findings document.

### E. What would let Phase 2 be called complete

1. A1-A4 answered with evidence (root + off-host check). 2. B1-B3 approved and applied (port closed or allowlist proven; verified, encrypted, off-host backup with a passing restore test; `.env`/`ca.key` modes fixed). 3. Optionally B5/B6 in the same window. 4. C-items run on a dev host or accepted as out of scope.

## 9. Backup, Postgres exposure and permissions (host findings, compact)

Read-only investigation (no sudo, no `docker exec`, no container logs). **VERIFIED** = observed on this host; **REPO** = read from source; **UNVERIFIED** = needs root or an off-host vantage point (exact command given).

### 9.1 Backups and recovery (T2): BLOCKED on root, strong indirect evidence production has effectively no backup

| Question | Answer | Basis |
|---|---|---|
| Scheduled backup installed? | **No.** Only blisswork timer is `blisswork-vm-memory.timer`; no cron entry; `/etc/blisswork/`, `/etc/blisswork-backup.env`, the encryption key and the signing key all absent | VERIFIED |
| Backups some other way (hypervisor snapshot, external puller, manual copy)? | possible, not excluded. `/var/backups/blisswork` root-0700, mtime/ctime **2026-10-27 06:17:25** (nothing added/pruned in six weeks); the 2026-11-26 audit text says it held only a 2 KB globals dump | VERIFIED (mtime) / UNVERIFIED (contents, hypervisor, pullers) |
| Newest restorable DB copy found | `~/rnr-backups/dst-20261125T094737Z/` (9 DB dumps + globals, plaintext custom-format, same disk, 4.1 MB; authdb 3.27 MB, taskdb 45 KB, messagingdb 419 KB, notificationdb 11 KB, emaildb 6 KB, integrationsdb 39 KB, telemetrydb 247 KB, stickydb 12 KB, billingdb 33 KB, `globals.sql` 3.2 KB). `sha256sum -c SHA256SUMS`: **10/10 OK**. Age 14 days. A migration-scoped dump (the 2026-11-26 audit reported authdb 18.8 MB, telemetrydb 83 MB in the e2e test), not necessarily full fidelity; row-count equality files exist | VERIFIED |
| Off-host copy | none found | VERIFIED (host) / UNVERIFIED (off-host) |
| Encryption | designed (openssl AES-256-CBC + PBKDF2) but the key does not exist; the one verified copy is plaintext | VERIFIED |
| Retention | designed 14 days local, remote undefined; actual none enforced | REPO |
| Integrity | designed: header decrypt check, per-artifact SHA-256, Ed25519-signed manifest; actual: only a hand-made `SHA256SUMS` on the 2026-11-25 set | REPO / VERIFIED |
| Restore test | designed (`restore-test.sh`, daily 03:30 UTC) but timer not installed; **no full DR drill has ever run** (repo docs: "not proven"). The 2026-11-25 set was not restored (a plain `pg_restore` into a disposable PG would prove only that dump) | REPO |
| RPO today | **14 days** if the 2026-11-25 dump is the survivor; **unbounded** for uploads, `.env.prod`, keys, Redis/Kafka. Documented RPO "~24 h; no WAL/PITR" (docs/BACKUPS.md:75-76, INCIDENTS_AND_HARDENING.md:138) is for a job that is not running | VERIFIED / REPO |
| RTO | **not documented anywhere** (grep `RTO`/`recovery time`: none); never measured | REPO |

Disk: `/dev/sda1` 290 G, 150 G used, 141 G free: one filesystem for OS, docker volumes, `~`, and (when it exists) `/var/backups`. Capacity is not the constraint; single-disk/single-VM failure is. Postgres WAL settings (VERIFIED from `docker inspect` Cmd): no `archive_mode`, `archive_command`, `wal_level`, `wal_keep_size`, `restore_command` (defaults: archive_mode=off, wal_level=replica); stock `postgres:17-alpine` has no pgbackrest binary; data volume `task-board-prod_pgdata` (root-only); `restart: unless-stopped`.

#### 9.1.1 What the repo designs (inventory)

| Asset | Mechanism | Detail | Installed? |
|---|---|---|---|
| 9 PostgreSQL DBs + roles | `scripts/backup-db.sh` (265 lines) | `compose exec -T postgres pg_dump -U $POSTGRES_USER -d <db>` per DB piped to `openssl enc -aes-256-cbc -pbkdf2 -salt -pass env:BACKUP_ENCRYPTION_KEY` into `.part`, size floor 2048 B, decrypt-header check, rename; `pg_dumpall --globals-only`; media tar; signed manifest. Timer `infra/systemd/blisswork-backup.timer` 02:30 UTC +<=5 min, `Persistent=true` | NO |
| Chat attachments / recordings (`media_blobs`; recordings only if `RECORDINGS_ENABLED=true`, currently `false`) | media leg of `backup-db.sh` (`tar -C /var/lib/blisswork/media -cf - blobs` inside messaging-svc, encrypted) | full tar every run (162 MB at 2026-11-26); **fails (exit 1) if messaging-svc is not running** | NO |
| Off-host copy | `scripts/backup-offsite.sh` (2nd ExecStart) | rsync -a (no `--delete`) of `*.sql.enc *.tar.enc` manifests/sigs over SSH to `BACKUP_REMOTE`; verifies remote SIZE only; `OFFSITE_REQUIRED=1` fails the unit if unset | NO; no `BACKUP_REMOTE`/ssh key known |
| Integrity/evidence | `scripts/lib/backup_evidence.py`, `scripts/lib/backup-trust.sh`, `backup-keygen.sh` | schema-2 manifest `bk-<ts>-<8hex>.manifest.json` + SHA-256 per artifact, Ed25519 signed (`/etc/blisswork/backup-signing/manifest-ed25519.pem`) | NO key |
| Restore test | `scripts/restore-test.sh` (236), `blisswork-restore-test.timer` 03:30 UTC | verifies manifest sig + checksums, scratch `postgres:17-alpine` with `--network none`, restores globals+9 DBs+media, checks tables/rows/FKs, org-level recovery, signed evidence, mails on failure | NO |
| Self-test | `scripts/ci/backup-restore-selftest.sh` | on-demand disposable-infra proof (6-10 min); not wired into CI (docs/BACKUPS.md:114) | manual |
| Manual restore | `scripts/restore-db.sh` (39 lines) | single-transaction restore of one `.sql.enc` | manual |
| Installer | `infra/systemd/install-backup-timers.sh` (132) | renders host-correct copies of 4 unit files (templates hard-code `/home/ubuntu/BlissWork/...`, snap docker, `/home/ubuntu/bliss-backup-key.txt`), dry-run default, `--apply` needs root | **never run** |
| PITR | `infra/postgres/pgbackrest.conf`, `infra/postgres/Dockerfile` | PREPARED ONLY (repo1 on local disk, AES-256-CBC, retention-full=3; Dockerfile "NOT YET REFERENCED BY docker-compose.prod.yml"); compose still `postgres:17-alpine@sha256:dc17045c...` | NO |
| auth-svc gate reader | `docker-compose.prod.yml:932-951` | mounts `${BACKUP_DIR:-/var/backups/blisswork}` to `/backups:ro`, `group_add 10099`, pubkey `./keys/backup-manifest-ed25519.pub.pem`; `services/auth-svc/app/billing/backup_verification.py` verifies manifests before permanent org deletion; only auth-svc mounts `/backups` | mount live (rw=false); dir root 0700 so container user (uid 10001) cannot traverse: gate reports `backup_missing`/`backup_manifest_untrusted` (fail-closed); pubkey absent |
| Kafka, Redis | none | Redis `--appendonly` only (compose:733); Kafka `kafkadata` single broker RF=1; docs/BACKUPS.md "Not in any backup" list | n/a |
| Env/keys/certs | none | docs say unbacked-up: `.env`, `.env.prod`, `keys/`, `infra/postgres/certs`, `caddy_data`, `livekit.yaml` (docs/BACKUPS.md:121-123, INCIDENTS_AND_HARDENING.md:3.5) | n/a |
| Prune | in `backup-db.sh` | after a fully successful run only; by mtime `> BACKUP_KEEP_DAYS` (14); manifest+sig+evidence together | n/a |
| Other | `scripts/purge-orgs.sh`, `prune-event-tables.sh`, `telemetry-prune.sh`, `wipe*.sql`, `tools/donation-archive`, Makefile `BACKUP_RETENTION` | NOT DB backups; prune units run AFTER the backup at 04:00 | NO |

Jenkinsfile / Makefile.release / Makefile reference no DB backup or restore (the only `backup|restore` hit is downloads-publish `BACKUP_RETENTION`); the "mandatory pre-migration backup" (OPS-04) is not in the tree.

Host install state (VERIFIED): `infra/systemd` has 13 timers; **12 not installed** (backup, restore-test, gc-attachments, media-disk, org-purge, prune-event-tables, redact-expired-secrets, refresh-token-prune, telemetry-prune, telemetry-rollup, billing-sync, billing-reconciliation-staging). `/etc/systemd/system` holds only `blisswork-vm-memory.{service,timer}` (root, 2026-11-26). `crontab -l` (blisswork) none; `/etc/cron.d` `e2scrub_all` only. `/home/ubuntu/bliss-backup-key.txt` absent; `/home/ubuntu/BlissWork` exists (root-owned) holding only `Bliss-Website/dist`, `downloads`, `downloads-backup`. gid 10099 (`BACKUP_READ_GID`) not in `/etc/group` (harmless: chgrp uses the number). Running auth-svc-1/2 (Up 20 h, healthy) have the `/backups` mount.

#### 9.1.2 Other evidence on this host (names/sizes/mtimes only)

| Location | Content | Mtime | Notes |
|---|---|---|---|
| `~/rnr-backups/dst-20261125T094737Z/` (4.1 MB) | see table above | 2026-11-25 09:47 | mode 0600, dir 0700, home dir, same disk |
| `~/backups/resource-limits-2026-11-25/kafka/kafka-logs-clean-stop.tar` 26 MB + .sha256 | Kafka log dirs | 2026-11-25 13:06 | sha256 OK; stale |
| `~/backups/rust-migration-*.tar.gz` (7 x about 61 MB, 2 x about 8 MB) + .sha256 | SOURCE tarballs | 2026-11-20..25 | not data |
| `~/backups/{aeiv-integration-2026-12-08,payment-config-2026-12-04,capacity-limits-2026-12-05,env-prod-public-base-url-2026-12-05}/`, `~/env-backups/.env.prod.bak-pre-publicbaseurl-20261205`, `~/rnr-backups/env.prod.before-extmail.101833` | plaintext copies of `.env.prod` (0600, about 21 KB) | 2026-11-12..12-08 | **the only copies of `.env.prod` history, same disk, plaintext**: not a backup strategy |
| `~/rnr-migration/` (113 MB), `~/archive/` (16 MB), `~/worktree-preservation-2026-12-08/` (8.6 MB + CHECKSUMS.sha256) | working papers/source | 2026-11-23..12-08 | no pg_dump/basebackup/WAL archives |
| WAL archives / basebackup | none | - | `docker volume ls`: pgdata/redisdata/kafkadata/media_blobs/caddy_*/clamav_db/web_*; `bwval-pgdata`, `bwval-kafkadata`, `ws-load-test_pgdata` are test clones |

#### 9.1.3 Design findings (REPO)

1. **A-HIGH** non-atomic per-DB dumps: nine independent `pg_dump` transactions minutes apart; cross-database references (org ids, outbox/Kafka offsets) can be inconsistent (DB-16 acknowledges "Per-DB (non-atomic) dumps and serial restore remain").
2. A-MED dumps run as the cluster superuser `$POSTGRES_USER` (needed for globals; same credential as the exporter).
3. A-MED offsite step verifies size only; rsync without `-c`; signing and encryption keys live on the same host as the data (a compromised host can forge new sets but not alter prior remote ones since no `--delete`; remote has no stated retention/immutability).
4. A-MED AES-256-CBC without authentication: tamper is caught only by the signed manifest + SHA-256, which only auth-svc/restore-test check; a manifest-less set (`exit 3`) is unverifiable.
5. A-MED `restore-test` tests only the newest set; `RESTORE_TEST_PG_IMAGE` defaults to the unpinned tag `postgres:17-alpine`; no Kafka/Redis/env/keys/cert recovery test; no full-DR drill (INCIDENTS_AND_HARDENING.md:133 "Not proven").
6. A-MED backup unit has `Requires=docker.service` and exits 1 if messaging-svc is down: DB dumps still written but no manifest, offsite skipped (oneshot stops).
7. A-MED templates hard-code `/home/ubuntu` + snap docker; the installer fixes it (checks `systemctl cat docker.service`, present at `/usr/lib/systemd/system/docker.service`).
8. A-LOW timers `Persistent=true` (good); restore-test timer has `After=` only.
9. A-LOW docs/code drift (section 7).

Severity: **CRITICAL** prod DB, uploads and secrets effectively have no backup; loss of the single VM disk or a bad migration means loss back to 2026-11-25 (DBs, if the plaintext dump survives) or total (uploads, `.env.prod`, `DATA_MASTER_*` makes encrypted columns unreadable). **CRITICAL** `DATA_MASTER_PASSPHRASE/DATA_MASTER_SALT/DATA_BLIND_INDEX_KEY`, `MEDIA_URL_SECRET`, JWT keypair, DB CA/server key are in no off-host store (docs/BACKUPS.md:121-123). **HIGH** no PITR; three prerequisites (key, target, installer) unmet. **MEDIUM** Kafka/Redis unprotected (the outbox in PG is the durable source, so loss is recoverable but user-visible).

#### 9.1.4 Remediation (owner approval + root; NOT executed) and rollbacks

Order matters: key first, off-host target second, installer third.
1. **Keys (root).** `mkdir` `/etc/blisswork` 0700; `openssl rand -base64 48 | sudo install -m 0600 -o root -g root /dev/stdin /etc/blisswork/backup.key`; copy the passphrase to a password manager/second site NOW. `sudo scripts/backup-keygen.sh /etc/blisswork/backup-signing`; install the public half to `keys/backup-manifest-ed25519.pub.pem` (0644); keep an offline copy of the private signing key. *Rollback:* delete the files (nothing depends on them yet).
2. **Off-host target.** Second machine (different failure domain) with an rsync-only restricted SSH key (`restrict,command="rsync --server ..."`); `BACKUP_REMOTE=backup@host:/srv/blisswork` in `/etc/blisswork-backup.env` (0600); define remote retention, ideally immutability/object-lock. *Rollback:* remove the env entry; use `--local-only` meanwhile (disk loss unprotected).
3. **Dry run, then install:** `infra/systemd/install-backup-timers.sh --offsite-remote backup@HOST:/srv/blisswork --ssh-key /root/.ssh/blisswork-backup` (review), then `sudo ... --apply`; `sudo systemctl start blisswork-backup.service`, then `blisswork-restore-test.service`; confirm `bk-*.manifest.json(.sig)` and `.restore-test.json` exist and `journalctl` shows exit 0. *Rollback:* `sudo systemctl disable --now blisswork-backup.timer blisswork-restore-test.timer; sudo rm /etc/systemd/system/blisswork-{backup,restore-test}.{service,timer}; sudo systemctl daemon-reload` (backup dir left in place).
4. **Immediate stop-gap before step 3 (needs the step 1 key):** one manual `sudo env BACKUP_ENCRYPTION_KEY="$(sudo cat /etc/blisswork/backup.key)" BACKUP_DIR=/var/backups/blisswork scripts/backup-db.sh` (docs/INCIDENTS 3.6 "Immediate protection"), then copy the artifacts off-host. Also take a fresh encrypted off-host copy (`tar ... | gpg -c` or `age`) of `.env`, `.env.prod`, `keys/`, `infra/postgres/certs/` (not in the job).
5. **Add to the job (code change, approval):** env/keys/certs bundle + `caddy_data`, atomic snapshot DB dump (`pg_dump --snapshot` coordination or `pg_basebackup`), checksum verification on the offsite leg, pin `RESTORE_TEST_PG_IMAGE` to the prod digest.
6. **PITR (separate window; recreates postgres = brief outage):** build `infra/postgres/Dockerfile`, wire `archive_mode=on` + `archive_command='pgbackrest ... archive-push %p'`, off-host repo; keep `repo1-cipher-pass` outside git. *Rollback:* revert compose to the digest-pinned stock image (data dir unaffected; set `archive_mode=off`).
7. **Define RPO/RTO** in docs/BACKUPS.md and run one full DR drill onto a fresh VM (restore `.env.prod` + keys first, then globals, 9 DBs, media); record elapsed time as the RTO.

#### 9.1.5 Decisions requested (nothing waiting to run)

(1) approve the root-side read-only inspection below; (2) ask the infrastructure owner about hypervisor snapshots; (3) approve key + off-host target plan (steps 1-3); (4) immediate stop-gap (step 4); (5) define RPO/RTO and run a DR drill. No change was made, so there is nothing to roll back except per-step rollbacks above.

#### 9.1.6 Root-only read-only commands (UNVERIFIED items)

```bash
# 1. Is anything in the backup dir, how new, how big, are checksums consistent?   (as root)
sudo ls -la --time-style=full-iso /var/backups/blisswork
sudo find /var/backups/blisswork -maxdepth 2 -type f -printf '%TY-%Tm-%Td %TH:%TM  %10s  %p\n' | sort | tail -40
sudo find /var/backups/blisswork -type f -newermt '2026-10-28' | head          # anything after Oct 27?
sudo du -sh /var/backups/blisswork
sudo sh -c 'cd /var/backups/blisswork && ls bk-*.manifest.json 2>/dev/null | tail -3'
# manifest + signature check (public key absent here, so check artifact hashes instead):
sudo sh -c 'cd /var/backups/blisswork && python3 - <<EOF
import json,glob,hashlib
for m in sorted(glob.glob("bk-*.manifest.json"))[-1:]:
    d=json.load(open(m))
    for a in d["artifacts"]:
        h=hashlib.sha256(open(a["path"],"rb").read()).hexdigest()
        print(a["path"], "OK" if h==a["sha256"] else "MISMATCH")
EOF'
sudo sha256sum -c /var/backups/blisswork/*.sha256 2>&1 | tail      # if any .sha256 files exist
# 2. Units / key / timers actually absent or present (root-only paths)
sudo ls -la /etc/blisswork /etc/blisswork-backup.env /root/.ssh/blisswork-backup* 2>&1
sudo systemctl list-timers --all --no-pager | grep -i blisswork
sudo journalctl -u 'blisswork-backup*' -u 'blisswork-restore-test*' --no-pager -n 50
# 3. Postgres authoritative settings (reads, no restart):
sudo grep -E '^(archive_mode|wal_level|archive_command)' /var/lib/docker/volumes/task-board-prod_pgdata/_data/postgresql.auto.conf /var/lib/docker/volumes/task-board-prod_pgdata/_data/postgresql.conf 2>&1
# 4. Hypervisor snapshots / VM-level backup: ask the infrastructure owner (not visible from the guest).
```

#### 9.1.7 Other-session artifacts (not mine; untracked, proposed, not installed, not validated)

`scripts/backup-notify.sh`, `infra/systemd/blisswork-backup-freshness.{service,timer}` (dead-man's switch that checks a fresh signed manifest exists), `blisswork-backup-notify@.service`, `blisswork-onfailure.conf`, `scripts/test-backup-notify.sh`. Only a freshness unit header was read. They complement this report; a freshness check is useful only once a backup job and keys exist (steps 1-3), and today would correctly report "no fresh manifest".

### 9.2 Postgres network exposure (T3): BLOCKED on root and off-host check

| # | Finding | Severity | Status |
|---|---|---|---|
| 1 | Postgres published on `0.0.0.0:5432` (IPv4 only; no `[::]` binding), live, by `docker-proxy` | HIGH (CRITICAL if upstream forwards it) | VERIFIED |
| 2 | The DOCKER-USER allowlist from `infra/host/db-allowlist.sh` is almost certainly **not installed**: `/etc/ufw/ufw.conf ENABLED=no`, `/etc/ufw/after.rules` is the stock 1004-byte file (dated 2025-12-06), `/etc/blisswork-docker-user-allowlist.d` absent, nftables disabled; live iptables unreadable without root | HIGH | VERIFIED indirect / **UNVERIFIED live rules** |
| 3 | Docker publishes via NAT/FORWARD, bypassing ufw's INPUT chain; `DOCKER-USER` is the only hook evaluated before Docker's ACCEPT, so "ufw deny 5432" would not help even with ufw on | mechanism | REPO / documented Docker behaviour |
| 4 | Only a private address (`192.168.30.200/24`, gateway .1) is configured; internet reachability of 5432 depends on upstream NAT/port-forward/hypervisor firewall invisible from here; LAN and VPN peers (192.168.30.0/24, 10.0.30.0/24) reach it regardless | n/a | VERIFIED / UNVERIFIED upstream |
| 5 | pg_hba is the image default (inferred): `host all all all scram-sha-256`, TLS optional, no `hostssl` rule, no source restriction inside Postgres | MEDIUM | REPO inference; UNVERIFIED |
| 6 | Superuser `taskboard` shares the listener with the least-privilege service roles; password 48 chars, scram-sha-256 | MEDIUM | VERIFIED (shape only) |
| 7 | 0 established connections on :5432 seen from the host; no authorised host-side connector uses TCP 5432 against prod (scripts use `docker compose exec`) | INFO | VERIFIED |
| 8 | Adjacent: with ufw off, 7880/7881/7882/9641 and 22 are bound on all interfaces | MEDIUM | VERIFIED |

Conclusion supported by evidence: exposed to every host that can route to 192.168.30.200, protected only by a scram password, no confirmed source filter. Whether that includes the public internet is **unknown** until the off-host check and the iptables read. Nothing was scanned from this host (self-tests prove nothing; scanning the wider network is out of scope). Authorised connectors: none identified that need the host port (admin `psql`/DBeaver is documented to use `127.0.0.1` or an SSH tunnel, docs/OPERATIONS.md; the allowlisted IP `183.82.156.92/32` exists only as the script default `db-allowlist.sh:70`, with no copy in docs); confirm with the owner that no external BI/ETL job connects.

#### 9.2.1 Repo design and live state

* `docker-compose.prod.yml:684-685` `ports: - "0.0.0.0:5432:5432"` (line 703 per another count; comment 670-683 warns ufw does not protect it and the allowlist MUST be installed BEFORE the container is (re)created; explicit `0.0.0.0:` forces IPv4-only because the ip6tables DOCKER-USER chain has no allowlist). Dev `docker-compose.yml:25-36` has no host port mapping.
* Networks: postgres on `taskboard` only (live `task-board-prod_taskboard`, IP 172.20.0.4, bridge `br-c59cc37f6a82` 172.20.0.0/16).
* Command (REPO = live Cmd): `postgres -c ssl=on -c ssl_cert_file=/etc/postgres/certs/server.crt -c ssl_key_file=...server.key -c ssl_ca_file=.../ca.crt -c ssl_min_protocol_version=TLSv1.2 -c max_connections=1000 ...`; **no `listen_addresses` override**, no custom `pg_hba.conf`, no `hostssl` enforcement. `infra/postgres/` has Dockerfile (unreferenced), init/, certs/, audit/archive-init.sql, pgbackrest.conf.
* Roles: superuser `${POSTGRES_USER}` (taskboard) used for init, backups, `postgres-exporter` DSN (compose:1639, `sslmode=require`); per-service login roles `auth_user task_user messaging_user notification_user email_user integrations_user telemetry_user sticky_user billing_user` (`infra/postgres/init/02-create-roles.sh`): CONNECT on own DB only (PUBLIC revoked), owner of own `public` schema, non-superuser (so RLS applies). App DSNs use `<svc>_user@postgres:5432/<svc>db?sslmode=verify-full&sslrootcert=/etc/ssl/db/ca.crt` (9 DSNs verified). If 5432 is reachable and a password obtained: superuser = full read of 9 DBs, `pg_read_server_files`/`COPY PROGRAM` = code execution in the container; a service role = only that DB.
* TLS: server cert CN=postgres, SAN `DNS:postgres, DNS:localhost, IP:127.0.0.1`, notAfter 2028-09-27; CA `Task-Board Dev DB CA` self-signed, notAfter 2036-06-22. Remote admin clients must use `verify-ca` (SAN lacks the host IP; docs/OPERATIONS.md:464-472); TLS is optional server-side.
* Who connects: every DSN host is `postgres` over the bridge (auth, task, messaging, notification, email-worker, integrations, telemetry, sticky, sticky-relay, graph-gw, ws-gateway, delivery paths); host-side TCP use: none (backup/restore/compose-job use `docker compose exec`); `scripts/rewrap-crypto-keys.py` (`POSTGRES_PORT`, default 5432, operator-run); admin psql/DBeaver per OPERATIONS.md.
* Live (VERIFIED): `docker port task-board-prod-postgres-1` -> `5432/tcp -> 0.0.0.0:5432`; `HostConfig.PortBindings {"5432/tcp":[{"HostIp":"0.0.0.0","HostPort":"5432"}]}`; `ss -ltnp` LISTEN `0.0.0.0:5432` (docker-proxy, root), also `0.0.0.0:22, :80, :443, [::]:22/80/443, *:7881 *:7880 *:7882 *:9641, 192.168.30.200:8088, 172.28.0.1:3478/3479`; `ip -br addr` eth0 `192.168.30.200/24` + fe80:: only; default via 192.168.30.1; SSH peer now `10.0.30.3 -> 192.168.30.200:22` (admin comes via VPN/router). No public IPv4 or global IPv6 on the VM; it is reachable from the internet (Caddy 80/443) only through something upstream. A 1:1 NAT or "forward all" would expose 5432 like 80/443.
* Design vs reality: `infra/host/harden-host.sh` (ufw default-deny, allow 22/80/443/3478/30000-49999 udp/50000-50200 udp/7881; bridge-scoped 7880/7882/9641; SSH key-only; fail2ban) and `infra/host/db-allowlist.sh` + `lib/docker-user-allowlist.sh` + `nats-gateway-allowlist.sh` write ONE managed block into `/etc/ufw/after.rules` with `:DOCKER-USER - [0:0]`, then per port `-A DOCKER-USER -i <ext-if> -p tcp --dport 5432 -s <allowed> -j RETURN` and `... -j DROP`; registry `/etc/blisswork-docker-user-allowlist.d/`. With no DOCKER-USER rule (verified-likely state) anything that can route a TCP packet to 192.168.30.200:5432 reaches Postgres' auth layer. Docker 28+ drops unsolicited access to container IPs from other L2 hosts but traffic DNATed from the host's own address on 5432 is still accepted by default.
* pg_hba (REPO inference): compose does not set `POSTGRES_HOST_AUTH_METHOD`; official-image first init writes initdb defaults (`local`/`127.0.0.1`/`::1` `trust`, reachable only inside the container's netns) plus appended `host all all all scram-sha-256`. Remote connections need a scram password; `hostssl` not required; no `0.0.0.0/0` source restriction in PG; no built-in brute-force lockout.

#### 9.2.2 Findings

* **B1 HIGH (CRITICAL if upstream forwards it):** production DB published on all IPv4 interfaces with no verified source filter; superuser on the same listener.
* **B2 HIGH:** allowlist tooling exists but is not installed; ufw disabled; the compose comment says it "MUST be run BEFORE this container is (re)created": the container was recreated **2026-12-08 05:40** (VERIFIED Created) without it.
* B3 MEDIUM: single hard-coded allowed IP (`183.82.156.92/32`), no documented source of truth; a stale entry would allow a foreign subscriber of that ISP.
* B4 MEDIUM: host firewall off; `harden-host.sh` never applied.
* B5 MEDIUM: TLS optional; `verify-full` impossible from outside (SAN); allowing `sslmode=require` clients permits MITM of admin sessions.
* B6 LOW: exporter uses superuser DSN with `sslmode=require` (no CA verification) on the bridge.
* B7 INFO: IPv6: only link-local on eth0 and PG bound IPv4-only: no v6 exposure.

#### 9.2.3 Root-only read-only commands (UNVERIFIED items)

```bash
sudo iptables -S DOCKER-USER ; sudo iptables -S FORWARD | head -20
sudo iptables -t nat -S DOCKER ; sudo iptables -t nat -S PREROUTING | head
sudo iptables -L DOCKER-USER -n -v --line-numbers          # packet counters on the DROP/RETURN lines
sudo ip6tables -S DOCKER-USER ; sudo ip6tables -S FORWARD | head
sudo nft list ruleset | head -100                            # in case Docker/ufw use the nft backend
sudo iptables --version                                      # (nf_tables vs legacy)
sudo ufw status verbose ; sudo cat /etc/ufw/after.rules | sed -n '1,80p'   # confirms stock vs managed block
sudo ls -la /etc/blisswork-docker-user-allowlist.d/ ; sudo cat /etc/blisswork-docker-user-allowlist.d/* 2>/dev/null
sudo grep -vE '^\s*#|^\s*$' /var/lib/docker/volumes/task-board-prod_pgdata/_data/pg_hba.conf    # real pg_hba (no exec needed)
sudo grep -E '^\s*(listen_addresses|ssl|password_encryption|archive_mode|wal_level)' /var/lib/docker/volumes/task-board-prod_pgdata/_data/postgresql.conf /var/lib/docker/volumes/task-board-prod_pgdata/_data/postgresql.auto.conf
sudo journalctl -k --no-pager | grep -i 'DPT=5432' | tail   # only if LOG rules exist
# Off-host vantage (decisive): from a machine that is NOT the allowlisted IP, a LAN host, and from outside the NAT:
nc -vz -w 5 <public-address-or-LAN-ip> 5432      # expected after fix: timeout (DROP), not "refused", not open
nmap -Pn -p 5432 <public-address>                # expected: filtered
openssl s_client -starttls postgres -connect <addr>:5432 </dev/null 2>&1 | head -5   # is the PG TLS handshake reachable
# Router/hypervisor: list port-forwards / "exposed host" / security-group rules for 192.168.30.200.
```
Minimum set that settles the question: `sudo iptables -S DOCKER-USER ; sudo iptables -t nat -S DOCKER | grep 5432 ; sudo ip6tables -S DOCKER-USER`, `sudo iptables -L DOCKER-USER -n -v --line-numbers`, `sudo nft list ruleset | head -100`, the `pg_hba.conf` grep, plus the off-host `nc -vz -w 5 <address> 5432`. Container logs: `docker logs task-board-prod-postgres-1 | grep -c 'password authentication failed'` is allowed read-only for the operator (not read here).

#### 9.2.4 Remediation and rollbacks (prefer removing the exposure over filtering it)

1. **Preferred:** remove `ports: - "0.0.0.0:5432:5432"` from `docker-compose.prod.yml` (or bind `127.0.0.1:5432:5432` and use `ssh -L 5432:127.0.0.1:5432` for admin; keeps `verify-full` working since SAN contains 127.0.0.1). Recreate **only** postgres (brief outage for every service; low traffic; `make prod-deploy` is single-tag so use the narrow compose command from docs/operations). *Rollback:* restore the `ports:` line and recreate (data volume untouched). `server.key` must still be 0600 uid 70 or postgres will not restart (Makefile preflight checks this).
2. **If a host port must stay:** `sudo bash infra/host/db-allowlist.sh <current-admin-ip/32>` BEFORE recreating; verify with the off-host `nc`; `sudo iptables -L DOCKER-USER -n -v`. *Rollback:* remove the managed block (`# BEGIN/END` markers in `/etc/ufw/after.rules` and `/etc/blisswork-docker-user-allowlist.d/db-allowlist*`), `sudo ufw reload`; the script rolls back itself on a failed `iptables-restore`.
3. Then (separate reviewed window): `sudo bash infra/host/harden-host.sh` with `TASKBOARD_BRIDGE_SUBNET=172.20.0.0/16` (live taskboard bridge; script default 172.22.0.0/16 is `br-ba81535fcf91` `test-dns-net` on this host; the wrong value breaks Caddy to LiveKit and Prometheus). Allow SSH from the actual admin source (`10.0.30.0/24`) first. *Rollback:* `sudo ufw disable` (restores the current open state), remove drop-in.
4. Add `hostssl all all 0.0.0.0/0 scram-sha-256` + `hostnossl ... reject` only after confirming all clients (including internal) use TLS (they do: verify-full; exporter requires TLS). *Rollback:* restore a pre-change copy of `pg_hba.conf` and `SELECT pg_reload_conf()`.
5. Rotate `POSTGRES_PASSWORD` and per-service DB passwords if 5432 was ever reachable from untrusted sources (no log evidence either way without root).
6. Make the allowed admin IP a documented source of truth (docs/OPERATIONS.md section 7) and add a periodic `nc`/`nmap` check from outside.

**Other-session artifacts (not mine; untracked, proposed, not installed, not validated; only headers read):** `infra/host/db-docker-user-rules.sh` (replacement for `db-allowlist.sh`: matches the DNATed flow by original destination port via conntrack, own `BW-DB-5432` chain, `status|apply|remove|--dry-run`), `infra/systemd/blisswork-db-firewall.service` (re-applies after boot/Docker restart), `infra/host/tests/db-firewall-netns-test.sh` (network-namespace lab test). They address the same gap as option 2 and look consistent with this analysis (ufw inactive, so the old script's persistence path is moot). Preference unchanged: removing the published port is simpler and stronger than filtering; if filtering is kept, review that script and its lab test first and still verify off-host. **Do not run both the old and new scripts.**

### 9.3 `.env` and `ca.key` permissions (T4): analysis complete, change awaiting approval

**Verdict:** `chmod 0600 .env` and `chmod 0600 infra/postgres/certs/ca.key` are safe and recommended; both are owned by the `blisswork` user that runs compose and `make`. Containers never read `.env`; nothing at runtime reads `ca.key`. Do **not** change `ca.crt` (must stay world-readable for about 19 containers), `server.crt`, `server.key` (0600 uid 70; Makefile preflight requires `600:70`) or `keys/`.

```bash
cd /home/blisswork/projects/Bliss-Work/Bliss-Work
chmod 0600 .env infra/postgres/certs/ca.key
docker compose --env-file .env --env-file .env.prod -f docker-compose.prod.yml config -q && echo CONFIG-OK   # read-only smoke test
# rollback:  chmod 0664 .env infra/postgres/certs/ca.key
```

#### 9.3.1 Current state (VERIFIED `stat`)

| Path | owner:group | mode | Notes |
|---|---|---|---|
| `.env` | blisswork | **0664** | 12,057 B; gitignored; 37 secret-named vars; **14 identical to `.env.prod`** (JWT key paths, MAPS_STATIC_API_KEY, TELEMETRY/AUTH/TASK/MESSAGING/NOTIFICATION/EMAIL_DB_PASSWORD, REDIS_PASSWORD, TURN_SECRET, LIVEKIT_API_KEY, LIVEKIT_API_SECRET, RESET_TOKEN_TTL_MINUTES non-secret); 18 differ (dev placeholders for POSTGRES_PASSWORD, `*_DATABASE_URL`, `*_INTERNAL_TOKEN`, DATA_MASTER_*...); `GOOGLE_CLIENT_SECRET`, `MS_CLIENT_SECRET`, `VAULT_TOKEN`, `DATA_KMS_KEY_ID` only in `.env` |
| `.env.prod` | blisswork | 0600 | 21,424 B, 295 lines, 131 vars. Compliant |
| `.env.example`, `.env.prod.example` | blisswork | 0664 | tracked templates, placeholders only |
| `infra/postgres/certs/ca.crt` | blisswork | 0664 | public; single-file bind mount into about 20 services at `/etc/ssl/db/ca.crt` (must stay world-readable: containers run as uid `app`/`appuser`) |
| `.../ca.key` | blisswork | **0664** | CA private key (pubkey matches ca.crt); generator chmods 600 (`gen-db-certs.sh:85`), so it drifted; gitignored (`*.key`) |
| `.../server.crt` | blisswork | 0664 | public |
| `.../server.key` | uid 70 (no host user) | 0600 | correct; Makefile preflight (`Makefile:1038-1042`) requires exactly `600:70` |
| `keys/` | blisswork:gid 999 | drwx--x--- (710) | gid 999 almost certainly = the container group |
| `keys/ed25519_private.pem` | uid 10001 | 0600 | correct; Makefile preflight requires `600:10001` (`Makefile:1034-1037`) |
| `keys/ed25519_public.pem` | blisswork | 0664 | public; `backup-manifest-ed25519.pub.pem` absent |
| `.deploy/` | blisswork | 0775, files 0664 | last-good tag / rust-active list; not secret |
| `loadtest/users*.json` (8 files) | blisswork | 0664 | git-tracked arrays of test e-mail strings (`lt<ts>-N@example.com`); no tokens/passwords; low |
| `~/ws-load-test-keys/`, `~/.ssh/` | blisswork | 0700 (`test_private.pem` 0600; `id_ed25519` 0600; authorized_keys 0600, 10 lines) | fine |
| `~/env-backups/`, `~/backups/*/env.prod*`, `~/rnr-backups/env.prod.*` | blisswork | 0600 in 0700 dirs | plaintext prod env history on the same disk: fine perms but see 9.1 |
| `/var/backups/blisswork`, `/etc/blisswork*` | root | 0700 / absent | by design |

#### 9.3.2 Consumers of each file (REPO + live)

* **`.env.prod`**: read by the docker compose CLI of the invoking user (blisswork, group docker; the daemon never reads it) via `env_file:` (anchor `x-svc-defaults` `docker-compose.prod.yml:166-171`, also lines 245, 2006), `--env-file .env --env-file .env.prod` in Makefile (lines 83-96, 441, 1300-1312, 1808), `scripts/lib/compose-job.sh:69-70`, scripts (`apply-memory-reservations`, `billing-sync`, `create-*-db`, `check-media-disk`, `preflight-db-roles`, `gen-nats-certs`, `render-*`, `migrate-blobs-to-s3`, restore/backup selftest), `make` targets that `source ./.env.prod`; the Makefile appends the grafana password (already `chmod 600`, Makefile:1010-1013). systemd units run as root (no `User=`). No Jenkins process on this host; Jenkinsfile never references `.env`. web-builder: no `.env.prod` mount (build args / live tree). Mode 0600 owner blisswork works if everything runs as blisswork or root; another uid (a CI agent, a different admin) would get `permission denied`: use a dedicated group (`chgrp deploy .env.prod; chmod 0640`), not world.
* **`.env`**: compose interpolation only (`DOMAIN`, `ACME_EMAIL`, `IMAGE_TAG`, `REGISTRY_PREFIX`, `WS_LOAD_KEYS_DIR`, LIVEKIT_* at compose:368-369, 451, 541-546, 1830; Makefile `--env-file .env`; dev compose; `make` default `test -f .env || cp .env.example .env` Makefile:2081). Containers do not read it. Anything needed from `.env` for prod can come from `.env.prod` (it wins on conflicts) **except** keys only in `.env`: `DOMAIN`/`ACME_EMAIL` (compose `:?` required at 368-369 reads `.env`): verify before trimming.
* **`ca.key`**: no runtime consumer; read only by `scripts/gen-db-certs.sh` (CA creation, leaf re-issue, optional `REDIS=1` redis cert). **But the whole `infra/postgres/certs` directory is bind-mounted into the postgres container** (`compose:669`, `/etc/postgres/certs:ro`, live mount VERIFIED), so `ca.key` is visible inside it (readable by uid 70 at 0664; not at 0600 owner uid 1000, which is harmless).
* **Postgres server needs only** `server.key` (0600 owner uid 70), `server.crt`, `ca.crt` (`ssl_cert_file`, `ssl_key_file`, `ssl_ca_file`, compose:600-606). The image runs the entrypoint as root then `gosu postgres` (uid 70).
* **Services mounting certs:** postgres mounts the directory; 19 other containers mount only `ca.crt` (auth-svc x2, task-svc x2, messaging-svc x2, notification-svc x2, email-worker, sticky-svc x2, sticky-relay, telemetry-svc x2, integrations-svc x2, graph-gw x2, ws-gateway) as uid `app`/`appuser` (10001 for auth), needing "other" read. Single-file bind mount of the host inode: host `chmod`/`chown` is seen immediately; replacing the file with a new inode requires container recreate.
* **`keys/`:** auth-svc mounts `./keys:/keys:ro` (both replicas), reads `ed25519_private.pem` as uid 10001; other services verify via JWKS over HTTP. The directory is 0710 group 999: container `appuser` reaches it through its primary group (inferred gid 999; **UNVERIFIED**). Do not touch.

#### 9.3.3 Findings and remediation

* **C1 HIGH:** `.env` world-readable (0664) with live prod secrets duplicated from `.env.prod`. Group blisswork membership: `adm`, `sudo`, `docker`, `lxd` (docker group is root-equivalent; expected).
* **C2 MEDIUM:** `ca.key` 0664 and mounted into postgres; CA key compromise lets an attacker mint server certs trusted by every `verify-full` client (MITM of DB traffic); not needed at runtime.
* C3 LOW: `loadtest/users*.json` test accounts at 0664. C4 INFO (positive): `.env.prod` 0600, `server.key` 0600 uid 70, JWT private key 0600 uid 10001, `~/.ssh`, `~/ws-load-test-keys` tight; Makefile preflight enforces the two key modes. C5 INFO: no secrets in `.deploy/`; `reset_super_admin.py`/`verify_super_admin_password.py` at repo root are scripts not secrets.

Safe target per file: `.env.prod` keep 0600 blisswork; `.env` 0600 blisswork; `ca.crt` **0644** (0600 breaks every service's `verify-full` TLS on next container start); `server.crt` 0644 (postgres uid 70 must read it); `server.key` keep 0600 uid 70:70 (owner-1000 or 0640 root makes postgres refuse/cannot read at next restart); `ca.key` 0600 blisswork or better moved off-host/offline and deleted from the tree (cert re-issue needs it: `server.crt` expires 2028-09-27, CA 2036); `keys/ed25519_private.pem` keep 0600 uid 10001; `keys/` keep.

UNVERIFIED / root-only checks:
```bash
docker image inspect task-board/auth-svc:e280d680 --format '{{.Config.User}}'    # image USER only, no exec/run
getent group 999                                      # host name for 999 is systemd-journal (coincidence)
docker image inspect postgres:17-alpine --format '{{.Config.User}}'   # empty: entrypoint gosu to postgres uid 70
sudo getfacl -p .env .env.prod infra/postgres/certs/*  ;  sudo ls -lZ ...    # getfacl not installed here
getent group blisswork docker adm sudo lxd ; ls -ld /home/blisswork/projects/Bliss-Work/Bliss-Work
```

Remediation: (1) `chmod 0600 .env` (no root); smoke test `docker compose --env-file .env --env-file .env.prod -f docker-compose.prod.yml config -q` and a read-only `make -n prod-ps`-style check; *rollback* `chmod 0664 .env`. (2) `chmod 0600 infra/postgres/certs/ca.key`; better, copy it encrypted to an off-host store then `shred -u` the on-host copy and (change window) mount only `./infra/postgres/certs/server.crt`, `server.key`, `ca.crt` as single files into postgres (compose change; recreate postgres; verify `server.key` uid 70 0600 first); *rollback* restore `ca.key` from the offline copy, revert the compose mount, recreate postgres. (3) Rotate world-readable-exposed secrets (REDIS_PASSWORD, TURN_SECRET, LIVEKIT_API_SECRET/KEY, six `*_DB_PASSWORD`) if the host has other login users or the repo was ever shared (ALTER ROLE + `.env.prod` DSN update + restarts); *rollback* previous env copies in `~/backups/*/env.prod*` (0600). (4) Prune `.env` to non-secret interpolation values (DOMAIN, ACME_EMAIL, IMAGE_TAG, PUBLIC_BASE_URL...) after confirming `.env.prod` supplies the rest (`docker compose config` diff before/after); keep a 0600 copy in `~/env-backups/`. (5) Do not change `.env.prod`, `server.key`, `keys/*`, `ca.crt`; add a Makefile preflight assertion that `.env` and `ca.key` are not group/world-readable (`stat %a & 077 == 0`). (6) For a future CI/Jenkins agent user use a dedicated group, not world.

## 10. Non-production load-test plan (T9) and load-test status

**This is a plan. No load test was run and no performance claim is made.** Every number marked *target*, *hypothesis* or *proposed* is to be **measured**, not asserted.

### 10.1 Why nothing was run

* Production restrictions forbid load against production and assuming extra servers. The only known machine is the production VM, which the hypervisor has powered off twice under heavy load: container CPU/memory caps do not protect the hypervisor's ballooned memory, the shared disk, or the production Postgres/Kafka volumes. Earlier sessions' throw-away "lt2" stack (task/auth tests) was torn down and its helper scripts no longer exist.
* The brief's ten GRC module scenario groups do not exist (see Scope).
* Meaningful numbers need pinned CPU/memory for the system under test and a separate load generator; neither exists without affecting production.
* **BLOCKED on an owner decision:** which non-production host (or time-boxed environment) runs it.

### 10.2 What was measured (micro-benchmarks, isolated, synthetic; not load tests)

| ID | Measurement | Environment | Result |
|---|---|---|---|
| PY-1 | time a slowapi/limits Redis `hit` blocks when Redis accepts TCP and never replies | loopback socket stub, `bench/stall_limiter.py` | before: blocked at the 4 s harness cap; after: 254 ms |
| GO-7 | TCP connections for 5 rounds x 16 concurrent requests | Go `httptest`, unit test | 72 vs 16 |
| DB-1 | audit last-row query, 1M rows for one org | disposable PG 17, tmpfs | median about 197 ms (171-267) to about 0.13 ms |
| FE-1 | entry JS + CSS bytes | scratch Vite build, same tree +/- one edit | -177 kB raw / -41.5 kB gzip JS |

Historical reference figures (from the brief; **not re-measured, not current baselines**): task-svc sustained about 85 req/s clean, load shedding about 100 req/s (earlier isolated 1-core run); auth login about 12 logins/s, p95 about 133 ms, 0 failures, but a later pass found the prod Argon2 profile (m=19456,t=2,p=1) differs from that benchmark default and with the prod profile login was clean at 20/s on one process (`task-auth-post-deploy-capacity-2026-12-08`), so treat 12/s as stale; opt-in `WEB_CONCURRENCY` multi-process: task-svc clean 85/150/250/250 at 1/2/3/4 processes (uncommitted, not deployed).

### 10.3 Questions the test must answer

1. Where does each service stop meeting latency/error objectives as concurrency grows (the knee), and which resource saturates first? 2. Do the four Phase 1 changes help at service level? 3. Does the platform degrade gracefully and recover (replica kill, Redis stall, Postgres restart, Kafka restart, ws-gateway restart with N sockets)? 4. What are the real resource footprints (CPU, RSS, connections, Kafka lag) to replace the idle-only baseline (about 4.4 GiB RSS idle)?

### 10.4 Infrastructure requirements for the owner-supplied host

| Item | Requirement | Rationale |
|---|---|---|
| Separation | system-under-test (SUT) host and load-generator host are different machines | a shared host makes generator and SUT compete for CPU |
| SUT sizing (*proposed starting point, to be confirmed by the first baseline*) | >= 16 vCPU, >= 48 GiB RAM **without ballooning**, local NVMe/SSD >= 200 GB, >= 10 GiB free headroom reserved | prod runs 32 vCPU; scaling down must be explicit; ballooned RAM caused the prod VM shutdowns |
| Load generator | >= 8 vCPU, 16 GiB, same L2/L3 network as SUT, < 1 ms RTT | WebSocket and k6 VUs are CPU-bound on the generator |
| Software | the compose stack at the **release digest under test** (e.g. `task-board/*:e280d680` or a built release), prod-equivalent flags (`max_connections`, `shared_buffers=1536MB`, TLS on, Kafka single broker RF=1) | measuring a different configuration proves nothing |
| Isolation | no outbound internet except what a scenario needs (FCM, SMTP, Razorpay, OAuth, LiveKit all stubbed) | external calls inject noise and can leak synthetic data |
| Secrets | generated test keys and passwords; no copy of `.env.prod`, prod keys or prod data; only existing env files (`.env`, `.env.prod`, `.env.example`, `.env.prod.example`) may be used, test values on the command line or the test host's own `.env` | no new env files, no prod secrets |
| Safety | MemAvailable guard (>= 10 GiB) and a kill-switch script before each stage; stages one at a time | the repo's lesson from the VM shutdowns |

### 10.5 Synthetic data

Existing seeding where it fits: `loadtest/seed.sql`, `seed2.sql`, `seed-dev-db.sh`, `mint-tokens.sh`, `loadtest/users*.json`; extend only with generated data. Rules: fully synthetic, deterministic from a seed so before/after runs see identical data, no personal data, restored from a snapshot (pgdata volume) between runs.

| Dataset | Proposed size (to be scaled up in stages) | Why |
|---|---|---|
| Orgs / users | 50 orgs; 200 users each (10,000 users); 1 "whale" org with 5,000 members | fan-out (GO-1, channel-send) and RLS cost |
| Channels / messages | 500 channels; 5 M messages; one 5,000-member channel | `unread-counts` (GO-3/DB-4), pagination |
| Tasks | 1 M tasks with realistic assignee skew | `/tasks/assigned|inbox|sent`, analytics overview |
| Audit log | >= 1 M rows in the whale org, hash-chained | DB-1 hot path; also with and without migration 0045 and its out-of-band creation |
| Auth | Argon2 with the **prod profile (m=19456, t=2, p=1)** | benchmark profile != prod profile |

### 10.6 Scenarios (existing-module paths)

| # | Scenario | Existing asset | Notes |
|---|---|---|---|
| S1 | Login, refresh, `/auth/me`, `/auth/directory` | `loadtest/k6/exec-auth-svc.js`, `exec-auth-isolation.js` | Argon2-bound; separate login (CPU) from session-read (Redis/DB) |
| S2 | Task reads/writes: `/tasks/assigned`, `inbox`, `sent`, create, `analytics/overview` | `exec-task-svc.js`, `exec-blisswork-2replica-task.js` | include a 2-replica variant |
| S3 | Channel send + read; `/unread-counts` | `phase11-msg-endpoints.js`, `phase12/13-open-channels.js` | GO-2, GO-3 |
| S4 | Notification fan-out to a 5,000-member channel | custom (reuse the harness in `bench/notification_shutdown.sh`) | GO-1; measure Kafka lag and notification-svc CPU |
| S5 | WebSocket connect, subscribe, replay, reconnect storm | `loadtest/k6/websockets.js`, `ws-step.sh` | include slow/non-reading clients (5 s close plateau) |
| S6 | Mixed realistic workload | composed from S1-S5, weighted | the only scenario whose numbers speak to platform capacity |
| S7 | Audit-heavy writes in the whale org | custom `pgbench`-style or k6 (login/role-change/org-switch) | prove DB-1 at service level before/after index 0045 |
| S8 | Browser: Lighthouse/Playwright traces of the built bundle (LCP/INP/CLS) | new, outside repo | frontend speed measured only as payload so far |

Stages per scenario: baseline (1 VU), normal, peak, burst (10x in < 10 s), soak (60 min at normal), recovery. Fault injection (test environment only): kill one of two replicas under load; freeze Redis (the proxy technique of the stall test); restart Postgres; restart Kafka; `docker stop` ws-gateway holding N sockets.

### 10.7 Concurrency targets (*hypotheses, not capacity claims*)

| Surface | Stage ladder (*proposed*) | Historical reference |
|---|---|---|
| HTTP, per service | 10, 25, 50, 100, 250, 500 concurrent VUs, 5 min each | task-svc about 85 req/s clean (1 core); login about 12-20/s |
| WebSockets (ws-gateway) | 1,000, 5,000, 10,000, 25,000 sockets | shutdown harness opened 5,000 in one process |
| Notification fan-out | 1, 10, 40 concurrent 5,000-member events | shutdown test used 40 events x 4,000 members |
| Mixed (S6) | ladder set after S1-S5 baselines | - |

### 10.8 What to record, tooling, success criteria, execution rules

* Record per stage: per-container CPU %, RSS, restarts, OOM kills (`docker stats` at 1 s + `docker events`); host CPU, MemAvailable, disk IOPS/latency, network; Postgres connections by state, `pg_stat_statements` (needs the section 5.6 change, **on the test host only**), lock waits, checkpoint stats; Redis ops/s, latency (`--latency-history`), memory, evictions, slowlog; Kafka consumer-group lag per topic/partition, produce/fetch latency, disk; Go pprof CPU/heap at peak (`loadtest/pprof_profiles` exists); Python request-latency histograms and event-loop lag.
* Tooling: **k6** (`grafana/k6` image already present) with JSON/CSV output; a small Go or Node WebSocket driver for S5 if k6 is too heavy at 25k sockets; Prometheus + Grafana on the test host (prod has none) with `postgres-exporter`, `redis_exporter`, `kafka_exporter`, `cAdvisor`/`docker stats`. One run = one directory (git SHA/image digests, compose file hash, dataset seed, k6 summary, raw samples, metric snapshots, logs); each result reported with n, variance across >= 3 repeats, warm-up excluded. Existing harness also includes `loadtest/k6/ci-gate.sh`.
* Success criteria (*proposed; no SLOs documented in the repo: the owner must ratify*): availability error rate <= 0.1 % at "normal", <= 1 % at "peak", no 5xx from overload shedding at "normal"; latency p95/p99 recorded, objectives set from the baseline (e.g. "p95 <= 1.5x baseline at peak"); saturation: no DB pool exhaustion, no Kafka lag growth over a 60 min soak, RSS flat within +/-5 %; recovery: after a replica kill the error rate returns to baseline within **60 s**, after Redis freeze/thaw limiter enforcement resumes; shutdown: `docker stop` of ws-gateway with N sockets and of notification-svc completes inside the configured `stop_grace_period`; Phase 1 changes by A/B (S7 before/after 0045; S5/S4 with/without HTTP-client tuning; S1/S2 with a stalled-Redis fault with/without limiter timeouts; S8 before/after lazy admin routes). Evidence rule: any improvement not seen in a service-level A/B stays an "unverified optimisation".
* Execution rules: (1) owner names the non-production host (blocker); (2) dry-run the harness with 10 VUs; (3) baseline on the unmodified release digest; (4) one change at a time, A/B; (5) stop on MemAvailable < 10 GiB or any hypervisor/host warning; (6) tear down and wipe the test environment; (7) report only what was measured, with a run directory behind it.

| Item | Status |
|---|---|
| Plan | written |
| Host, owner approval of SLOs | **BLOCKED, needs owner** |
| Any run | **NOT STARTED (by design)** |

## 11. Security and reliability synthesis, remaining bottlenecks, next actions

### 11.1 Security impact of the four implemented changes

| Change | Effect on authn/authz/tenant isolation/audit |
|---|---|
| PY-1 limiter timeouts | none on authn/authz; behaviour under a slow-but-alive Redis changes: a limiter call slower than 250 ms fails *open* (existing `swallow_errors=True` policy). Availability up, per-IP limit momentarily unenforced during Redis stalls |
| FE-1 lazy admin | none: admin gating lives inside `AdminDashboard`; `SessionBootstrap` already special-cased `/admin` |
| GO-7 HTTP clients | none: same endpoints/headers/tokens; idle keep-alive to messaging-svc (<= 32) and FCM (<= 16) retained up to 90 s |
| DB-1 index | none: additive index; hash chain, trigger and RLS untouched; audit-role ownership caveat in the migration |

Phase 8 was a static review, **not a penetration test**; no dependency scanner was run (npm audit was driven to 0 on 2026-12-08 by another session; `docs/security/npm-remediation/`). Controls reviewed: tenant isolation in task-svc (no gaps; every session block binds the org context or a trusted bypass); RLS (`FORCE ROW LEVEL SECURITY` + `app.org_id`; billing-svc has none, decommissioning); JWT/authz (every authenticated request MGETs authz versions for all roles; fail-closed 503 for mutating requests if the sentinel is missing, so **Redis is a hard dependency for all writes**: RD-4, PY-7); rate limiting (GO-5, PY-1); secrets (IN-3, IN-4); network exposure (**DB-20/IN-2, P0**); session/token transport (access JWT in the WebSocket URL: FE-5; the SEC-01 ticket work is source-only server-side and absent client-side); audit log (hash chain + DB trigger intact; write path O(org rows): DB-1 fixed in source; never pruned by design; independent archive DB disabled in prod); logging (`jwtauth` one INFO line per authenticated request, GO-23, contents not audited; Caddy redacts `?token=`); input/upload not re-audited (ClamAV used only by external mail, OFF, yet about 950 MiB: IN-10); dependencies not re-run.

Reliability: backups none scheduled (IN-1, DB-5); alerting none (IN-6, DB-7); retry storms (messaging/notification consumers retry in-process 1 to 30 s doubling without jitter; region-bridge logs "event is lost" yet commits; GO-9/GO-14 as numbered in the register); dead-lettering only in messaging and notification (task-svc drops after 8 attempts; sticky/telemetry retry forever and block the partition; oversize events > 1 MiB silently dead-lettered: KF-2, KF-1); idempotency present (`consumed_events`, transactional outbox with leases, producer idempotence); long transactions (HTTP calls inside open DB transactions in task create, schedule worker, telemetry rollup, OAuth; no `statement_timeout`/idle-in-tx timeout in Go; migration runners without `lock_timeout`: PY-3, PY-4, DB-6, DB-19); Redis no maxmemory/single instance/replay keys 24 h (RD-1..RD-3); resource safety (reservations inert, only doc-converter limited, `/tmp` tmpfs unsized: IN-8, IN-16); container health 28/28 healthy, 0 restarts, 0 OOM kills at sample time.

**Good and must not regress:** non-root users, `cap_drop: ALL`, read-only rootfs on app containers, digest-pinned base images, multi-stage builds, 10 MB x 3 log caps on app containers, doc-converter sandbox on an `internal` network with its own limits and `/tmp:size=512m`, Caddy `?token=` redaction and 404 for `/internal`/`/metrics`/docs, AEIV webhook 1 MB cap, CSP/XFO/nosniff/Referrer-Policy/X-Robots, HSTS correctly deferred to the TLS terminator, producer idempotence/`acks=all`, outbox with leases and quarantine, `consumed_events` dedup, full-jitter retry helper in `shared/resilience`, per-org advisory locking of the audit chain, zod validation of every client response. Frontend verified-good list: findings document, FE section.

### 11.2 Remaining bottlenecks, ordered by value / risk (none implemented)

**A. Owner approval / host action (highest value, lowest code risk):** IN-1/DB-5 backups and retention timers (no restore path; unbounded `refresh_tokens`, `outbox` with plaintext bodies, telemetry, notifications); DB-20/IN-2 Postgres `0.0.0.0:5432`; IN-3/IN-4 secret file modes (`chmod 600`, no restart); IN-5 `stop_grace_period: 25s+` (P2 hardening); IN-6/DB-7 observability + `pg_stat_statements` (Postgres restart; no latency evidence exists, every estimate here is unverifiable); DB-6 `ALTER ROLE ... SET` timeouts after exempting long jobs; IN-10 ClamAV profile (about 950 MiB for an OFF feature); IN-9/IN-11/IN-12 log caps, Caddy timeouts/transport, WAF bypass for hashed assets; deploy path (push-to-deploy, single tag, web built from the live dirty tree; 0045 + billing removal + limiter/GO-7 would ship together: decide the release boundary first, see `billing-svc-isolation-plan`).

**B. Safe-in-isolation code changes, not done** (full list with fixes in the findings document): PY-2 (replace per-second full-keyspace `SCAN orgsusp:*` in task-svc workers with a Redis SET maintained by the auth publisher; a timeout currently returns `[]` and suspended orgs get processed), PY-6 (CAPTCHA PNG to `asyncio.to_thread`), PY-11 (pass `deks` at 3 call sites), GO-2/DB-13, GO-3/DB-4 (cap per-chat unread subqueries at about 100: **UI contract "99+"? confirm with product**), GO-4 (partial index on unread notifications), GO-18 (notification consumer retries in place instead of `c.stop()`; the Phase 1 remaining-bottlenecks list called this "GO-9", which is the audit's numbering, see the findings document), GO-14 (region-bridge, only if deployed: it is not), GO-23, DB-2/PY-5, DB-8, and the FE items FE-3, FE-10, FE-4 (client part), FE-6, FE-7, FE-8, FE-9(a), FE-11, FE-12.

**C. Contract / cross-service (design + owner decision):** KF-1/RD-2/RD-3 (channel message events carry up to 20k member ids + plaintext body, copied to outbox, Kafka and per-recipient Redis keys; > 1 MiB events silently dead-lettered); KF-2; KF-4/GO-25 (compression: **gzip is the only codec every consumer is known to decode** (aiokafka needs extra libs for snappy/zstd); Rust consumers not checked); FE-5 (WS token in URL: finish the ticket rollout); FE-4 server part (attachment URL `exp` bucketing in Go + Rust messaging); PY-1 remainder (`X-RateLimit-*` headers cost 2 of 3 Redis round trips; async limiter); GO-8 (batch delivered-ack endpoint); RD-1 (no `maxmemory`, owner removed it 2026-12-05; Redis is a hard dependency for writes).

**D. Cannot be improved without measurement:** CPU/RAM per service (all < 150 MiB RSS; nothing evidently wasteful except ClamAV), Postgres plan quality on real data, Kafka consumer lag (no exporter), Redis memory, p95 under load. First task: IN-6 and the baseline of section 10.

### 11.3 Next actions (priority order)

1. Approve the read-only root inspection (A1-A3) and the off-host port check (A4): resolves the two P0s' uncertainty in minutes.
2. Approve backup key + off-host target + timers (B2) and a manual stop-gap backup.
3. Close the Postgres port (B1) in the same window as `pg_stat_statements` (B6) once a backup exists.
4. `chmod 0600` for `.env` and `ca.key` (B3).
5. `stop_grace_period` for ws-gateway and notification-svc at the next recreate (B5).
6. Port the patch topics on a dev host in the findings-document order (section 4.5); one agent at a time (hypervisor shutdowns under load).
7. Name a non-production host for the load-test plan (B8); then ship items 1-4 of section 4 together with the PY-2/PY-6/PY-11/GO-2 isolated fixes after a staging soak, using the out-of-band `CREATE INDEX CONCURRENTLY` first.
8. Bring up Prometheus + `pg_stat_statements` on the prod host or a staging copy; take a real baseline (section 10).

## 12. Evidence index

| Path | What it is |
|---|---|
| `docs/optimisation-2026-12/bench/findings-index.json` | compact 137-entry finding list `[id, severity, description, source-file]`; cross-check for the register |
| `docs/optimisation-2026-12/bench/patch-classification-529-files.txt` | per-file classification of the remediation patch (data table) |
| `bench/stall_limiter.py` | PY-1 loopback stall (`stall_limiter.py <before\|after>`) |
| `bench/audit_idx_bench.sh` / `.out` | DB-1 plan and timing (1M rows) |
| `bench/audit_idx_concurrent.sh` / `.out`, `bench/concurrently_in_txn.out` | concurrent build, plain build, invalid-index trap, rollback under write load |
| `bench/admin_login_browser.mjs`, `.before.out`, `.after.out` | Chromium admin-login check |
| `bench/vitest-full.summary.json` | full `packages/app` vitest summary (270 files / 3094 tests) |
| `bench/shutdown_timing.sh`, `shutdown_timing_1000_5000.out`, `shutdown_timing_redis_hang.out` | ws-gateway SIGTERM sequence measurements |
| `bench/notification_shutdown.sh` / `.out` | notification-svc real-binary shutdown |
| `bench/pgss_eval.sh` / `.out`, `bench/pgss_leak.sh` / `.out` | pg_stat_statements overhead and `track_utility` leak test |
| `services/ws-gateway/internal/server/shutdown_timing_test.go` | opt-in measurement harness (skipped by default; default `go test ./...` still passes) |
| `services/{task-svc,auth-svc}/tests/test_rate_limit_stall.py` | limiter bounded-options + ASGI freeze/thaw tests |
| `services/auth-svc/migrations/0045_audit_log_last_row_index.sql`, `rollback/0045_..._down.sql`, `tests/integration/test_audit_last_row_index.py` | DB-1 |

## Related documentation

[OPTIMISATION_2026-12_FINDINGS.md](OPTIMISATION_2026-12_FINDINGS.md) (register, stale claims, patch reconciliation) · [PERFORMANCE_PROFILING_AND_BENCHMARKS.md](PERFORMANCE_PROFILING_AND_BENCHMARKS.md) · [../PERFORMANCE_REMEDIATION_STATUS.md](../PERFORMANCE_REMEDIATION_STATUS.md) · [../BACKUPS.md](../BACKUPS.md) · [../OPERATIONS.md](../OPERATIONS.md) · `docs/operations/INCIDENTS_AND_HARDENING.md` · `docs/security/npm-remediation/`.

## Last verified

2026-12-09, against branch `Prod-Sid` HEAD `e280d680` (working tree dirty with other sessions' uncommitted work): Phase 1 static audit; live read-only host observations on 2026-12-09 (docker, ss, stat, systemctl, sha256sum); Phase 2 measurements in disposable environments as cited. Not verified: anything that needs root, an off-host vantage point, a dev host (race detector, Docker-socket tests, Rust builds), a real Kafka broker for patch classification logic, or a load run. Deployment status of every change: **not deployed**.
