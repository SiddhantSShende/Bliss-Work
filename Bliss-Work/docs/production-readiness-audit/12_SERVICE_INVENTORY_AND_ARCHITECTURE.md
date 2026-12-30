# 12 — Service Inventory and Architecture

_Audit date: 2026-12-05 · Branch `Prod-Sid` · Baseline commit `56f4525a` · Method: static inspection plus read-only host inspection; no builds, no test suites, no production database access._ **Audience:** engineers, security auditors and operators. **Purpose:** investigator fact sheets: runtime topology, Kafka topic map, HTTP call graph, Redis key map, failure matrix, test and CI inventory as of the audit date. Not a replacement for docs/architecture/SERVICE_ARCHITECTURE.md (current design). **Point-in-time record, 2026-12-05/07 — historical; do not read as current state (see docs/README.md and the owning documents).**

Compiled from the investigators' read-only inspection. Each lettered block is one investigator's facts; the architecture block (K) holds the Kafka topic map, HTTP call graph, Redis key map, scheduled jobs, flags and failure matrix.

## Runtime in production (verified with `docker ps` on 2026-12-05)

| Component | Language / image | Replicas | Notes |
|---|---|---|---|
| messaging-svc | Go (`3d28c0ce-meetfix1`) | 2 | channels, messages, calls/meetings, outbox |
| notification-svc | Go | 2 | Kafka consumer → notifications |
| ws-gateway | Go | 1 (stateful singleton) | WebSocket fan-out, presence, TURN creds |
| auth-svc | Python/FastAPI | 2 | identity, orgs, sessions, admin |
| task-svc | Python/FastAPI | 2 | tasks, schedules, projects |
| billing-svc | Python/FastAPI | 2 | AEIV subscriptions, purchases (Razorpay dark) |
| graph-gw | Node | 2 | Microsoft Graph gateway |
| telemetry-svc | **Rust** | 2 | activity analytics |
| integrations-svc | **Rust** | 2 | Slack/Teams/mail |
| sticky-svc | **Rust** | 2 | desktop sticky widgets |
| sticky-relay | **Rust** | 1 | |
| email-worker | **Rust** | 1 | SMTP |
| doc-converter | **Rust** | 1 | sandboxed document conversion |
| postgres 17 · redis 7.4 · kafka 3.9 (KRaft, RF=1) · caddy-waf · nginx · clamav · coturn · livekit v1.13.5 | stock images | 1 each | single-node data tier |

Not running: Prometheus, Alertmanager, Grafana, Loki (OPS-02). Source-only (not deployed): Rust auth/billing/messaging/task/notification/ws-gateway; Go sticky-relay, region-bridge.
Clients: web (Vite SPA), Electron desktop (Windows NSIS, Linux AppImage/deb shipped), React Native Android-first mobile (no release pipeline). Shared code: `packages/app`, `packages/shared`, `packages/ui`.


## Investigator inventory — Architecture & contracts

#### Architecture & contracts (K)

### Runtime topology actually running (docker ps, 2026-12-05; compose project task-board-prod; image tag 3d28c0ce except infra)
Compose files in force: docker-compose.prod.yml + docker-compose.extmail.yml + docker-compose.rust.d/{doc-converter,integrations-svc,telemetry-svc,sticky-svc,sticky-relay,email-worker}.yml (`.deploy/rust-active`). Rust auth-svc is hard-blocked; task/billing/notification/messaging/ws-gateway rust.d overlays exist but are not active.

| Service | Lang / image | Entry point | Port | Replicas | depends_on (compose) | Notes |
|---|---|---|---|---|---|---|
| caddy (caddy-waf + Coraza) | Go custom | infra/caddy/Caddyfile.internal (mounted) | 80,443/tcp+udp, 192.168.30.200:8088 | 1 | nginx,auth,task,notification,messaging,ws-gateway healthy | routes /api/<svc>/*, /ws, /livekit->host:7880, /graphql, /ext, jwks, turn creds, presence; blocks /internal, /metrics, docs |
| nginx 1.27 | static | web_dist volume | 80 | 1 | web-builder | SPA + /downloads |
| web-builder | node | Vite build one-shot | - | 1 | - | uses live tree (memory note) |
| auth-svc | Python FastAPI (uvicorn 1 worker) | services/auth-svc/app/main.py | 8001 | 2 | postgres, kafka-init | background: outbox poller, routing consumer (only if SITE_ENDPOINTS), capacity reporter, authz publisher, audit archive |
| task-svc | Python | app/main.py | 8002 | 2 | postgres,kafka-init,auth | outbox, consumer(auth.events+messaging.events.v1), schedule_worker, deadline_worker |
| notification-svc | Go | services/notification-svc/cmd/server | 8003 | 2 | postgres,kafka-init,auth | consumer 4 topics, outbox; cmd/prune-event-tables |
| messaging-svc | Go (+extmail overlay, nets taskboard+converter+extmail-scan) | cmd/server (+backfill-threads, gc-attachments, prune-event-tables, redrive-dead-letters) | 8004 | 2 | postgres,kafka-init,auth | outbox (LISTEN/NOTIFY), consumers auth.events + task.events.v1, call sweepers, extmail syncer workers (EXTMAIL_ENABLED=true) |
| integrations-svc | Rust image (Python legacy exists) | rust-services/integrations-svc | 8005 | 2 | postgres,kafka-init,auth | org consumer(auth.events), outbox, refresh worker |
| telemetry-svc | Rust image | rust-services/telemetry-svc | 8006 | 2 | postgres,kafka-init,auth | consumer 5 topics, sweeper, in-process roller (rollup) |
| graph-gw | Node (npx tsx src/index.ts) | services/graph-gw/src/index.ts | 8007 | 2 | auth,messaging | read-only GraphQL BFF, per-request DataLoader |
| sticky-svc | Rust image | rust-services/sticky-svc | 8008 | 2 | postgres,kafka-init,auth | consumes task.events.v1+auth.events; emits sticky.pin.changed |
| sticky-relay | Rust image (Go legacy exists) | rust-services/sticky-relay | 8010 (health/metrics) | 1 | kafka-init, sticky-svc | sweeper -> emits sticky.refresh on task.events.v1 |
| billing-svc | Python | app/main.py | 8010 | 2 | postgres,kafka-init,auth | outbox poller; AEIV/Razorpay flags off |
| email-worker | Rust image | rust-services/email-worker | none (healthcheck cmd) | 1 | postgres,kafka-init,auth | consumers: auth.events (group email-worker), messaging+task (email-worker-relay); DLQ email-worker-dlq; SMTP |
| doc-converter | Rust image | rust-services/doc-converter | 9000 (net `converter` only) | 1 | - | LibreOffice sandbox; only service with cpu/mem/pids limits (2 cpu/1280M/256) |
| ws-gateway | Go | services/ws-gateway/cmd/ws-gateway | 8080 (+8090) | 1 (singleton) | redis,kafka-init,auth | consumer all 5 fan-out topics + auth.events revoke consumer; Redis replay outbox |
| delivery-svc | Go (same image) | cmd/delivery-svc | 8090 | 0 (profile `routed`) | redis,kafka-init | shared group `delivery-svc` |
| postgres 17 | postgres:17-alpine | - | 5432 published 0.0.0.0 | 1 | - | 9 DBs |
| redis 7.4 | redis:7.4-alpine | AOF, requirepass | 6379 | 1 | - | no maxmemory |
| kafka 3.9.0 KRaft | apache/kafka | broker+controller node 1 | 9092/9093 | 1 | - | PLAINTEXT, no auto-create |
| kafka-init | apache/kafka | infra/kafka/create-topics.sh | - | one-shot | kafka | |
| livekit v1.13.5 / coturn | upstream | - | host/udp | 1 each | - | SFU media; recording overlay off |
| clamav | extmail overlay | - | 3310 (net extmail-scan) | 1 | - | |
| test/itest containers | test-pg, bliss-itest-{kafka,redis,pg} | - | - | up 2 days | - | other sessions' test infra on the prod host |
| Observability (otel-collector, prometheus 127.0.0.1:9091, pushgateway 9099, alertmanager 9093, tempo, loki, grafana 3000, exporters, cadvisor) | defined in compose | - | loopback | NOT running in docker ps | - | prod-deploy does not manage them |

Not deployed but in tree: Go region-bridge + NATS 3-node (docker-compose.crossregion.yml), billing-staging, ws-load, recording, registry overlays; Rust ports of auth, billing, task, notification, messaging, ws-gateway (exist in rust-services, inactive; Rust ws-gateway has bin delivery-svc + outbox-redrive).

Client apps: apps/web (Vite SPA via nginx), apps/desktop (Electron, electron-vite, mac/linux/win builds), apps/mobile (React Native/Expo + Android/iOS), packages/app (shared React), packages/ui, packages/shared (zod event/API types). Tools: tools/, loadtest/, contracts/ws-ticket (test vectors), scripts/.

### Databases (one Postgres 17 instance, DB-per-service, role-per-service; init in infra/postgres/init/01-create-databases.sql, 02-create-roles.sh)
authdb(auth_user) taskdb(task_user) messagingdb(messaging_user) notificationdb(notification_user) integrationsdb(integrations_user) emaildb(email_user) telemetrydb(telemetry_user) stickydb(sticky_user) billingdb(billing_user). Cross-DB access: auth-svc admin -> telemetrydb + billingdb (ARCH-08); auth-svc `AUDIT_ARCHIVE_DATABASE_URL` (unset). Each service owns an `outbox` (+ `consumed_events`, `idempotency_keys`) table in its own DB; migrations run at service startup under an advisory lock.

### Kafka topic map (broker auto-create OFF; partitions default 12, retention 7 d + 512 MiB/partition)
| Topic | Producers (file:line) | Key | Consumers (group) | DLQ / notes |
|---|---|---|---|---|
| auth.events (unversioned) | auth-svc outbox `services/auth-svc/app/events/outbox.py:12,56`; Rust `rust-services/auth-svc/src/events.rs:40` | userId (orgId for org.deleted/org.delete_*/billing.notice) | messaging-svc (`messaging-svc`) consumer.go:122; notification-svc (`notification-svc`) consumer.go:93-96; task-svc (`task-svc`) consumer.py:181-187; sticky-svc (`sticky-svc`) consumer.py:153-158 / rust workers.rs:18-19; integrations-svc (`integrations-svc`) org_consumer.py:120-125; telemetry-svc (`telemetry-svc`) consumer.py:44-50; email-worker (`email-worker`) worker.py:136; ws-gateway fanout (`ws-gateway-prod`) + revoke (`ws-gateway-session-revoke-<node>`) revoke/consumer.go:70-72 | secrets stripped before publish |
| task.events.v1 | task-svc outbox (helpers.py:47,72; tasks_write.py:247; deadlines.py:162); sticky-svc events.py:57 (sticky.pin.changed); sticky-relay emit/producer.go:32,102 (sticky.refresh, direct); Rust task-svc create.rs:988, app.rs:661, schedule_worker.rs:495 | taskId (assigneeId for sticky.*) | messaging-svc (`messaging-svc-inbox-tasks`) task_projection.go:52-55; notification-svc; sticky-svc; telemetry-svc; email-worker (`email-worker-relay`) relay_consumer.py:283; ws-gateway fanout | - |
| messaging.events.v1 | messaging-svc outbox store/outbox_write.go:26,65 (Go); Rust messaging events.rs:12 | conversationId / callId / mailId | task-svc, notification-svc, telemetry-svc, email-worker-relay, ws-gateway | ARCH-06, ARCH-10 |
| notification.events.v1 (+ .dlq) | notification-svc outbox (httpapi.go:751, consumer.go:1010, outbox.go:66) | recipientId | ws-gateway, telemetry-svc | `notification.events.v1.dlq` produced by notification consumer (consumer.go:118-123), no consumer (manual) |
| integration.events.v1 | integrations-svc events.py:15 / rust events.rs:10 | recipientId | ws-gateway, telemetry-svc | - |
| billing.events.v1 | billing-svc ledger.py:270, renewal.py:331,349 / rust store/outbox.rs:16 | orgId or `orgId:userId` | notification-svc only | no `type`/`eventId` (kind-discriminated, byte-hash dedup) |
| billing.pricing_changed.v1 | billing-svc routes/pricing.py:77 / rust outbox.rs:17 | pricing key | NONE | NOT created (ARCH-05) |
| routing.events.v1 (compacted) | auth-svc routing/events.py:36 / rust routing.rs:29 | org id / invite token hash | auth-svc routing consumer (`auth-routing-<site>`) routing/consumer.py:115; region-bridge | inactive in prod: no SITE_ENDPOINTS |
| ws.fanout.parked.v1 | ws-gateway durable/park.go:132 | user | `outbox-redrive` tool only | 3 partitions, 7 d |
| email-worker-dlq | email-worker relay_consumer.py:1155-1163 / rust dlq.rs | - | none | manual |
| region-bridge-dlq | region-bridge | - | none | not deployed |
Not Kafka (name collisions): `tb.meeting-tab.v1`, `bw.activity.*` are browser localStorage keys.
Topics with no consumer: billing.pricing_changed.v1, *.dlq, ws.fanout.parked.v1 (tool), region-bridge-dlq. Event types with no consumer: mail.owner_state_changed (ARCH-10), call.declined/no_answer (no route, ARCH-06). Schema versioning: none inside envelopes; topics carry `.v1` except auth.events.

### Service-to-service HTTP (all in-network DNS, X-Internal-Token (shared secret) or JWT; no mTLS; timeouts 2-5 s; no retries except JWKS; breakers only for JWKS)
- everyone -> auth-svc: JWKS (`/.well-known/jwks.json`, 300 s cache); audit forward (telemetry), exemptions check (billing, 2 s, fail-open), org-admin lookup (notification, 5 s), email-worker (outbox-events secrets + lookups), messaging extmail entitlement (5 s), graph-gw.
- task-svc -> messaging-svc (channel members, 5 s/2 s, sync in create-task path, 503 if down); telemetry-svc -> task-svc (task_check), messaging-svc (meeting sync), auth-svc (audit); integrations-svc -> task-svc, messaging-svc; email-worker -> auth, messaging, integrations; ws-gateway -> messaging-svc (hydrate, delivered-ack, blocklist); sticky-relay -> sticky-svc (pins); graph-gw -> auth, messaging; messaging-svc -> doc-converter (CONVERTER_URL, separate network).
- Cycles: none live. (auth<->billing existed only through the removed donation client and `billing-svc -> auth-svc exemptions`; auth-svc has no billing caller now: ARCH-11.)
- auth-svc is the root dependency of the graph (JWKS + authz sentinel); messaging-svc the second (task creation, graph-gw, email-worker, integrations, telemetry).

### Redis key map (single Redis, password, AOF)
`authz:v:<user>` (2 h TTL), `authz:ready` (90 s), `orgsusp:<org>` (10 min) + pubsub `authz:changed`, `orgsusp:changed`; ws-gateway `outbox:user:<id>` (ZSET <=100, 24 h), `presence:u:<id>`, `presence:o:<org>`, `node:<id>` (30 s heartbeat), `wsticket:<hash>`/`wsrevoked:<sid>` (NX single-use); `rl:<key>` (messaging token buckets), `authrl:<method>:<path>:<ip>` (auth), per-service rate_limit.py keys (task, telemetry, integrations, sticky), `captcha:<id>` (hash), messaging readcache, email-worker presence lookup. No Redis locks.

### Scheduled jobs
In-process: auth-svc (outbox poll 0.5 s, authz publish 20 s, audit archive loop [disabled], capacity reporter, routing consumer [off]); task-svc (outbox, schedule_worker, deadline_worker); telemetry (sweeper, roller); messaging (outbox, call sweepers, ring sweeper, extmail syncer/entitlement revalidation hourly+30 s probes); notification (outbox 500 ms, topic recheck); integrations (outbox, refresh worker, maintenance); sticky-relay (sweeper); ws-gateway (node heartbeat, presence flush).
systemd templates in infra/systemd (NONE installed except vm-memory, see ARCH-02): backup 02:30 UTC (+offsite), restore-test 03:30, gc-attachments 04:00, org-purge 05:00, prune-event-tables 02:05, redact-expired-secrets */15 min, refresh-token-prune hourly :17, telemetry-rollup 01:30, telemetry-prune 04:30, billing-sync */15 (+OnBoot), billing-reconciliation-staging */10, media-disk hourly, vm-memory every 1 min (installed). Jobs run via `docker compose exec -T auth-svc python -m app.jobs.*` (breaks if auth-svc became the Rust image), or scripts/*.sh. Other scripts: scripts/ci/*, Makefile prod-deploy / release (digest-pinned) / rust-active state in `.deploy/`; Jenkinsfile has no cron trigger.

### Feature flags / mode switches (env names)
EXTMAIL_ENABLED (true in prod) + EXTMAIL_WORKERS; CAPTCHA_ENABLED (true); RECORDINGS_ENABLED (false); RAZORPAY_ENABLED / RAZORPAY_DIRECT_WEBHOOK_ENABLED / RAZORPAY_PURCHASES_ENABLED (default off, unset in prod); BILLING_DELETION_EXECUTE (unset); MEETING_SYNC_ENABLED (telemetry); WS_FANOUT_MODE (broadcast default, routed optional), WS_ALLOW_QUERY_TOKEN, WS_TICKET_KEYS (unset => tickets disabled), WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH, PARKING_ENABLED (WS_FANOUT_PARK_*); BRIDGE_EXPORT_ENABLED / BRIDGE_IMPORT_ENABLED; GRAPHQL_ALLOW_ARBITRARY_QUERIES (refused in production); GC_DRY_RUN; OUTBOX_LISTEN; TASK_SVC_OUTBOX_CONCURRENT_PUBLISH; deploy-time selector RUST_SERVICES / `.deploy/rust-active` (+ auth-svc approval guard). Client flags VITE_*_BASE.

### Shared libraries (services/shared) usage
Python: authz_version, jwks_auth, resilience, kafka_security, kafka_lazy_producer, logging_setup, tracing, db_pool_metrics, internal_auth, client_ip, crypto, outbox_dlq, prune_events, org_purge_tables, kafka_stuck_metrics -> auth/task/integrations/sticky (nearly all), billing (no crypto/stuck/prune), telemetry (no outbox libs), email-worker (kafka_security, logging_setup, resilience, tracing only). Go: authzver, jwtauth, internalauth, kafkaauth, workermetrics, backoff -> messaging (authzver, internalauth, jwtauth, kafkaauth, workermetrics), notification (authzver, jwtauth, kafkaauth, workermetrics), ws-gateway (authzver, backoff, internalauth, kafkaauth), sticky-relay (kafkaauth), region-bridge (backoff, kafkaauth). Rust shared crates: bliss-{auth,authz,config,crypto,db,error,http-metrics,internal-auth,kafka,observability,outbox,outbox-worker,redis,worker-metrics}. The authz guard exists three times (Python, Go, Rust) and JWKS verification twice (Python, Rust) + jwx in Go.

### Failure propagation matrix (static reasoning from code)
- Kafka down: all HTTP APIs keep working (outbox absorbs; Go publishTimeout 10 s then retry; Python backoff to 30 s); realtime (ws-gateway), notifications, email, telemetry, task/messaging cross-projections stall; consumers resume from committed offsets (retention 7 d bounds tolerable outage); first start after reboot races broker (lazy producers handle). Single broker RF=1: data-loss risk on volume loss.
- Redis down: authz guard fails closed for all writes/admin reads (ARCH-03); rate limiters degrade per-pod; ws-gateway cannot register/replay (readyz depends on Redis); captcha fails; auth-svc login/captcha path impacted. Redis flush loses replay outbox (REST catch-up) and sentinel (503 until republished <=20 s).
- Postgres down: every service 5xx/readyz fail; pollers/consumers back off; ws-gateway (no DB) keeps sockets but cannot hydrate; JWT verification continues (stateless) but authz publisher cannot republish sentinel -> after 90 s Redis sentinel expires -> writes blocked everywhere even for services with healthy DB (ARCH-03).
- auth-svc down: new logins/refresh/invites fail; JWKS cached 300 s then all authenticated calls 503 (ARCH-04); authz sentinel lapses after 90 s (ARCH-03); email-worker cannot fetch secret events (delayed, retained); compose `depends_on` ordering means a cold `up` waits on auth-svc healthy.
- messaging-svc down: task creation targeting channels 503; graph-gw, email relay, integrations outbound, telemetry meeting sync degrade; ws-gateway hydrate/delivered-ack fail (events still fan out).
- doc-converter down: previews fail only. ClamAV down: external-mail attachment serving blocked by design.

---------------------------------------------------------------------------------------------------


## Investigator inventory — Auth/authz security

#### Auth/authz security (A)

- Deployed auth: Python FastAPI `services/auth-svc` (131 route decorators; routers in `app/routes/*`, admin in `app/admin/*`). Rust `rust-services/auth-svc` blocked by Makefile guard.
- Edge: shared nginx-proxy (192.168.30.2) -> caddy-waf `:8088` (`Caddyfile.internal`, `trusted_proxies static 192.168.30.2`) -> services. `TRUSTED_PROXY_HOPS=1`.
- Tokens: EdDSA access JWT TTL 300 s with `av` and `sid` claims, no `aud`; refresh opaque; super-admin session TTL 3600 s.
- Internal auth header `X-Internal-Token`; per-callee tokens BILLING/AUTH/TASK/MESSAGING/WS_GATEWAY/INTEGRATIONS/STICKY `_INTERNAL_TOKEN` (names only; all in merged `.env.prod`, 132 variables).
- Redis keys: `authz:v:{user}`, `authz:ready`, `orgsusp:{org}`, `authrl:{method}:{path}:{ip}`.
- Tables: identities, users, orgs, org_keys, refresh_tokens, user_tokens, mfa_backup_codes, invites, invite_batches, outbox.
- Kafka single broker PLAINTEXT :9092 (KRaft controller :9093); topics incl. TOPIC_AUTH (`user.*`, `org.deleted`, `support.requested`).
- Unauthenticated routes in auth-svc are limited to health/readiness, JWKS, login/orgs-create/refresh/password-reset/invite-accept/captcha, `/metrics` (instrumentator; exposed on the app, Caddy-gated as to external reachability not fully verified), and the AEIV/Razorpay webhooks which are signature-verified. Every other route depends on `get_principal`, `require_org_admin` or `require_super_admin`. task-svc, billing-svc, telemetry-svc, integrations-svc, sticky-svc and messaging-svc routes were enumerated via helper scripts `routes_enum.py` / `routes_enum2.py` in the scratchpad; non-public routes use bearer verification via shared jwtauth/jwks_auth or internal token.


## Investigator inventory — Infrastructure & application security

#### Infrastructure & application security (B)

- Public edge: Caddy (caddy-waf image, Coraza + CRS) on 80/443 tcp+udp for communication.rnrtechs.com (direct, Let's Encrypt) and blissworknetwork.com (marketing SPA); `192.168.30.200:8088` plain HTTP for app.blissworknetwork.com behind a shared nginx-proxy at 192.168.30.2 (TLS terminator, HSTS owner; outside repo). Host `eth0 192.168.30.200/24`; DEPLOY_PUBLIC_IPS in .env.prod is a single public IP.
- Caddy routes: /ws -> ws-gateway:8080; /livekit -> host:7880; /downloads -> nginx; /api/{auth:8001,tasks:8002,notifications:8003,messaging:8004,integrations:8005,telemetry:8006,sticky:8008,billing:8010}; /graphql -> graph-gw:8007; /ext/* -> integrations-svc:8005; /.well-known/jwks.json -> auth-svc; /turn-credentials, /presence(/query) -> ws-gateway; /api/v1/integrations/aeiv/billing/webhook -> auth-svc (rewritten); SPA via nginx:80.
- Host-network services: coturn (3478 udp/tcp, relay 30000-49999, prometheus 9641), livekit (7880 http/ws, 7881 tcp, 50000-50200 udp, prometheus 7882; webhook -> https://app.blissworknetwork.com/api/messaging/livekit/webhook). ufw rules from `infra/host/harden-host.sh` open these; sshd PasswordAuthentication no, PermitRootLogin prohibit-password.
- Datastores: postgres 17 (published 5432, TLS, DBs authdb/taskdb/messagingdb/notificationdb/emaildb/integrationsdb/telemetrydb/stickydb/billingdb, per-service roles), redis 7.4 (requirepass, appendonly, maxmemory removed 2026-12-05, no TLS), kafka 3.9.0 KRaft single node PLAINTEXT (kafkadata volume), clamav (extmail overlay, tcp 3310 on `extmail-scan` network, stream limit 25 MiB).
- Networks: `taskboard` (bridge, all services) and `converter` (internal, doc-converter + messaging-svc), `extmail-scan` (clamav + messaging-svc).
- Running image mix (docker ps): Go messaging/notification/ws-gateway; Python task/auth/billing/graph-gw(Node); Rust sticky-svc, sticky-relay, telemetry-svc, integrations-svc, email-worker, doc-converter. All app tags `3d28c0ce` (messaging `3d28c0ce-meetfix1`).
- Env var NAMES in .env.prod (secret-bearing, values not read): POSTGRES_PASSWORD, *_DB_PASSWORD (auth/task/messaging/notification/email/integrations/billing/telemetry/sticky), *_DATABASE_URL, REDIS_PASSWORD/REDIS_URL, SMTP_PASSWORD, DATA_MASTER_PASSPHRASE, DATA_MASTER_SALT, DATA_BLIND_INDEX_KEY, TURN_SECRET, LIVEKIT_API_KEY/SECRET, MEDIA_URL_SECRET, *_INTERNAL_TOKEN (AUTH/TASK/MESSAGING/WS_GATEWAY/INTEGRATIONS/STICKY/BILLING), GRAFANA_ADMIN_PASSWORD, ALERTMANAGER_WEBHOOK_URL_FILE, JWT_PRIVATE_KEY_PATH/JWT_PUBLIC_KEY_PATH (/keys/ed25519_*.pem), MAPS_STATIC_API_KEY (empty). Not set in .env.prod: WS_TICKET_KEYS, TRUSTED_PROXY_HOPS, DATA_KEK_PROVIDER, DATA_KMS_*. `.env` (dev-style, 11.6 KB) additionally lists GOOGLE_/MS_ client secret names (empty), VAULT_TOKEN (dev placeholder), DATA_KEK_PROVIDER=dev.
- Tracked env-ish files: `.env.example`, `.env.prod.example`, `services/billing-svc/.env.staging.example`. Untracked/ignored: `.env`, `.env.prod`, `.env.ws-load`, `keys/ed25519_private.pem`, `infra/postgres/certs/{ca.key,server.key}`.
- Manifests: package-lock.json (workspaces: packages/*, apps/*, services/graph-gw; overrides pin many transitive libs), `rust-services/Cargo.lock` + `deny.toml` + `rust-toolchain.toml`, 6 go.mod/go.sum modules (go 1.26), 7 Python `requirements.txt` + `-dev`, shared Python packages with pyproject.toml, `patches/` (zod, eslint-plugin-react), `.npmrc` empty.
- Systemd units shipped (not installed except vm-memory): backup, restore-test, billing-sync, billing-reconciliation-staging, gc-attachments, media-disk, org-purge, prune-event-tables, redact-expired-secrets, refresh-token-prune, telemetry-prune, telemetry-rollup, vm-memory.
- Host: user blisswork is in groups docker, sudo, lxd, adm (docker group = root-equivalent).


## Investigator inventory — Go services

#### Go services (C)

- messaging-svc: port 8004 (`/healthz`, `/readyz` (DB ping only), `/metrics`, `/internal/*`, `/media/*`, `/recordings/*`, `/livekit/webhook`, `/ext-mail/oauth/callback/{provider}` when EXTMAIL_ENABLED, `/api/v1/*`). Commands: server, backfill-threads, gc-attachments, prune-event-tables, redrive-dead-letters. Kafka: produces `messaging.events` (events.TopicMessaging) via outbox; consumes `auth.events` (group `messaging-svc`) and `task.events.v1` (task projector group); `notification.events.v1` constant exists. DB messagingdb (RLS); tables incl. outbox, consumed_events, consumed_events_inbox_tasks, idempotency_keys, consumer_dead_letters, user_projection, org_keys. Pool: 10 primary + 5 optional replica per replica; plus one dedicated LISTEN connection. Deployed x2 replicas, local media volume `media_blobs` shared on one host, MEDIA_BACKEND=local (S3 code present). Env names seen in .env.prod: MEDIA_ROOT, MEDIA_MAX_BYTES, MEDIA_ORG_DAILY_BYTES, MEDIA_URL_SECRET, MEDIA_URL_TTL_SECONDS, MEDIA_UPLOAD_TTL_SECONDS, EXTMAIL_ENABLED, EXTMAIL_AUTH_URL, EXTMAIL_WEB_BASE, EXTMAIL_OAUTH_REDIRECT_BASE, EXTMAIL_FREE_PROVIDERS, MESSAGING_DATABASE_URL, MESSAGING_INTERNAL_TOKEN (compose), TRUSTED_PROXY_HOPS (default 1). Dependencies: Postgres, Kafka, Redis (rate limit + read cache), LiveKit (+egress optional), doc-converter (CONVERTER_URL, internal network), ClamAV (extmail), auth-svc JWKS/internal.
- notification-svc: x2 replicas; `/healthz`, `/readyz` (DB ping), `/metrics`, `/notifications*`, `/devices`; outbox publisher (500 ms tick, batch 100, advisory lock + lease), Kafka consumer of task/billing/org events with DLQ topic, FCM push (optional), pool 10.
- ws-gateway: x1; port 8080: `/ws`, `/ws-ticket`, `/presence`, `/presence/query`, `/turn-credentials`, `/internal/push` (path `push.Path`), `/healthz`, `/readyz`, `/metrics`; commands delivery-svc (:8090, profile routed, not running), outbox-redrive. Broadcast mode, group `ws-gateway-prod` (StartOffset LastOffset), Redis replay outbox (`outbox:user:*`, 24 h, 100 entries), presence keys, node registry (not registered: WS_ADVERTISE_ADDR unset), authz/org-suspension/session-revoke watchers. Container env names: KAFKA_BROKERS, TURN_SECRET, TURN_URLS, WS_BROADCAST_GROUP_ID, WS_GATEWAY_INTERNAL_TOKEN, WS_MAX_CONNECTIONS, WS_MAX_CONNS_PER_USER. Not set: WS_TICKET_KEYS, WS_ADVERTISE_ADDR, WS_FANOUT_MODE, push signing keys. Multi-instance scaling: not possible as deployed (broadcast mode needs unique groups per pod; presence/RTC cross-node needs WS_ADVERTISE_ADDR).
- sticky-relay (Go): not deployed. region-bridge: not deployed, NATS JetStream cross-region bridge with loop guard (hop limit, provenance headers) and DLQ.


## Investigator inventory — Python services & billing

#### Python services & billing (D)

- Live Python services (prod): task-svc (images `task-board/task-svc:3d28c0ce`, 2 replicas), billing-svc (`...:3d28c0ce`, 2 replicas, port 8010), auth-svc (2 replicas, port 8001). Rust in prod for sticky-svc (2), sticky-relay, telemetry-svc (2, python port 8006), integrations-svc (2), email-worker, doc-converter.
- Source size (app/ LOC): task-svc 9,029; telemetry 7,136; billing 4,963; integrations 5,310; sticky 2,660; email-worker 4,831. Migrations: task 23, telemetry 15, billing 14, integrations 23, sticky 6, email-worker 5.
- billing-svc: DB `billingdb` (env `BILLING_DATABASE_URL`, `BILLING_DB_PASSWORD`); tables: billing_accounts, credit_ledger, credit_purchases, credit_purchase_attempts, credit_packages, billing_pricing, fx_rate_cache, org_membership_billing, membership_renewal_runs, org_low_balance_alert_state, org_billing_state (relic), billing_renewal_runs (relic), outbox, platform_operators, schema_migrations; routes `/api/v1/billing/{balance,ledger,balance/reconcile,packages,pricing,purchases,purchases/quote,purchases/{id}/retry|confirm}`, `/internal/v1/billing/orgs/{org}/init|memberships/{user}`, `/webhooks/razorpay` (404 unless enabled, blocked at Caddy), `/healthz`, `/readyz`, `/metrics`. Kafka topics produced: `billing.events.v1` (membership.low_balance/grace_started/suspended), `billing.pricing_changed.v1`. Env names: BILLING_INTERNAL_TOKEN, AUTH_INTERNAL_BASE, AUTH_INTERNAL_TOKEN, RAZORPAY_ENABLED, RAZORPAY_PURCHASES_ENABLED, RAZORPAY_DIRECT_WEBHOOK_ENABLED, RAZORPAY_KEY_ID, RAZORPAY_KEY_SECRET, RAZORPAY_WEBHOOK_SECRET, CHECKOUT_RETURN_URL, KAFKA_BROKERS, JWKS_URL, WEB_ORIGIN, TB_ENV, AUTHZ_REDIS_URL/REDIS_URL. `.env.prod` defines only BILLING_DATABASE_URL, BILLING_DB_PASSWORD, BILLING_INTERNAL_TOKEN, VITE_BILLING_BASE, AEIV_BILLING_ORIGIN, AEIV_BILLING_PAGE_URL among billing/AEIV/Razorpay-related names.
- External calls: billing-svc -> `https://api.razorpay.com/v1` (10s), `https://open.er-api.com/v6/latest/USD` (5s), auth-svc `/internal/v1/admin/exemptions/check` (2s); task-svc -> messaging-svc `/internal/channels/{id}/members` (5s/2s connect).
- Scheduled jobs: billing renewals (`python -m app.jobs.run_renewals`) NOT scheduled; reconciliation only as `blisswork-billing-reconciliation-staging`; `blisswork-billing-sync` runs `app.jobs.billing_sync` inside auth-svc every 15 min (AEIV pull/retry); telemetry rollup/prune timers exist (`blisswork-telemetry-rollup/prune`).
- Kafka topics seen: `auth.events`, `messaging.events.v1` (task-svc consumer, group `task-svc`), `task.events.v1` (produced), `email-worker-dlq`, `billing.events.v1`, `billing.pricing_changed.v1`.
- Subscription state machine (auth-svc): TRIAL_ACTIVE, TRIAL_EXPIRED, ACTIVE, RENEWAL_DUE, PAYMENT_PENDING, PAST_DUE, SUSPENDED, CANCELLED, DELETION_PENDING, DELETED; defaults trial 7d, recovery 48h, deletion 7d, reminder 3d; events table `billing_events`, payments `subscription_payments`, org state `organization_subscriptions`.
- task-svc: recurrence kinds DAILY/WEEKLY/MONTHLY, `RECURRENCE_GRACE`=1h, schedule poll 1s, batch 50, park 60s; consumer batch 200 / 250ms linger / 8 attempts; deadline worker in `deadlines.py`.


## Investigator inventory — Rust workspace

#### Rust workspace (E)

- Workspace: 31 members, edition 2024, toolchain pinned `1.100.0` (rust-toolchain.toml, clippy msrv 1.100.0), resolver 3, `rust-version = "1.100"`, Cargo.lock v4. Toolchain image `bliss-rust-toolchain:1.100.0` (2.57 GB, built 2026-11-27) used by `tools/dev/cargo.sh` (cpus 8, mem 10g defaults).
- Test counts (#[test]+#[tokio::test] / #[ignore]): sticky-svc 27/3, sticky-relay 33/0, telemetry-svc 137/24, integrations-svc 79/33, email-worker 95/5, doc-converter 55/0, auth-svc 298/128, billing-svc 59/10, messaging-svc 244/1, task-svc 144/37, notification-svc 54/7, ws-gateway 215/2; crates: bliss-auth 14/1, authz 8/2, config 17/0, crypto 78/1, db 38/0, error 10/0, http-metrics 7/0, internal-auth 3/0, kafka 33/15, observability 21/0, outbox 3/0, outbox-worker 2/0, redis 8/9, worker-metrics 10/0; tools: golden-capture 15, parity-runner 7, response-diff 32.
- Source LOC (.rs): sticky-svc 4.2k, sticky-relay 2.3k, telemetry-svc 16.7k, integrations-svc 11.1k, email-worker 8.2k, doc-converter 3.2k (deployed ≈45.7k); source-only ≈124k.
- Ports (Dockerfile EXPOSE): auth 8001, task 8002, notification 8003, messaging 8004, integrations 8005, telemetry 8006, sticky-svc 8008, billing 8010, sticky-relay 8010 (health), doc-converter 9000.
- Kafka: consumer groups `sticky-svc` (topics `task.events.v1`, `auth.events`; batch 200/250 ms linger), `telemetry-svc` (`auth.events`, `task.events.v1`, `messaging.events.v1`, `notification.events.v1`, `integration.events.v1`; `auto.offset.reset=latest`), `email-worker` / `email-worker-relay` (`auth.events`, `messaging.events.v1`, `task.events.v1`; DLQ topic), integrations-svc consumes `auth.events` (org purge); sticky-relay emits to `task.events.v1`. Consumer `session.timeout.ms=10000`, `socket.timeout.ms=10000`; producers idempotent acks=all, Murmur2 partitioner for legacy key parity.
- Postgres: Rust services run the legacy services' migrations from `/migrations` (copied from `services/<svc>/migrations`) at startup under advisory lock keys (e.g. `taskboard:sticky:migrations`); tables seen: `sticky_pins`, `consumed_events`, `email_consumed`, `oauth_states`, `integration_connections`, `provider_app_credentials`, `message_send_attempts`, `org_keys`, outbox tables. Both Rust and legacy implementations share the same migrations dir, so schema changes are coupled across implementations.
- Env var NAMES seen: `MIGRATIONS_DIR`, `LOG_LEVEL`, `TB_ENV`, `INTEGRATIONS_DATABASE_URL`, `PUBLIC_BASE_URL`, `WEB_ORIGIN`, `SMTP_USERNAME`, `SMTP_PASSWORD`, `SMTP_STARTTLS`, `EXTMAIL_ENABLED`, `RUST_SERVICES`, `RUST_DRAIN_SERVICES`, `IMAGE_TAG`, `REGISTRY_PREFIX`, `CONVERT_CONCURRENCY`.
- Prod layering: `docker-compose.prod.yml` + `docker-compose.rust.d/<svc>.yml` per `.deploy/rust-active`; Rust healthchecks call `/app/<bin> healthcheck` (no shell in image). Rust rate limiter has a different model than slowapi (D-06) hence replica drain on switch.
- doc-converter: POST `/convert?kind=…`, GET `/healthz`, `/metrics`, port 9000, LibreOffice (trixie) + `prlimit`, concurrency per `CONVERT_CONCURRENCY`; reachable only on the internal `converter` network from messaging-svc.
- Deployed-binary DB roles must not be superuser/BYPASSRLS (startup refusal in prod).


## Investigator inventory — Database & migrations

#### Database & migrations (F)

- Postgres 17-alpine (stock image, digest-pinned), single instance `task-board-prod-postgres-1`, volume `pgdata`, host-published 0.0.0.0:5432; flags: ssl=on (cert/key/CA in infra/postgres/certs), ssl_min_protocol_version=TLSv1.2, max_connections=1000, shared_buffers=1536MB, effective_cache_size=4GB, work_mem=16MB, maintenance_work_mem=512MB, random_page_cost=1.1, max_wal_size=4GB; no archive_mode/WAL archiving; no replica (`WithReplica` code path exists in messaging-svc store.go:96).
- Databases/roles (database-per-service): authdb/auth_user, taskdb/task_user, messagingdb/messaging_user, notificationdb/notification_user, emaildb/email_user, integrationsdb/integrations_user, telemetrydb/telemetry_user, stickydb/sticky_user, billingdb/billing_user (+ optional auditarchivedb with audit_archive_writer/admin, audit_owner NOLOGIN via provision script). Init only on empty volume; later DBs via scripts/create-{billing,telemetry,sticky}-db.sh; scripts/preflight-db-roles.sh checks existence.
- Env var names: AUTH/TASK/MESSAGING/NOTIFICATION/EMAIL/INTEGRATIONS/BILLING/TELEMETRY/STICKY `_DATABASE_URL` and `_DB_PASSWORD`; POSTGRES_USER/PASSWORD; AUDIT_ARCHIVE_DATABASE_URL (unset); BACKUP_ENCRYPTION_KEY, BACKUP_MANIFEST_SIGNING_KEY, BACKUP_DIR, BACKUP_KEEP_DAYS, BACKUP_REMOTE, BACKUP_SSH_KEY, BACKUP_READ_GID, OFFSITE_REQUIRED, PRUNE_DRY_RUN, PRUNE_STICKY_SVC_COMMAND, REWRAP_DBS, OLD_/NEW_MASTER_PASSPHRASE/SALT, *_BLIND_INDEX_KEY, DATA_MASTER_PASSPHRASE/SALT.
- Pool sizes: Python SQLAlchemy 5+5 per service (auth also 2+2 ×2 admin read engines to telemetrydb/billingdb); messaging-svc pgx 10 (+5 replica); notification-svc pgx 10; Rust bliss-db default 10 + 30 s acquire + 30 s statement_timeout. Two replicas of each HTTP service in prod.
- Migration ledger table `schema_migrations(filename pk, checksum, applied_at)` per DB; lock key `taskboard:migrations` (Rust shared) / per-service keys; messaging uses `MigrationLockKey`.
- Tables per DB (by migrations): auth 35 (users, orgs, identities, refresh_tokens, audit_log, org_keys, invites, user_roles/tokens, mfa_*, org_owner_assignments, organization_subscriptions, subscription_payments/transitions, billing_*, complimentary_grants, admin_*, routing_directory, outbox …); task 12; messaging ~45 incl. ext_mail_*, calls, channels, inbox; telemetry 17 (activity_events partitioned daily, activity_daily rollups, rec_by_slot); integrations 13; sticky 3; billing 19 (donation tables pending drop); email-worker 2 (email_consumed, mail_transport).
- Systemd units (templates, not installed): backup 02:30 UTC, restore-test, prune-event-tables 02:05, telemetry-prune 04:30, refresh-token-prune hourly :17, org-purge, redact-expired-secrets, gc-attachments, media-disk, billing-sync, telemetry-rollup. Paths hardcode /home/ubuntu/BlissWork/Bliss-Work.
- Retention constants: outbox published 7 d, consumed_events 30 d (telemetry 7 d), idempotency keys 1 d, oauth_states 1 d, telemetry raw 90 d (settings), backups 14 d local, pgBackRest repo1-retention-full=3 (not active).
- Rollback SQL (never auto-applied): services/auth-svc/rollback (0033-0038, 0041-0043 down), services/billing-svc/rollback (0011, 0012, 0014 down).
- Host: 32 cores, 29 GB RAM, no swap, / on /dev/sda1 290 GB (70% used) shared by Postgres data, Kafka, media, images.


## Investigator inventory — Web frontend

#### Web frontend (G)

- Workspaces: `packages/app` (React 19 app shared by web+desktop; 253 test files; `exports` expose a few lib modules), `packages/shared` (ApiClient 3,831 LOC in `api/client.ts`, `core.ts` transport, `billingClient`, `subscriptionClient`, `stickyClient`, `WsClient`, Zod DTOs, logger), `packages/ui` (components, theme), `apps/web` (Vite 6.4.5 + SWC + Tailwind 4; main.tsx, prodCsp.ts, resolveBase.ts), `apps/desktop`, `apps/mobile` (out of scope; React 19.2.3 nested).
- State: zustand `store/session.ts` (user, accessToken, expiresAt, status loading|authed|anon); TanStack Query client (staleTime 10 s, bounded retry; background keys: unreadCounts, notificationsUnreadCount, availability, presence); no Redux. Polling: `refetchInterval` 30-60 s on members, mail, channel, availability, subscription (5 min), attachment links.
- Browser storage keys: localStorage `bliss.chat.<callId>`, `bliss.notes.<callId>`, `tb.conversation.prefs`, `tb.mail.prefs`, `tb.mail.source`, locale key, notification pref, `blisswork.admin.theme`, activity device id, theme-unsynced user id, sticky positions and MiniMeeting position; sessionStorage `blisswork.super_admin_token`, meeting-resume and meeting-tab keys, chunk-reload guard. BroadcastChannel `tb-auth`. Web Lock `tb-auth-refresh`.
- Env (names only): VITE_AUTH_BASE, VITE_TASK_BASE, VITE_NOTIFICATION_BASE, VITE_MESSAGING_BASE, VITE_INTEGRATIONS_BASE, VITE_TELEMETRY_BASE, VITE_STICKY_BASE, VITE_BILLING_BASE, VITE_WS_URL, VITE_GRAPH_BASE (all present in `.env.prod`; example values are same-origin /api/<svc>, /ws).
- Edge routing: Caddy `handle_path /api/{auth,tasks,notifications,messaging,integrations,telemetry,sticky,billing}/*` → svc ports 8001/8002/8003/8004/8005/8006/8008/8010; /graphql → graph-gw 8007; /ext/* → integrations-svc; /ws, /presence[/query], /turn-credentials → ws-gateway 8080; /livekit → host 7880; `*/internal/*`, `*/metrics`, `*/openapi.json`, `*/docs`, `*/webhooks/razorpay` return 404 at the edge.
- Routes (App.tsx): public /onboarding, /login, /invite, /forgot-password, /reset-password, /verify-email, /mfa-challenge, /admin/login, /admin/dashboard/*, /join; auth-gated /call/:callId and /app/* (mail, meetings, chats, channels, members, tasks/:view, tasks/projects/:id, search, invite, profile, settings[/activity|/security|/sessions|/billing], operator/pricing, org, analytics[/projects/:id|/:channelId]).
- Bundle facts (stale repo-local, git-ignored `apps/web/dist`, built 2026-11-25 by root): 324 asset files, 6.1 MB; largest raw sizes exceljs 940 KB, index 809 KB, a 589 KB chunk (named AddPeopleDialog; likely livekit/CallRoom deps), EmojiPicker 337 KB, react 265 KB, charts 114 KB. Its index.html CSP still includes localhost sources (built before `productionCsp` landed in commit dd0a302e today). The edge CSP header supersedes it with stricter values.
- CI: Jenkinsfile Quality Gate runs eslint, typecheck and `npm test` for app/shared/ui/desktop/web/graph-gw. `make test` additionally runs migrations/locales checks.
- Dependencies of note: react-router-dom 7.18.4, @tanstack/react-query 5.105.1, zustand 5.0.16, zod 4.6.7, i18next 24.2.3, livekit-client 2.23.0, framer-motion 11.18.2, exceljs ^4.4.0, emoji-picker-react, qrcode, sonner, lucide-react 0.468.0.
- main.tsx unregisters all service workers and deletes all Cache Storage on every load, so there is no offline support or PWA by design.


## Investigator inventory — Desktop & mobile

#### Desktop & mobile (H)

Desktop (`apps/desktop`, 17,214 LOC in `src/`): electron 42.11.18 / electron-builder ^26.15.3 / electron-updater ^6.8.9 / koffi 2.16.3 (Win32 foreground-app + z-order); electron-vite build; main entry `out/main/index.js` + utilityProcess `ws-process.js` (single WS + REST client); 5 window kinds (main, meeting, meeting-invite, sticky, sticky-chat) with 4 preloads (`index`, `sticky`, `sticky-chat`, `meeting-invite`). 42 channels in `IPC_CHANNEL_ROLES` (`ipc-sender-core.ts:75-143`) plus direct-registered `auth:*`, `activity:*`, `prefs`, `filesink:*`, `hash:*`, `attachment:open`, `incoming-call:*`, `app:quit-ready`, `meeting-window:close-ready`. Protocol: `taskboard://invite?token=`, `taskboard://join?t=`. appId `com.blisswork.desktop`. Feed: `https://app.blissworknetwork.com/downloads` (generic, channel latest). Env names read by main: `TB_AUTH_BASE, TB_TASK_BASE, TB_NOTIFICATION_BASE, TB_MESSAGING_BASE, TB_TELEMETRY_BASE, TB_STICKY_BASE, TB_INTEGRATIONS_BASE, TB_WS_URL, TB_GOOGLE_API_KEY (baked), TB_UPDATE_MANIFEST_MIRROR_URL (baked, empty), AEIV_BILLING_ORIGIN, ELECTRON_RENDERER_URL`. WS Origin presented by desktop = `file://` (`ws-origin.ts:25`); ws-gateway and auth-svc `origin.py` explicitly allow `file://*`/`null` — non-browser clients can send any Origin, so Origin is not a security boundary for desktop (backend reviewers: note).
Desktop tests: 45 test files, ~449 `it/test` cases (grep-count), 1 conditional skip (`foreground-win32.test.ts:62` `it.skipIf(win32)`), 0 `.todo`. Runs in CI via `npm test --workspaces` (`ci.yml:533`); `desktop` test script runs `electron/install.js` first. Packaged-app launch smoke: none.
Build artifacts present locally (untracked): `apps/desktop/release/` (1.1 GB; v0.1.1 win/linux), `release-macos-linux-build/` (868 MB; unsigned mac zips 0.1.0), both gitignored.
Release scripts: `scripts/check-packaged-fuses.mjs`, `check-packaged-renderer.mjs`, `check-release-artifacts.mjs`, `publish-desktop.sh`, `publish-second-source-manifest.mjs` (pushes `manifest.json` to a GitHub repo `AE-4pvt/blisswork-update-manifest`), `regen-update-manifest.mjs`, `desktop-build-macos-linux.sh`, `publish-macos-testing-builds.sh`. Workflows (git root): `release.yml` (push Prod-Sid / tag / dispatch), `release-macos.yml` (dispatch; validate|release), `build-msix.yml` (dispatch).
Live feed on this VM: `/home/ubuntu/BlissWork/downloads` (root-owned, bind-mounted ro at `/srv/downloads` into nginx, `docker-compose.prod.yml:245`): win exe, linux AppImage+deb, two unsigned mac test zips, `latest.yml`, `latest-linux.yml`, `SHA256SUMS.txt`; no `latest-mac.yml`.
Mobile (`apps/mobile`, 58,666 LOC TS/TSX in `src/`, 1,942 LOC Kotlin in 19 files): RN 0.86.3, Expo ~57, new arch, Hermes; id `com.mayank2109.blissworkmobile`, scheme `blisswork`; keychain via react-native-keychain; LiveKit RN for calls/meetings; FCM direct (not Expo push), notification-svc `/api/v1/devices`; endpoints: auth/tasks/notifications/messaging/telemetry under `https://app.blissworknetwork.com/api/<svc>`, `wss://app.blissworknetwork.com/ws`. Env: `EXPO_PUBLIC_API_HOST` (dev only), Gradle `BLISSWORK_UPLOAD_STORE_FILE/_STORE_PASSWORD/_KEY_ALIAS/_KEY_PASSWORD`. EAS project id in `app.json:extra.eas.projectId` (public identifier). Native modules: IncomingCall, ChatNotification(s), AttachmentDownload (accepts http or https URLs), MeetingPip, ScreenSecurity.
Mobile tests: 123 test files, ~1,445 `it/test` + 22 `.each` blocks (grep-count, approximate); skipped: 1 conditional (`push/__tests__/pushChannels.test.ts:65` `it.skip` when Go file absent) + 1 `it.todo` (`navigation/__tests__/tabReset.test.tsx:254`). Kotlin: 0 unit tests. Jest runs in CI through workspaces; no Android/iOS build or instrumented test in CI.


## Investigator inventory — CI/CD, deploy & operations

#### CI/CD, deploy & operations (I)

- Prod host: VM `Blisswork-prod`, eth0 192.168.30.200/24, Docker 29.1.3 (apt `docker.service`, overlayfs), 29 GiB RAM (balloon), no swap, root `/dev/sda1` 290 G (200 G used, 90 G free). Docker: 66 images (42 GB, 21 GB reclaimable), 783 volumes (45 GB), build cache 23 GB. Sizes: pgdata 417 MB, kafkadata 65 MB, media_blobs 156 MB; Redis used 1.95 MB.
- Running prod containers (31): messaging-svc x2, task-svc x2, auth-svc x2, billing-svc x2, notification-svc x2, telemetry-svc x2, integrations-svc x2, sticky-svc x2, graph-gw x2, email-worker, sticky-relay, ws-gateway (singleton), doc-converter, postgres, redis, kafka, clamav, coturn, livekit, nginx, caddy. All `(healthy)`. Extra non-prod containers on same daemon: `test-pg`, `bliss-itest-kafka/redis/pg` (up), `ws-load-test-*` (exited). `.deploy/last-good` = `3d28c0ce`; HEAD = `56f4525a` (5 commits, 876 files, 19 migration files ahead, all unpushed/undeployed as of now; git status clean). `.deploy/rust-active` = doc-converter integrations-svc telemetry-svc sticky-svc sticky-relay email-worker.
- Published host ports: caddy 80/443, postgres 0.0.0.0:5432, livekit 7880/7881 (+UDP media), coturn 3478 on docker bridge IPs/loopback (turnserver listens on 172.21.0.1:3478/3479).
- Workflows (10): ci, rust-services, deploy-prod (workflow_run on CI), deploy-site, release (push), release-macos, build-msix, codeql, security-extra (gitleaks, semgrep, sbom), infra-policy. Dependabot covers pip/gomod/npm/docker/actions with 7-day cooldown.
- Deploy flow: `make prod-deploy` = guard -> flock -> fetch (ff-only) -> env/edge/preflight -> build images (or pull) -> caddy validate -> web build -> arm rollback -> provision DB roles -> `compose up -d core` -> health gates (<=60 s) -> publish web -> nginx -> caddy recreate -> smoke (node scripts/smoke-edge.mjs, smoke-web.mjs) -> tag latest -> `.deploy/last-good` marker -> prune. Migrations run at service boot (auth-svc/task-svc/etc. use pg advisory locks in `db.py`); there is no separate migration step, no pre-deploy backup.
- Host timers present: blisswork-vm-memory.timer (1 min), sysstat, certbot (snap) renew, logrotate, apt. No blisswork backup/retention timers. No cron.
- Env var NAMES relevant to ops (names only): `IMAGE_TAG`, `REGISTRY_PREFIX`, `DOMAIN`, `ACME_EMAIL`, `GRAFANA_ADMIN_PASSWORD`, `ALERTMANAGER_WEBHOOK_URL_FILE`, `BACKUP_DIR`, `BACKUP_READ_GID`, `BACKUP_ENCRYPTION_KEY`, `BACKUP_MANIFEST_SIGNING_KEY`, `DEPLOY_PUBLIC_IPS`, `RUST_SERVICES`, `HEALTH_TIMEOUT`, `DATA_KEK_PROVIDER`, `PUSHGATEWAY_URL`.
- GitHub secrets referenced: `VPS_HOST`, `VPS_USER`, `VPS_SSH_KEY`, `VPS_REPO_DIR`, `VPS_PATH`, `VPS_SITE_DIR`, `ES_USERNAME/PASSWORD/CREDENTIAL_ID/TOTP_SECRET`, `MAC_CSC_LINK/KEY_PASSWORD`, `APPLE_ID/APP_SPECIFIC_PASSWORD/TEAM_ID`, `TB_GOOGLE_API_KEY`; variable `RELEASE_MODE`.
- Jenkins pipeline exists (digest-based immutable releases, credentials `docker-registry`, `docker-registry-pull`, `prod-ssh`); it is the only path that avoids building on prod, but is not what GitHub triggers.


## Investigator inventory — Testing & verification

#### Testing & verification (J)

### Test inventory (static counts; counts of `def test_`/`func Test*`/`it(`/`#[test]`)
| Component | Files | Test fns | In GitHub CI? | In Jenkins? | Notes |
|---|---|---|---|---|---|
| services/auth-svc (py) | 111 | 1091 (649 integration) | unit+integration | unit | no cov threshold |
| services/task-svc | 65 | 446 (319 integ) | unit+integ | unit | |
| services/telemetry-svc | 42 | 354 (165 integ) | unit only | unit | integ never run, needs TELEMETRY_DATABASE_URL |
| services/email-worker | 28 | 214 | unit | unit | no integration dir |
| services/integrations-svc | 32 | 169 (44 integ) | unit leg broken (TEST-03) + integ | unit | |
| services/billing-svc | 18 | 170 (127 integ) | unit+integ | NOT run | |
| services/sticky-svc | 13 | 84 (47 integ) | NOT run | unit only | |
| services/doc-converter (py) | 3 | 28 | yes (docker job) | no | |
| services/shared (py, 14 pkgs) | ~21 | ~200 | 4 of 14 pkgs | no | TEST-06 |
| services/messaging-svc (Go) | 227 | 1139 (428 need PG) | yes -race, PG tests skip | yes no -race | TEST-01 |
| services/notification-svc | 24 | 97 (51 need PG) | yes | yes | |
| services/ws-gateway | 52 | 325 | yes; Redis job vacuous | yes | TEST-02 |
| services/region-bridge, sticky-relay | 2+2 | 12+5 | NO | yes | |
| services/shared Go (jwtauth 13, authzver 18, workermetrics) | 8 | ~35 | NO | NO | kafkaauth/internalauth/backoff: 0 tests |
| rust-services crates (14) | ~50 | 252 (28 ignored) | cargo test + 6 live runners | no | |
| rust-services services (12) | ~270 | 1440 (~250 ignored) | cargo test only | no | TEST-05 |
| packages/app | 253 | 2240 | yes (vitest jsdom) | yes | |
| packages/shared | 42 | 261 | yes | yes | |
| packages/ui | 6 | 42 | yes | yes | |
| apps/desktop | 45 | 468 | yes (downloads electron binary first) | yes | |
| apps/mobile (jest) | 123 | 1467 | yes via npm workspaces | no | |
| apps/web | 3 | 31 | NO (no test script) | NO | TEST-09 |
| services/graph-gw | 6 (+2 .node.mjs) | 18 | vitest only; .node.mjs only `make test` | yes | |
| scripts/tests + scripts/ci | 6 | 92 | 2 of 4 tests files | scripts/ci only | TEST-16 |
| loadtest/ | k6 scripts only | 0 | NO | NO | TEST-13 |
| contracts/ws-ticket | vector.json + generator | consumed by 1 Go test | yes (if compiled) | yes | |
Totals: Python ~2753 test fns, Go ~1650, Rust ~1690, JS/TS ~4500.

### CI/Pipeline map
- `ci.yml` (name "CI", on push Prod-Sid + PRs): lint-python (ruff, 8 paths), lint-go (5 modules), lint-js (tsc, eslint, check-migrations, check-locales, check-no-office-readers, check-jenkins-images, check-alertmanager-prod), migration-backcompat (PR only), build-frontend, test-python (6 svcs, `-m "not integration" --cov=app`), test-python-shared (4 pkgs), test-integration (auth, integrations, task, billing; `-m integration`, testcontainers), test-go (5 modules `go build` + `go test -race -count=1 ./...`), test-go-integration (ws-gateway Redis, vacuous), test-go-s3 (MinIO, OK), test-doc-converter, test-js (`npm test --workspaces --if-present`), test-scripts, security-trivy-fs (blocks CRITICAL), security-trivy-image (non-blocking), security-go (govulncheck, 7 modules), security-python (pip-audit, 7 svcs), security-npm (`scripts/audit-gate.mjs`), e2e (compose + seed + `npm run test:authz` + `test:internal-token-identity`, needs lint-js,test-go).
- `rust-services.yml`: path-filtered; rust-first-policy, checks, doc-converter, shared-crates, sticky-relay (not deploy-gating; never executed per its own header).
- `deploy-prod.yml`: `workflow_run` of "CI" success or manual dispatch → `ssh … make prod-deploy` (or release-build/release-sync when RELEASE_MODE=sync). `security-extra.yml` (gitleaks, semgrep, SBOM), `infra-policy.yml` (`check-resource-policy.py`), `codeql.yml`, `release*.yml`, `build-msix.yml`, `deploy-site.yml`: no unit tests.
- Jenkinsfile Quality Gate (parallel, failFast): eslint + typecheck + npm test for 6 JS workspaces (web has no test script; mobile excluded), `go vet && go test` for messaging-svc ws-gateway sticky-relay region-bridge notification-svc (no -race, no DB), pytest `-m "not integration"` for auth task sticky email-worker telemetry integrations, `node --test scripts/ci/*.test.mjs`; then image build/scan/security gate/deploy approval. `unstable` at Jenkinsfile:846 when SECURITY_GATE=report-only.
- Makefile: `make test` (npm test + 3 .node.mjs + scripts tests + check scripts + `node --test scripts/ci/*.test.mjs`), `check-node-tests`, `check-ci-scripts`, `check-migrations`, `check-i18n`, `check-office-readers`, `check-jenkins-images`, `check-alertmanager-prod`; `prod-smoke` -> `scripts/smoke-edge.mjs` + `smoke-web.mjs`. `make prod-deploy` runs no tests.

### Env var names read by tests (not provided by CI unless noted)
`MESSAGING_TEST_DATABASE_URL`, `MESSAGING_MW_TEST_DATABASE_URL`, `MESSAGING_API_TEST_DATABASE_URL`, `MESSAGING_SNAPSHOT_DATABASE_URL`, `MESSAGING_SNAPSHOT_APPLIED_DATABASE_URL`, `MESSAGING_TEST_KAFKA_BROKERS`, `NOTIFICATION_TEST_DATABASE_URL`, `WS_GATEWAY_TEST_REDIS_URL`, `WS_GATEWAY_TEST_KAFKA_BROKERS`, `KAFKA_TEST_BROKERS`, `S3_TEST_ENDPOINT`/`S3_TEST_BUCKET` (CI sets), `CLAMAV_TEST_ADDR`, `CLAMAV_HARDENED_ADDR`, `LIVEKIT_REAL_API`, `TEST_DATABASE_URL`, `ADMIN_TEST_DATABASE_URL`, `AUTHZ_TEST_REDIS_URL`, `OUTBOX_PG_DSN`, `TELEMETRY_DATABASE_URL`, `P8_TASK_DB_URL`, `P8_TASK_DB_ADMIN_URL`, `REAL_BACKUP_DIR`; CI-only (unused by code): `REDIS_TEST_URL`.

### Test infra
- `tools/dev/python-svc-sandbox.sh <auth-svc|billing-svc|sticky-svc|integrations-svc|task-svc|(telemetry-svc dir also accepted)> [pytest args]` — first run does an online `pip install --target` of requirements+dev into `~/.cache/bliss-svc-site/<svc>-cp313` (exists for auth, billing, integrations, sticky, task, telemetry); tests run on a `docker --internal` net with tmpfs PG17 + Redis 7.4 (injects TEST_DATABASE_URL, ADMIN_TEST_DATABASE_URL, AUTHZ_TEST_REDIS_URL, OUTBOX_PG_DSN; NOT TELEMETRY_DATABASE_URL); needs ≥10 GiB MemAvailable (host: 28 GiB total, ~19 GiB available at time of check); no docker socket so testcontainers cases error/skip.
- `tools/dev/python-test.sh`, `docs/billing/DONATION/tools/sandbox-test.sh` (stale: billing/auth only, references a donation-era image tag `3d28c0ce`), `scripts/go-pg-tests.sh`, `rust-services/tools/dev/{cargo.sh,itest-infra.sh,audit.sh}`, `scripts/ci/backup-restore-selftest.sh`, `scripts/test-vm-memory-monitor.sh`.
- Docker compose test/dev files: `docker-compose.yml` (dev/e2e), `docker-compose.ws-load.yml`, `docker-compose.billing-staging.yml`, `docker-compose.crossregion.yml`, `docker-compose.extmail.yml`, `docker-compose.recording.yml`.
- Host toolchain: only node v22.22.1, npm, python3.14.4, docker; NO go, cargo, pytest on host (tests must go through docker wrappers).
- Contracts: `contracts/ws-ticket/{vector.json,gen_vector.py}` (Go consumer only), `scripts/check-meeting-lifecycle-contract.py` (broken).

### Safe commands for the lead (none were run by me)
Read-only, no install, no Docker, host node/python only:
- `cd /home/blisswork/projects/Bliss-Work/Bliss-Work && node --test scripts/tests/ci-regressions.test.mjs scripts/tests/deepmerge-security.test.mjs scripts/ci/*.test.mjs` (stubs only; deepmerge test needs node_modules present — it is)
- `node --test services/graph-gw/test/routeLabels.node.mjs services/graph-gw/test/shutdown-config.node.mjs infra/observability/tests/prometheus-discovery.node.mjs` (= `make check-node-tests`)
- `python3 scripts/tests/test_send_alert.py -v`; `python3 -m unittest tests.test_spec -v` (cwd services/doc-converter)
- `bash scripts/ci/check-rust-first.sh && bash scripts/ci/check-rust-first.test.sh`
- Static checkers: `node scripts/check-migrations.mjs`, `node scripts/check-locales.mjs`, `node scripts/check-no-office-readers.mjs`, `node scripts/check-jenkins-images.mjs`, `node scripts/check-alertmanager-prod.mjs`, `python3 scripts/check-resource-policy.py`, `BASE_REF=<sha> node scripts/check-migration-backcompat.mjs`
Heavier / use only on a non-prod host or with owner OK (resource risk on this VM):
- Python (sandboxed, throwaway PG/Redis): `tools/dev/python-svc-sandbox.sh task-svc` ; `... auth-svc tests/integration -m integration -p no:cacheprovider` (needs TEST_DATABASE_URL which the runner sets); first-run needs network for pip.
- Go DB tests: `scripts/go-pg-tests.sh messaging-svc ./internal/store/` and `scripts/go-pg-tests.sh notification-svc` (docker, golang:1.26-alpine, throwaway PG17).
- Rust: `rust-services/tools/dev/cargo.sh test --workspace --locked` (memory guard; one agent at a time — prod VM crashed under parallel Rust work); ignored tests via `rust-services/tools/dev/itest-infra.sh test -p <svc> -- --ignored` (infra already up as bliss-itest-*) or each `tests/run-*.sh`.
- JS: `npm test --workspaces --if-present` (desktop's script downloads the Electron binary), single workspace: `npm run test -w @taskboard/app`.
- ws-gateway/Go unit on non-prod host: `cd services/ws-gateway && go vet ./... && go test -race -count=1 ./...`.
- NOT safe here: `docker compose up` e2e (`npm run seed`, `test:authz`), `loadtest/*.sh`, `ci-gate.sh`, `backup-restore-selftest.sh` (6-10 min Docker), raw `pytest -m integration` (testcontainers on the prod docker daemon).


## Investigator inventory — Tenant isolation (handler-level)

#### Tenant isolation (handler-level) (L)

- Prod tag for messaging-svc (2 replicas), billing-svc (2), task-svc (2): `task-board/<svc>:3d28c0ce`, created 2026-12-05 07:21 UTC. Mounted edge config: `infra/caddy/Caddyfile.internal` (site `http://:8088` for app.blissworknetwork.com; blocks `*/metrics`, `*/openapi.json`, `*/docs*`, `*/internal/*` with 404; routes `/api/<svc>/*` with prefix strip to `auth-svc:8001 task-svc:8002 notification-svc:8003 messaging-svc:8004 integrations-svc:8005 telemetry … sticky … billing-svc:8010`).
- Public (non-/api/v1) messaging-svc routes: `/media/{id}`, `/media/{id}/preview`, `/recordings/{id}` (HMAC-signed link), `/ext-mail/oauth/callback/{provider}`, `/livekit/webhook` (body signature), `/healthz`, `/readyz`, `/metrics` (unauthenticated in-service; edge blocks `*/metrics`).
- billing-svc routes: `/api/v1/billing/{balance,ledger,balance/reconcile,packages[/{id}],pricing[/{key}],purchases[/quote|/{id}|/{id}/retry|/{id}/confirm],donations[...]}`, `/internal/v1/billing/orgs/{org}/init|memberships/{user}`, `/internal/v1/billing/donations/{pending,{id},apply}`, `/webhooks/razorpay`.
- Tables without RLS (computed by comparing CREATE TABLE vs ENABLE/FORCE/apply_org_isolation across migrations; heuristic parser, scripts in scratchpad `rls.py`/`rls2.py`): billing-svc: all tables (billing_accounts, credit_ledger, credit_purchases, credit_purchase_attempts, credit_packages, billing_pricing, platform_operators, org_billing_state, org_membership_billing, org_low_balance_alert_state, billing_renewal_runs, membership_renewal_runs, fx_rate_cache, support_donations*, outbox). messaging-svc: `task_discussions` (org_id), `idempotency_keys` (user_id), `message_delivery` (no org_id), `outbox`, `consumed_events*`. task-svc: `outbox`, `consumed_events` only. integrations-svc: `consumed_events`, `outbox`, `webhook_events`. sticky-svc: `consumed_events`, `outbox`. telemetry-svc: `consumed_events`, `meeting_sync_state`. email-worker: `email_consumed`, `mail_transport`. auth-svc: `admin_*`, `billing_feed_*`, `billing_sync_runs`, `deleted_orgs`(org_id), `identities`(user_id), `refresh_tokens`(user_id), `roles`, `routing_directory`, `site_capacity`, `outbox` — not reviewed at handler level (auth-svc is another investigator's scope).
- Env var names seen: MESSAGING_INTERNAL_TOKEN (messaging internal secret), settings.internal_token / messaging_internal_token (task-svc, billing-svc), RAZORPAY_WEBHOOK_SECRET (not set in .env.prod per name grep).
- Docker image/tag now differs from git branch tip Prod-Sid (56f4525a): deployed code == 3d28c0ce; the repo working tree was reset to it by another session at ~07:2x UTC.

