# Observability — Alerting: rules, Alertmanager, activation, worker metrics

## Purpose

Single reference for BlissWork's Prometheus alert rules, Alertmanager routing, the state of production alerting, the procedure to activate it, and the worker-runtime metrics contract. It covers the alerting wiring only; the threat model and controls are in [SECURITY.md](SECURITY.md).

**Headline status (Observed 2026-11-05, read-only on the production host; not re-observed since).** Production Prometheus has **32 alert rules loaded** (config loaded 2026-09-29). Production Alertmanager still mounts the **dev sink** config (its webhook returns 404). **No alert reaches a human in production**, and recreating the container is not enough: the host webhook secret is not a valid URL. Phases 8 and 9 corrected and tested the rule files and prepared the activation plan in the repository; **no production change was ever applied** (Phase 9 verdict: **Blocked**). Whether anything changed on the host after 2026-11-05 is **Unknown**; treat every rule not in the loaded-32 set as "defined in git, not firing".

## Scope

In scope: the rule files in `infra/observability/prometheus/rules/`, `infra/observability/prometheus.yml`, `infra/observability/alertmanager/*`, the observability exporters/collector as they affect alerting, the Phase 8 (remediation) and Phase 9 (activation, Stage A) outcomes, and the worker metrics contract. Out of scope: Grafana dashboards, Loki/Tempo operations (see [operations/DEPLOYMENT_AND_INFRASTRUCTURE.md](operations/DEPLOYMENT_AND_INFRASTRUCTURE.md) §5/§5.1), VM memory monitor internals (a separate `docs/operations/vm-memory-monitoring.md`).

Vocabulary used for evidence: **Prepared** (written, not run) · **Validated offline** (scratch, no production contact) · **Observed** (read-only on the live host, with date) · **Applied** (changed production — *none ever*) · **Human receipt confirmed** (*never achieved*).

## Where things live

| Thing | Path |
| --- | --- |
| Prometheus scrape + `rule_files` (glob `/etc/prometheus/rules/*.yml`) + `alerting` | `infra/observability/prometheus.yml` |
| Rules: auth, rate limiting, 5xx, availability | `prometheus/rules/security.yml` |
| Rules: Postgres/Redis/Kafka/containers/disk saturation, Alertmanager meta | `prometheus/rules/saturation.yml` |
| Rules + 6 recording rules: ws-gateway fan-out, capacity, media | `prometheus/rules/gateway.yml` |
| Rules: outbox, consumers, delivery latency, auth rate limits | `prometheus/rules/eventpipeline.yml` |
| Rules: owner-governance authz/audit-archive | `prometheus/rules/authorization.yml` |
| Rules: AEIV billing sync | `billing_sync.yml` (the donation rule files `donations.yml` / `donations_razorpay.yml` were removed 2026-12-05) |
| Rules: external mail, meeting lifecycle, call media quality, VM memory | `extmail.yml`, `meetings.yml`, `calling_quality.yml`, `vm_memory.yml` |
| Alertmanager config — dev / prod | `alertmanager/alertmanager.yml` (dev sink) / `alertmanager/alertmanager.prod.yml` |
| promtool unit tests | `infra/observability/tests/rules/*.test.yml` (`alert_rules`, `billing_sync_rules`, `meeting_rules`, `vm_memory_rules`) |
| Compose services (`prometheus`, `alertmanager`, `pushgateway`, …) | `docker-compose.yml` (profile `observability`), `docker-compose.prod.yml` |
| Guards | `scripts/check-alertmanager-prod.mjs`, `scripts/preflight-alertmanager-webhook.mjs`, `scripts/synthetic-call-check.mjs` (pushes to the Pushgateway), `scripts/vm-memory-monitor.sh` |

Production mounts: `prometheus/rules` is a **directory bind (live)**; `prometheus.yml` and `alertmanager*.yml` are **single-file binds (by inode)** — editing the host file does not reach the running container; only a recreate re-mounts it.

## Rule counts and loaded-in-production state

Counts verified in this consolidation (2026-12-04) with `grep '- alert:'` per file against the working tree.

| Moment | Tracked alert rules | Loaded in production | Evidence |
| --- | --- | --- | --- |
| Doc update 2026-08-27 | 32 (security 7 + 3 other files) | (all, then) | doc-accuracy fix |
| Phase 7 start | 72 | 32 | Phase 7 evidence |
| Phase 8 start | 75 (other sessions added rules) | 32 | `GET /api/v1/rules` vs files, 2026-11-05 |
| Phase 8 end | **79** (+`RedisRejectingConnections`, `RedisUnreachable`, `AlertmanagerDown`, `AlertmanagerNotificationsFailing`) | 32 | 46 warning / 33 critical |
| Phase 9 end (repo only) | **81** (+`ContainerMemoryHighNoLimit`, `ContainerTelemetryMissing`) | 32 | 25 promtool cases pass; 5 files: gateway 28, saturation 22, eventpipeline 16, authorization 8, security 7 |
| Working tree 2026-12-04 | **125** (HEAD: **129**) | 32 (last observed 2026-11-05) | below |

Current per-file counts (2026-12-05, after the donation rule files were removed; counted with `grep -c '^ *- alert:'`): `gateway` 28, `saturation` 22, `eventpipeline` 16, `backup` 14, `vm_memory` 12, `billing_deletion` 11, `extmail` 10, `authorization` 8, `billing_sync` 7, `security` 7, `meetings` 5, `calling_quality` 2 = **142**. Rules added after Phase 9 (extmail, meetings, calling_quality, vm_memory, billing_sync, billing_deletion, backup) were never in any Phase 8/9 inventory and are **not loaded** in production. The earlier donation variants (HEAD 6+6, working tree 4+4) no longer exist. The "67 tracked / 32 loaded" figure previously quoted in `docs/README.md` is obsolete.

The 32 loaded rules (Observed 2026-11-05; identical to the Phase 8 "Loaded = yes" column):
- `security.yml` (7): all.
- `saturation.yml` (13): `PostgresConnectionsHigh`, `PostgresConnectionsCritical`, `PostgresCacheHitRatioLow`, `PostgresDeadTuplesHigh`, `RedisMemoryHigh`, `RedisMemoryCritical`, `RedisRejectingWrites` (old defective expression), `KafkaConsumerLagHigh`, `KafkaConsumerLagGrowing` (old expressions), `ContainerCPUThrottled`, `ContainerMemoryNearLimit` (old defective expression), `ContainerOOMKilled`, `HostDiskFillingUp`.
- `gateway.yml` (8): `WSGatewayCrossNodeDeliveryUnroutable`, `…CrossNodePushFailing`, `…RefusingConnectionsAtNodeCap`, `…PerUserCapHit`, `…SheddingSlowConsumers`, `…OutboxWriteErrors`, `…RedisSlow`, `…TurnUnavailable`.
- `eventpipeline.yml` (4): `OutboxDeadLettered`, `OutboxDeadLetterBacklog`, `OutboxNotDraining` (old defective expression), `AuthRateLimitingSaturated`.

Ten of the 32 loaded rules differ from repository text; three differ in **meaning** (`RedisRejectingWrites`, `OutboxNotDraining`, `ContainerMemoryNearLimit` — corrected in the repository in Phase 8/9, still defective in production until a reload), seven only in label order/number formatting. Phase 8 classification of the 79 rules: safe 62, new-safe 4, defective-FIXED 3, valid-but-metric-absent 8, blind 2. **Silence from a blind rule is not health.**

## Alert catalogue

Columns: **Prod** = `L` loaded in production (2026-11-05), `N` defined only in tracked files (not loaded), `L*` loaded but the loaded expression is the old defective one. `for` = hold time. **Blind** = metric source absent in production; **dormant** = counter is born on first event. Owner of every tracked rule file: platform/infra, except `authorization.yml` (owner-governance work stream; runbook [operations/OWNER_GOVERNANCE.md](operations/OWNER_GOVERNANCE.md), which now exists). All 12 rule files pass `promtool check rules` as of Phase 9 (the five Phase 8/9 files; the later ones were not re-checked here). "Live eval" statements are from 2026-11-05 read-only instant queries of all 81 then-existing expressions: **0 evaluation errors; true at that instant only: `HostDiskFillingUp`, `ConsumerDeadLettersPending`, `ContainerTelemetryMissing`, `AlertmanagerNotificationsFailing`**.

### `security.yml` — auth, rate limiting, error rate, availability (all `L`)

| Alert | Fires when | for | Sev |
| --- | --- | --- | --- |
| `AuthCredentialStuffingBurst` | auth-svc rejects >1 req/s (exact 401) on `/auth/login` or `/auth/refresh` | 2m | warning |
| `AuthCredentialStuffingHigh` | same, >10 req/s (active attack) | 1m | critical |
| `RateLimitRejectionsSpike` | messaging-svc/notification-svc/ws-gateway return >1 req/s HTTP 429 | 2m | warning |
| `PythonRateLimitRejectionsSpike` | auth-svc/task-svc return >1 req/s HTTP 429 | 2m | warning |
| `ServiceHigh5xxErrorRate` | a service's 5xx ratio >5% | 5m | warning |
| `ServiceCritical5xxErrorRate` | 5xx ratio >20% | 2m | critical |
| `CoreServiceDown` | `up == 0` for auth-/messaging-/task-svc | 1m | critical |

### `saturation.yml` — ceilings this deployment hits first

| Alert | Fires when / action | for | Sev | Prod |
| --- | --- | --- | --- | --- |
| `PostgresConnectionsHigh` / `Critical` | pooled connections >60% / >85% of `max_connections` | 5m / 2m | warning / critical | L |
| `PostgresCacheHitRatioLow` | buffer cache hit ratio <95% (working set outgrew `shared_buffers`, or scanning query) | 15m | warning | L |
| `PostgresDeadTuplesHigh` | a table >5M dead tuples (autovacuum losing). **Blind**: postgres-exporter connects only to DB `postgres`, so `pg_stat_user_tables_*` never covers app tables; v0.17.1 does not fix it (see Exporters) | 30m | warning | L |
| `DbPoolNearExhaustion` | a Python service's SQLAlchemy pool >90% checked out (`pool_size`+`max_overflow`); next is `TimeoutError` | 5m | warning | N |
| `MessagingDbPoolNearExhaustion` | messaging-svc pgx pool >90% of `MaxConns` acquired (primary sized 10) | 5m | warning | N |
| `MessagingDbPoolAcquireFailuresSustained` | callers cancelled waiting for a pool connection — requests failing, not queueing | 5m | critical | N |
| `RedisMemoryHigh` / `Critical` | used memory >75% / >90% of `maxmemory` (writes about to fail, `noeviction`) | 10m / 2m | warning / critical | L |
| `RedisRejectingWrites` | `sum by (instance) (increase(redis_errors_total{err="OOM"}[5m])) > 0`. **Corrected Phase 8**: the old expression watched `redis_rejected_connections_total` (only `maxclients` refusals) and could never fire for a full Redis. Proven in isolated Redis+exporter+Prometheus; unit-tested. Limitation (pinned by a test): `increase()` misses the *first* OOM of a series born non-zero; sustained OOM is caught | 1m | critical | L* |
| `RedisRejectingConnections` | `rate(redis_rejected_connections_total[5m]) > 0` — refusals at `maxclients` (the old expression under an honest name). Phase 8 | 1m | critical | N |
| `RedisUnreachable` | `redis_up == 0 or up{job="redis"} == 0`. Phase 8 | 2m | critical | N |
| `KafkaConsumerLagHigh` | a group >10,000 messages behind. Phase 9: `auth-routing-*` excluded (cross-region routing consumer; auth-svc starts it only when `SITE_ENDPOINT_MAP` is set, so on this single-site deployment it has zero members while the capacity reporter adds ~2.9k events/day; 17,436 behind on 2026-11-05, benign by design). **Remove the exclusion on a multi-site deployment** | 10m | warning | L* |
| `KafkaConsumerLagGrowing` | lag grew >50,000 in 30m (not self-recovering); same exclusion | 5m | critical | L* |
| `ContainerCPUThrottled` | CFS-throttled on >25% of periods (latency without high utilisation). **Blind**: cAdvisor exports no `container_cpu_cfs_*` for Docker containers | 10m | warning | L |
| `ContainerMemoryNearLimit` | container with an **enforced** limit (`> 0` and `< 1e15`; cgroup v2 reports 0, v1 ~9.2e18 for "unlimited") within 10% of it. Old expression divided by 0 → +Inf → **56 false criticals**. **Blind** until cAdvisor exports containers | 5m | critical | L* |
| `ContainerMemoryHighNoLimit` | named container with **no** enforced limit uses >50% of host memory (`unless on(id,name,instance,job) (limit > 0 < 1e15)` so a missing limit series is still evaluated). The 50% is a judgement, not a measured baseline. Phase 9. **Blind** until cAdvisor sees containers | 10m | warning | N |
| `ContainerTelemetryMissing` | cAdvisor `up == 1` and `absent(container_memory_working_set_bytes{job="cadvisor",name!=""})` — every `container_*` rule is silently blind. **Fires on first reload** (REAL observability gap). Phase 9 | 15m | warning | N |
| `ContainerOOMKilled` | any container OOM-killed in 15m (blind for Docker containers; can still fire for systemd cgroups, labelled by `id`) | 0s | critical | L |
| `HostDiskFillingUp` | root volume (shared by Postgres/Kafka/Redis/media/logs) >80% full. **REAL**: 98.6% on 2026-11-05 | 15m | warning | L |
| `AlertmanagerDown` | `up{job="alertmanager"} == 0` — alerts generated and going nowhere. Phase 8 (`observability-meta`) | 5m | critical | N |
| `AlertmanagerNotificationsFailing` | `sum by (integration) (rate(alertmanager_notifications_failed_total[10m])) > 0` — signature of a webhook secret that is not a valid URL: **a container reporting "ready" can still fail every notification**. True on 2026-11-05 only because the dev sink 404s; clears once Alertmanager is recreated. Phase 8 | 10m | critical | N |

The memory alert was split in Phase 9 into three questions it conflated: near an *enforced* limit (`NearLimit`), high with *no* limit (`HighNoLimit`), and no per-container data at all (`TelemetryMissing`). Against live data the old rule matched 56 series, the corrected one 0.

### `vm_memory.yml` — VM memory backstop (all `N`)

The per-container memory caps were removed, so these are the memory backstop. Thresholds are set once in `/etc/default/blisswork-vm-memory`, not in the rules. Metrics come from `scripts/vm-memory-monitor.sh` via node_exporter's textfile collector — **not running in production** as of 2026-11-05; until then the same levels go to `journalctl -t blisswork-vm-memory` (see `docs/operations/vm-memory-monitoring.md` and [operations/memory-reservations.md](operations/memory-reservations.md)).

| Alert | Fires when | for | Sev |
| --- | --- | --- | --- |
| `VMMemoryAvailableLow` / `VMMemoryAvailableCritical` | `blisswork_vm_memory_level` == 1 (MemAvailable < warning, default 16 GiB) / == 2 (critical, 8 GiB) | 2m / 1m | warning / critical |
| `VMMemoryEmergency` | level >= 3 (OOM kill or sustained severe pressure) | none | critical |
| `VMOomKill` | kernel OOM kill in 10m | none | critical |
| `VMMemoryBalloonShrinking` | MemTotal >10% below its 1h max (hypervisor balloon) | 5m | warning |
| `VMBalloonReclaimingFast` | balloon taking memory faster than the configured rate | 1m | warning |
| `VMMemoryBelowExpectedSize` | VM smaller than its configured size | 5m | warning |
| `VMReservationsInactive` | container memory reservations configured but not in effect | 10m | warning |
| `VMSwapHeavilyUsed` | swap >50% used | 10m | warning |
| `VMTmpfsHoldingMemory` | RAM-backed filesystems >15% of RAM with no swap | 10m | warning |
| `VMMemoryMonitorStale` / `VMMemoryMonitorAbsent` | monitor stopped writing for >5m / no metrics at all | none / 10m | warning |

### `gateway.yml` — ws-gateway fan-out, cross-node delivery, capacity, media

Six recording rules (`ws:fanout_discarded:ratio`, `ws:fanout_discarded:ratio_by_instance`, `ws:outbox_writes:rate`, `ws:redis_ops:rate_by_purpose`, `ws:node_fanout_remote:ratio`, `ws:route_cache:hit_ratio`) make fan-out cost and cache effectiveness visible over time (not faults; they give "did routed fan-out help" a before/after answer). All 28 alerts' metrics are defined in `services/ws-gateway/internal/metrics/metrics.go`, were present in live Prometheus (2026-11-05) from the single `ws-gateway:8080` target (up), evaluated without error, and none was firing. The `WSRouted*` alerts and routed-mode metrics only matter if routed fan-out is on (it was off). Only **8 of 28 are loaded**; the 20 delivery-group rules — including the ones that detect WebSocket Phase 4 failure modes (parking, backlog, consumer-paused) — are **inert in production until a reload**. Runbook gap: 20 of the 28 have no entry in the WebSocket deployment runbook §10 (8 delivery alerts documented in its recovery section, `WSGatewayRedisSlow` only for capacity); all are catalogued here.

| Alert | Fires when | for | Sev | Prod |
| --- | --- | --- | --- | --- |
| `WSGatewayCrossNodeDeliveryUnroutable` | >50% of cross-node RTC/presence recipients unroutable (usual cause: `WS_ADVERTISE_ADDR` unset on a multi-pod fleet — silent otherwise) | 15m | critical | L |
| `WSGatewayCrossNodePushFailing` | >10% of gateway-to-gateway pushes erroring (pod connectivity or `TB_INTERNAL_TOKEN` mismatch) | 10m | warning | L |
| `WSGatewayRefusingConnectionsAtNodeCap` | any socket refused with 1013 at `WS_MAX_CONNECTIONS` | 2m | critical | L |
| `WSGatewayPerUserCapHit` | sustained refusals at `WS_MAX_CONNS_PER_USER` (client reconnect loop, not capacity) | 10m | warning | L |
| `WSGatewaySheddingSlowConsumers` | sockets dropped for full send buffers, >1/5m | 10m | warning | L |
| `WSGatewayOutboxWriteErrors` | replay-outbox writes to Redis failing (usually `RedisMemoryCritical`) | 5m | critical | L |
| `WSGatewayRedisSlow` | Redis p99 >50ms for a purpose | 10m | warning | L |
| `WSGatewayClientsNotRenewingTokens` | >half of token renewals end in an expiry close; only while `ws_token_renew_lead_seconds` > 0 | 20m | warning | N |
| `WSGatewayTurnUnavailable` | ICE credentials issued STUN-only (no `TURN_SECRET`/`TURN_URLS`) — ~10-20% of calls fail behind symmetric NAT with no error rate moving | 15m | critical | L |
| `WSGatewayPersistBacklog` | events pushed live but replay-outbox write still owed (Kafka offsets held; Redis slow/down) | 2m | warning | N |
| `WSGatewayPersistStuck` | oldest such event >5m old — offsets not advancing | 2m | critical | N |
| `WSGatewayConsumeLagAgeHigh` | p95 event age at consumption >5s | 10m | warning | N |
| `WSGatewayDeliveryLatencyHigh` | p95 occurredAt → local socket push >1s | 10m | warning | N |
| `WSGatewayDeliveryAcksFailing` | delivery-ack batches to messaging-svc dropped | 10m | warning | N |
| `WSGatewayReplayHydrateFailing` | replay hydration failing; reconnecting clients refused replay | 10m | warning | N |
| `WSGatewayStageTimeouts` | timeouts in a delivery stage (fanout_persist/commit, ack_post, hydrate) | 15m | warning | N |
| `WSGatewayInternalPushRejected` | `/internal/push` rejecting (bad credential, unsigned, replayed, wrong role/type) | 5m | warning | N |
| `MessageDeliveryAckSlow` (eventpipeline.yml) | p95 message creation → recipient delivery-ack >10s (first end-to-end measure) | 15m | warning | N |
| `MessagingConsumerFallingBehind` (eventpipeline.yml) | a messaging consumer applies events >60s after production (p95) | 10m | warning | N |
| `WSGatewayClientFramesRejected` | refusing client frames (malformed/oversize/over-rate/duplicate/hello-budget) >1/s | 10m | warning | N |
| `WSGatewayFramesShedBehindSlowDependency` | per-connection frame queues full because hello/renew/signalling dependencies are slow | 5m | warning | N |
| `WSGatewayHelloSlow` | p95 hello (reconnect catch-up) >5s | 10m | warning | N |
| `WSGatewayPushShed` | routed mode: pushes to a slow pod shed (recovered from replay) | 10m | warning | N |
| `WSGatewayParkingDisabled` | `WS_FANOUT_PARK_TOPIC` empty on a fan-out consumer — unwritable recipient can hold its offset again | 10m | warning | N |
| `WSGatewayReplayFailing` | >5% of reconnect catch-ups end `unavailable` (Redis read or hydration) | 10m | warning | N |
| `WSGatewayRecipientsParked` | replay-outbox writes parked in the last 24h (stays firing for the outbox's useful life). Action: fix cause, run `outbox-redrive` | 1m | warning | N |
| `WSGatewayParkFailing` | parking itself failing (topic missing / Kafka producer down); offset held again | 5m | critical | N |
| `WSGatewayConsumerPaused` | a fan-out consumer stopped fetching (too many records uncommittable) — back-pressure, not idleness | 5m | critical | N |
| `WSRoutedConsumerStuck` | delivery-svc retried one record >5m; serial consumer blocked | 2m | critical | N |
| `WSRoutedLivePushAbandoned` | delivery-svc abandoned live pushes because routing lookup kept failing (events are in the outbox) | 1m | warning | N |

### `eventpipeline.yml` — outbox, consumers, rate-limit sanity

| Alert | Fires when / action | for | Sev | Prod |
| --- | --- | --- | --- | --- |
| `OutboxDeadLettered` | any messaging outbox row quarantined as unpublishable in 15m (user write returned 201, event never delivered) | 0m | critical | L |
| `PythonServiceOutboxDeadLettered` | a Python service quarantined outbox rows (any increase in 15m) — inspect that service's `outbox` table. **Dormant** (`outbox_dead_lettered_total` born on first dead-letter); sticky-svc scrape job not loaded in production | 0m | critical | N |
| `OutboxDeadLetterBacklog` | quarantined rows sat undelivered >10m | 10m | warning | L |
| `OutboxNotDraining` | nothing published for 15m while messaging-svc serves `POST`s (broker unreachable / topic missing). **Phase 8 fix**: traffic half used `messaging_http_requests_total`, which no service exports, so it could never fire; now `http_requests_total{job="messaging-svc",method="POST"}` | 15m | critical | L* |
| `OutboxOldestEventStale` | oldest *eligible* (not backed-off) unpublished row >30s | 2m | warning | N |
| `OutboxOldestEventStaleCritical` | …>300s; outbox not draining (broker-rejected deferred rows excluded) | 5m | critical | N |
| `OutboxRowsRejectedByBroker` | rows deferred because Kafka rejects their topic/record | 15m | warning | N |
| `OutboxListenerDown` | LISTEN/NOTIFY listener down (polling still delivers, with tick latency) | 10m | warning | N |
| `ConsumerStuckOnOneEvent` | a messaging consumer retrying one event >300s | 5m | warning | N |
| `PythonConsumerStuckOnOneEvent` | Python consumer's oldest in-flight event >1800s while its group has lag | 30m | warning | N |
| `PythonAuthRoutingConsumerStuck` | auth-svc routing consumer stuck >900s with lag | 15m | critical | N |
| `ConsumerDeadLettersPending` | unresolved `consumer_dead_letters` rows — run `redrive-dead-letters` after fixing the cause. **True on 2026-11-05**: one `messaging-svc` row (`task_projector`, `task.assigned`, partition 3 offset 8, `retries_exhausted`, 8 attempts, quarantined 2026-10-23, error "assignee has no projected email"); metadata read-only, payload untouched, **not deleted or re-driven**; a person's assignment mail was never sent; it would page every 4 h | 1h | warning | N |
| `ConsumerQuarantineSpike` | >5 events parked in 15m | 0m | critical | N |
| `AuthRateLimitingSaturated` | >half of auth-svc requests 429'd (real attack, or `TRUSTED_PROXY_HOPS` misconfigured into one shared global bucket) | 10m | warning | L |

### `authorization.yml` — owner-governance (8 rules, all `N`, HOLD)

`AuthzPublisherStalled` (critical, 1m), `AuthzPublishFailing` (critical, 5m), `AuthzFailClosed` (critical, 2m), `AuthzDegradedFallback` (warning, 10m), `OwnerNoticeEmailDeadLettered` (warning, 0m), `AuditArchiveNotConfigured` (warning, 1h), `AuditArchiveExportStalled` (critical, 5m), `AuditArchiveAuthdbGap` (critical, 0s). Seven depend on six metric families that had **0 series in production** on 2026-11-05 (`authz_publisher_last_success_timestamp_seconds`, `authz_publish_failures_total`, `authz_check_total`, `audit_archive_enabled`, `audit_archive_last_success_timestamp_seconds`, `audit_archive_authdb_gaps_total`) because the emitting code was undeployed — they can never fire until it is. `OwnerNoticeEmailDeadLettered` is live: `for: 0m` on any increase of the `email-worker-dlq` topic offset in 15m, so it would page on **any** email dead-letter, not only owner notices. Later, when governance deploys: `AuditArchiveNotConfigured` fires after 1h unless `AUDIT_ARCHIVE_DATABASE_URL` is configured; `AuthzPublisherStalled`/`AuthzFailClosed` are critical. **The file loads automatically through the `/etc/prometheus/rules/*.yml` glob on the first reload** — see the decision in [Activation procedure](#activation-procedure). **Status correction:** the Phase 8/9 reports called the file untracked and its runbook missing; as of 2026-12-04 it is **tracked at HEAD** and `docs/operations/OWNER_GOVERNANCE.md` exists.

### AEIV billing rules

Sources: the `blisswork_billing_sync_*` series billing-sync pushes to the Pushgateway after each 15-minute run, and auth-svc's `aeiv_webhook_rejected_total`. Unit test: `billing_sync_rules.test.yml`. There are no donation alert rules: BlissWork has no donation feature (see [billing/DONATIONS.md](billing/DONATIONS.md)).

`billing_sync.yml` (7, HEAD = working tree):

| Alert | Fires when | for | Sev |
| --- | --- | --- | --- |
| `BillingFeedIncomplete` | every run for an hour ended with events-feed pages unread (page budget spent) | 1h | warning |
| `BillingFeedCursorRefused` | AEIV answered `invalid_cursor`/`unknown_cursor` for a recorded checkpoint in 30m (read restarted, nothing lost) | none | warning |
| `BillingFeedLateEvents` | replay stored an event the forward read never saw (unexpected on the commit-ordered feed) | none | warning |
| `BillingSyncDegraded` | last runs degraded or failed (stalled alert covers a job that does not finish; this one a job that finishes badly) | 1h | warning |
| `BillingEventsNeedAttention` | any AEIV event from the last 7 days is conflict/orphaned/failed | 30m | warning |
| `AeivWebhookSignatureRejections` | >3 deliveries failed signature verification in 15m, summed over replicas (AEIV parks a 401 as dead) | none | warning |
| `AeivWebhookUnavailable` | any delivery answered 503 in 15m (secrets missing/malformed, or could not store) | none | critical |

### `extmail.yml` — external mail (10, all `N`)

`ExtMailScannerDown` (critical, 5m; `extmail_scanner_up == 0`, malware scanner unreachable), `ExtMailSyncFailing` (warning, 15m; sync failing broadly), `ExtMailAuthFailureBurst` (warning; >15 `auth_failed` sync runs in 1h — many mailboxes marked "reconnect needed"), `ExtMailOAuthCallbackFailures` (warning; >10 non-`connected|access_denied` OAuth results in 30m), `ExtMailMalwareQuarantined` (**info**; any infected attachment in 1h), `ExtMailSendsFailing` (warning; >10 failed sends in 1h), `ExtMailEntitlementLookupFailing` (warning; messaging-svc cannot reach auth-svc's entitlement endpoint: >5 errors and no `ok` in 30m), `ExtMailMassUnverifiedPause` (warning; >20 `entitlement_unverified` pauses in 1h), `ExtMailQuotaReached` (**info**; a mailbox stopped ingesting at its storage quota), `ExtMailAmbiguousSends` (warning; >5 sends with unconfirmed delivery in 1h). Only `ExtMailScannerDown` (5m), `ExtMailSyncFailing` and `ExtMailEntitlementLookupFailing` (15m) have a `for`; the rest fire on the first evaluation where the windowed `increase()` condition holds.

### `meetings.yml` — meeting lifecycle (5, all `N`)

`MeetingLifecycleTransitionsFailing` (warning, 10m; any lifecycle-rule failure in 10m, per `rule`), `MeetingPresenceReconcilerBlind` (warning, 15m; >5 reconcile `sfu_error` in 15m — messaging-svc cannot ask the SFU who is present), `MeetingDepartureWebhooksBeingLost` (warning, no `for`; >3 reconcile `closed` in 1h — LiveKit `participant_left` webhooks not reaching messaging-svc), `MeetingsEndedByRoomClosure` (**info**, no `for`; >3 `room_finished` terminations in 1h), `MeetingHeartbeatTimeoutsHigh` (warning, 15m; over half of recent call connections ended without saying goodbye). Tests: `meeting_rules.test.yml`.

### `calling_quality.yml` — call media quality (2 alerts + 3 recording rules, `N`)

Self-reported by receiving clients every ~15s through messaging-svc `POST /calls/{id}/telemetry` (`media_quality`); no per-call/per-user labels, so population signals — nothing pages, severity is **`ticket`**. Recording rules `calls:av_sync_offset_seconds:p95_15m`, `calls:audio_jitter_buffer_seconds:p95_15m`, `calls:media_rtt_seconds:p95_15m`. `CallAVSyncDrift`: p95 A/V offset >80 ms (target 40 ms) with >30 samples in 15m, for 20m. `CallAudioJitterBufferHigh`: audio jitter-buffer p95 >300 ms with >30 samples, for 20m. The synthetic call check (`scripts/synthetic-call-check.mjs`) pushes to the Pushgateway (host port 9099 in the dev stack; the prod Pushgateway is not profile-gated).

### Metric-label reality (why the rules look the way they do)

Both service families emit **exact numeric `status` codes**: Python (auth-svc, task-svc) via `prometheus-fastapi-instrumentator` 7.0.0 with `Instrumentator(should_group_status_codes=False)` (labels `handler`, `method`, `status`); Go (messaging-svc, notification-svc, ws-gateway) via a hand-rolled collector (labels `method`, `path`, `status`). `ServiceHigh5xxErrorRate`/`Critical` match `status=~"5.."` (the earlier `5xx|5..` form also tolerates a grouped class string). Prometheus adds `job="<service>"` and rules aggregate by `job`. Confirm labels against a real scrape before adding a rule.

## Alertmanager routing and receivers

| Config | Used by | Receiver | Behaviour |
| --- | --- | --- | --- |
| `alertmanager.yml` (dev) | `docker-compose.yml`; **also the config the production container still mounts (Observed 2026-11-05)** | `default` (webhook to an in-network sink, the otel-collector HTTP port) | Every alert to one sink. Production's sink returns **404** (`alertmanager_notifications_failed_total{integration="webhook"}` ≈ 0.01/s). ≈2.3 M notifications with 0 errors were observed earlier — "0 errors" there is not evidence of delivery |
| `alertmanager.prod.yml` | `docker-compose.prod.yml` (spec correct and guarded by `scripts/check-alertmanager-prod.mjs`) | `oncall` — one `webhook_configs` entry, `url_file: /etc/alertmanager/secrets/webhook_url`, `send_resolved: true` | Single route to `oncall` for critical, warning and unlabelled (`amtool config routes test`); no `continue`, no dropping catch-all. URL is outside git, outside the environment and outside `docker inspect` |

Timers (both): `group_by [alertname, job]`, `group_wait 30s`, `group_interval 5m`, `repeat_interval 4h`, `resolve_timeout 5m`. **Inhibition:** `critical` suppresses `warning` with equal `alertname`+`job`; every alertname is unique, so it matches nothing today (harmless; a job-wide inhibit would hide distinct problems, so it was not changed; the file comment that said "same service" was corrected in Phase 9). Alertmanager v0.27 has no per-webhook `timeout` (added in v0.28). No notification loop is possible (webhook is outbound). Slack (`slack_configs` with `api_url_file`), PagerDuty (`pagerduty_configs` `routing_key`, severity → urgency) and email (`email_configs`, SMTP smarthost) receivers are **not implemented** — only stubbed (commented) in the dev file; add them to `alertmanager.prod.yml` with secrets via files, and severity/category branches under `route.routes` (critical → PagerDuty, `category=security` also a SecOps Slack channel). New receivers need a matching `route` branch.

Environment: `ALERTMANAGER_WEBHOOK_URL_FILE` in `.env.prod` is the host path of the secret file (see `.env.prod.example`); `docker-compose.prod.yml` refuses to run **any** compose command without it (deliberate — the old config dropped alerts). The secret file should be mode 644 inside a 700 directory (the container runs as `nobody`).

### Why production alerting is not delivering (S12 and the secret)

1. The prod spec is correct, but the running container (`task-board-prod-alertmanager-1`, `prom/alertmanager:v0.27.0`, created **2026-09-08**) predates it and mounts the dev file. The Makefile `DEPLOY_*` lists deliberately exclude the observability stack, so no `make prod-deploy` ever recreated it.
2. A config reload cannot fix it: the single-file bind mount points at a different file; only a recreate re-mounts.
3. **Phase 8 finding:** the host webhook secret file exists (mode 644, one line) but its content is **not a URL** (35 characters, no scheme/host; boolean checks only, the value was never printed). Alertmanager reads `url_file` lazily: it starts and reports ready, then every notification fails. The pre-existing guard only checks compose/config text. `scripts/preflight-alertmanager-webhook.mjs` (new; boolean output) fails on this file (Phase 9, 2026-11-05: 3 of 7 checks fail — parses as URL, scheme https, host present) and passes a synthetic valid file.
4. **A real https webhook URL has not been supplied** (owner decision; must never be printed, pasted in chat or left in shell history).

## Activation procedure

**Status: Blocked / not applied.** Stage B (every production mutation) needs separate, explicit authorization naming each action; nothing is inferred from a valid URL, a passing preflight, a report, or the word "continue". Authorization requested must name: recreate `alertmanager`; create the two silences; send one labelled test alert; recreate `prometheus`; recreate `otel-collector`; recreate `postgres-exporter`; expire the silences.

### Blockers (as of 2026-11-05)

1. **Owner:** no real https webhook URL (Gate A fails).
2. **Operator:** root disk at 98.6% (191 of 193 GB, 2.9 GB free). Target before Stage B: under 90% (>= 19 GB free) so the rollout has headroom and `HostDiskFillingUp` (>80%) is not still firing at activation. See Disk, below. Disk remains a critical operational risk regardless of any alerting change.
3. **Owner of `authorization.yml`:** no A/B/C decision (below).
4. Owner decisions: handling of first notifications; a named human to confirm receipt and recovery (they will see the *resolved* notice up to ~5 min late — measured 3 min 45 s after the resolve); `PostgresDeadTuplesHigh` and container telemetry (below).

### Authorization-file decision (none taken)

* **A — exclude for now (recommended):** replace the `rule_files` glob in tracked `prometheus.yml` with the four named files (`eventpipeline.yml`, `gateway.yml`, `saturation.yml`, `security.yml`; comment that `authorization.yml` is held until governance deploys). Loaded count **73** (of the 81 then existing). Removes the glob trap (any future untracked rule file would otherwise load by accident); a new rule file must then be listed — the point. **Not applied**: `prometheus.yml` still has `/etc/prometheus/rules/*.yml`. Note the 44 later rules (and files such as `extmail.yml`) would also need an explicit decision under this option.
* **B — include:** effectively safe today (7 inert + 1 live alert); needs the owner's confirmation. Loaded **81** (then).
* **C — wait** for the owner; hold Prometheus.

### Predicted state after a full authorized rollout (Phase 9 prediction, 81 rules)

73 Include (5 blind, 1 dormant, labelled) + 8 HOLD. Day-one firing set = `HostDiskFillingUp` (real), `ConsumerDeadLettersPending` (real, after 1h), `ContainerTelemetryMissing` (real gap, after 15m), plus transient `AlertmanagerNotificationsFailing` if Prometheus loads before Alertmanager is fixed. **58 firing today (57 false positive, 1 real) → 3 real, 0 false.** The 58 were: 56 `ContainerMemoryNearLimit` (all `system.slice`/`user.slice` cgroups with limit 0, no `name`), 1 `KafkaConsumerLagHigh` (benign `auth-routing-site-a` partition 11), 1 `HostDiskFillingUp`. The later 44 rules were not part of this prediction.

### The first-notification problem and mitigation

A freshly recreated Alertmanager would deliver Prometheus's 58 resent alerts ~30 s after starting. Grouping limits it to **3 notifications** (one critical carrying 56 false alerts, observed), still a poor first pager contact. Mitigation (Prepared, tested in scratch): in the same command as the recreate, add two time-boxed (2h) exact-match silences — `alertname=ContainerMemoryNearLimit` and `alertname=KafkaConsumerLagHigh consumergroup=auth-routing-site-a`. `HostDiskFillingUp` is deliberately **not** silenced so the first genuine page is a real incident. Silences live in the `alertmanagerdata` volume and survive stop → remove → recreate (tested); Prometheus resends at most every 60 s and `group_wait` is 30 s, so the silences must exist within ~30 s of start (the command waits for `/-/ready`). Expire them after the corrected rules load. Alternative: accept the false critical and warn the human first.

### Runbook (Stage B — NOT authorized; one step at a time, stop at the first failure)

Order (Phase 9, **supersedes** Phase 8's "Prometheus first" order, which was changed to put human-delivery verification first): disk → Alertmanager config → Alertmanager recreate → delivery → rule corrections → rule authorization → Prometheus → verify → collector → exporter → end-to-end. Never `down`, never an un-named `up -d`, never `--remove-orphans`, never print `$DC config` (contains secrets; use `config -q`), never `volume prune`/`system prune`.

```
cd /home/ubuntu/BlissWork/Bliss-Work
DC="sudo -n env IMAGE_TAG=$(cat .deploy/last-good) REGISTRY_PREFIX=task-board docker compose --env-file .env --env-file .env.prod -f docker-compose.prod.yml -p task-board-prod"
AMT="sudo -n docker run --rm --network host --entrypoint /bin/amtool prom/alertmanager:v0.27.0 --alertmanager.url=http://127.0.0.1:9093"
```
(Running app images were tag `99244974` on 2026-11-05; the path above is the production host layout.)

| Step | Action | Marker |
| --- | --- | --- |
| 0 | Snapshot: `mkdir -p ~/p9-rollback`; copy host `prometheus.yml` and the container's running copy (`$DC exec -T prometheus cat /etc/prometheus/prometheus.yml`); record `df -h /`, `/api/v1/status/runtimeinfo`, container `RestartCount` baseline (prod postgres 10, kafka-exporter 7 pre-existing) | read-only |
| 1 | Gate A: `node scripts/preflight-alertmanager-webhook.mjs` prints **OK**; `node scripts/check-alertmanager-prod.mjs`; `amtool check-config alertmanager.prod.yml` (offline, `--network none`); `df -h /` < 90%; `$DC --dry-run up -d --no-deps --force-recreate alertmanager` lists only `alertmanager`. Also (Phase 8 prerequisite) `promtool test rules infra/observability/tests/rules/alert_rules.test.yml` passes | read-only |
| 2 | **[WRITE]** Recreate Alertmanager and silence the two known-false alerts in one command: `$DC up -d --no-deps --force-recreate alertmanager && until curl -sf 127.0.0.1:9093/-/ready >/dev/null; do sleep 1; done && $AMT silence add alertname=ContainerMemoryNearLimit --duration=2h --author="$USER" --comment="…" && $AMT silence add alertname=KafkaConsumerLagHigh consumergroup=auth-routing-site-a --duration=2h --author="$USER" --comment="…"` (skip the silences only if the owner accepts the false critical). Volume `alertmanagerdata` is kept | **[WRITE]** |
| 3 | Verify container: `docker inspect` shows `alertmanager.prod.yml` → `/etc/alertmanager/alertmanager.yml` and the secret bind; `/-/ready` 200; `/api/v2/status` shows receiver `oncall`; `$AMT silence query` shows exactly the two silences; Prometheus `/api/v1/alertmanagers` lists it active; `alertmanager_notifications_failed_total` does not increase | read-only |
| 4 | **[WRITE]** Delivery test with the human watching: `$AMT alert add alertname=Phase9DeliveryTest severity=warning job=manual --annotation=summary="Phase 9 delivery test - ignore" --end="$(date -u -d '+3 min' +%FT%TZ)"`. Within ~30 s the human must report receipt of the test **and** of the real `HostDiskFillingUp` (not silenced); record who and when. Exactly one notification per group; the resolved notice follows within ~5 min. **A success counter or HTTP 200 is not receipt.** On failure stop, preserve `docker logs` and `/api/v2/status`, diagnose, do not proceed. Pass criterion: `alertmanager_notifications_failed_total{integration="webhook"}` stays 0 *and* human receipt | **[WRITE]** |
| 5 | Take the `authorization.yml` decision; if A, apply the `rule_files` patch and re-run `promtool check config` (expect 73 of the 81) | edits tracked config |
| 6 | **[WRITE]** Prometheus: `$DC --dry-run up -d --no-deps --force-recreate prometheus` (only `prometheus`), then the real command; wait for `/-/ready`. Because the container's `prometheus.yml` is a stale inode (sees 19 jobs, host file has 23), a `SIGHUP` would load only rules; the recreate also loads the 4 new scrape jobs (`otel-collector-self`, `billing-svc`, `sticky-svc`, `sticky-relay`). TSDB is on the `promdata` volume (kept), flags (`30d`, `8GB`) unchanged; expect a 15–30 s scrape gap and WAL replay. Alternative rules-only: `[WRITE]` `sudo kill -HUP $(docker inspect -f '{{.State.Pid}}' task-board-prod-prometheus-1)` (lifecycle API is off) | **[WRITE]** |
| 6v | Verify: `lastConfigTime` now, `reloadConfigSuccess=true`; `/api/v1/rules` count equals the decided number (**report the actual count, do not assume**); 23 jobs; every target up except `otel-collector-self` (down until the collector is recreated; no alert watches it); `/api/v1/alerts` shows none of the 56; `count(up offset 1d)` still returns data; over the next hour `ConsumerDeadLettersPending`, after 15 min `ContainerTelemetryMissing` | read-only |
| 7 | **[WRITE]** Expire only the two silence IDs (`$AMT silence query -q`; `$AMT silence expire <id> <id>`); confirm no false alert is delivered afterwards | **[WRITE]** |
| 8 | **[WRITE]** Collector: `$DC up -d --no-deps --force-recreate otel-collector` (stateless; config is a single-file bind so recreate is required). Verify `otel-collector:8888/metrics` answers from the prod network, `up{job="otel-collector-self"} == 1`, `otelcol_*` present, no service env changed | **[WRITE]** |
| 9 | **[WRITE]** postgres-exporter: `$DC up -d --no-deps --force-recreate postgres-exporter` (image `v0.17.1` already on the host). Verify target up, `pg_scrape_collector_success{collector="stat_bgwriter"}==1`, no `checkpoints_timed` in its log, `pg_stat_checkpointer_*` present, `PostgresConnections*` still evaluate. Do not touch PostgreSQL | **[WRITE]** |
| 10 | End-to-end: all four services healthy, `RestartCount` unchanged elsewhere; the 28 ws-gateway alerts loaded and `up{job="ws-gateway"} == 1`; day-one set is exactly the three real alerts, each delivered once; record the human's confirmation of recovery delivery; update §5.1 of `operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` with what was *observed*. `AlertmanagerDown` is **not** tested in production (would page; proven in the scratch stack). Confirm `AlertmanagerNotificationsFailing` is not firing 15 min after step 4 | read-only |

Every command names its single service and uses `--no-deps`. **Never without further authorization:** cAdvisor recreate, tracing env, `.env.prod` edits, per-database postgres exporters.

### Rollback (Prepared; baseline captured 2026-11-05)

Previous state (env vars deliberately not captured — the exporter's contains the DB password). All four old images remain in the local image store, so no rollback needs a pull. If a previous image/config cannot be recovered the gate is **Blocked**; today all four can.

| Service | Created | Image | Config mounts | Limit |
| --- | --- | --- | --- | --- |
| alertmanager | 2026-09-08 | `prom/alertmanager:v0.27.0` | dev `alertmanager.yml`; volume `alertmanagerdata` | 128 M |
| prometheus | 2026-09-08 | `prom/prometheus:v3.1.0` | stale-inode `prometheus.yml` and `prometheus/rules` ro; volume `promdata` | 512 M |
| otel-collector | 2026-09-08 | `otel/opentelemetry-collector-contrib:0.115.1` | `otel-collector.yaml` ro | 256 M |
| postgres-exporter | 2026-09-08 | `prometheuscommunity/postgres-exporter:v0.16.0` | env only | 128 M |

| Step | Rollback | Limitation |
| --- | --- | --- |
| Alertmanager recreate | point the compose mount back at `alertmanager.yml`, `$DC up -d --no-deps --force-recreate alertmanager`; silences/nflog stay in the volume | returns to **no human delivery**; use only if the new one floods |
| Routing/receiver | edit `alertmanager.prod.yml`, `amtool check-config`, `POST 127.0.0.1:9093/-/reload` (Alertmanager's lifecycle API is on by default) or recreate | — |
| Prometheus recreate | restore the previous `prometheus.yml` (`git show HEAD:…` or the step-0 copy) then **recreate** again — a reload cannot revert the config (mount by inode). `promdata` untouched, no metric history lost | new jobs/rules come back off |
| Rule files | `git show 8e2fe50a:Bliss-Work/infra/observability/prometheus/rules/<file>` then `kill -HUP` (rules dir is a live mount); do not delete `authorization.yml` unless its owner agrees | — |
| Collector | revert the `telemetry:` block, recreate (stateless) | `otel-collector-self` goes down again |
| postgres-exporter | set image back to `v0.16.0`, recreate `postgres-exporter` only | old version re-logs the bgwriter error every 15 s |

## What Phase 8 remediated (repository only; Stage A, 2026-11-05)

Production mutations: **none.** Verdict **PARTIAL** — repository correct and validated, destination webhook missing.

* **Rule defects fixed:** `RedisRejectingWrites` (OOM counter), `OutboxNotDraining` (nonexistent metric), `ContainerMemoryNearLimit` (÷0 → 56 false criticals; further reworked in Phase 9). `ContainerOOMKilled` gained a missing `description`. Seven alerts that had no documentation now do.
* **Alerts added (4):** `RedisRejectingConnections`, `RedisUnreachable`, `AlertmanagerDown`, `AlertmanagerNotificationsFailing`.
* **Tests:** 15 promtool cases in `tests/rules/alert_rules.test.yml` (new/old Redis rule, connections, unreachable, the +Inf division, both halves of `OutboxNotDraining`, the documented limitation). Isolated Redis (`maxmemory` + `noeviction`, redis_exporter v1.67.0, scratch Prometheus on a private network): new rule `pending` → `firing`; the old expression stayed silent in the same scenario.
* **Other repo fixes:** otel-collector self-metrics bind (`service.telemetry.metrics.address: 0.0.0.0:8888`; previously `localhost:8888`, so `otel-collector-self` could never be up — effective only when the collector is recreated); `.env.prod.example` retention variable name; postgres-exporter pinned by digest (`v0.17.1`, `sha256:38606faa…699b17`); new `scripts/preflight-alertmanager-webhook.mjs`; `services/telemetry-svc/tests/test_config_env_names.py` (5 pass).
* **Isolated Alertmanager test (Validated offline):** scratch `v0.27.0` on loopback with the production `alertmanager.prod.yml`, a *dummy* secret file and a mock webhook: one notification per alertname group, warning sibling of a critical suppressed by inhibit, duplicates not re-sent; with fast timers the repeat interval, `send_resolved`, failure counter and recovery behaved as designed. A placeholder-shaped secret made Alertmanager start and report ready while every notification failed — the reason the preflight exists. The real secret was never used.
* **Retention variable:** canonical names are unprefixed `RAW_RETENTION_DAYS` (90), `VISIBLE_WINDOW_DAYS` (7), `INTERVAL_RETENTION_DAYS` (90) — `Settings` has no `env_prefix` and ignores extras. Live `.env.prod` sets `TELEMETRY_RAW_RETENTION_DAYS` (ignored; effective retention is still 90 days). To align: rename the key and recreate `telemetry-svc` only (no behaviour change). Not applied to production.
* **Baseline (Observed 2026-11-05):** Prometheus API on `127.0.0.1:9091`, `--web.enable-lifecycle` off, retention 30d/8 GB, one Alertmanager active; root disk 99%.

## What Phase 9 did and could not do (repository only; Stage A, 2026-11-05)

Production mutations: **none. Verdict: Blocked** (webhook, disk, `authorization.yml` decision).

* **Done in the repository:** `ContainerMemoryNearLimit` split into three alerts (see above); `auth-routing-.*` excluded from both Kafka lag alerts; `.env.prod.example` no longer ships `OTEL_EXPORTER_OTLP_ENDPOINT` **enabled** (copying it over `.env.prod` would have switched tracing on fleet-wide); 10 more promtool cases (**25 total, all pass**); inhibit-comment correction. Alertmanager verified in an isolated HTTPS scratch run (below).
* **Could not do:** any production recreate/reload/silence/test notification (Stage B unauthorized; no webhook URL), `/probe` multi-target exporter test (time-boxed), cAdvisor v0.60.5 re-test, end-to-end verification of the WebSocket alerts (not loaded in production).
* **Corrections to earlier claims:** Phase 8 said `.env` sets `OTEL_EXPORTER_OTLP_ENDPOINT` — it is present but **empty**; Phase 8 said cAdvisor's `name` is empty — worse: cAdvisor v0.49.1 exports **no Docker container at all** (only systemd cgroups; ≈600 log lines per 10 min `failed to identify the read-write layer ID`), so all container-level rules are blind; billing-svc, sticky-svc and sticky-relay **are running** in production (healthy), older "billing not running" statements are stale.
* **Regression tests (promtool):** normal usage quiet; near limit fires; zero limit / cgroup-v1 sentinel → `NearLimit` quiet, `HighNoLimit` fires; missing limit series → `HighNoLimit` fires; missing metric → `TelemetryMissing` after 15m (not 10m), quiet if named containers exist or cAdvisor is down; restart (stale id vs new id); several containers; rename / empty `name` never alerts; dormant `auth-routing` group excluded while a real group at the same lag fires.

### Isolated notification verification (Validated offline; not production)

Scratch `prom/alertmanager:v0.27.0` on loopback, unchanged `alertmanager.prod.yml` except the secret path, mock **HTTPS** receiver with a throw-away CA. Observed: HTTPS delivery of JSON v4 payloads with `receiver="oncall"`; critical and warning both routed; **56 identical alerts delivered as one notification** (3 notifications for 58 alerts); first delivery 31 s after posting (= `group_wait`); re-posting the same alerts 76 s later produced no new notification; resolved notice delivered up to `group_interval` (5 min) after the first notification (3 min 45 s after the resolve); silence suppressed exactly the matched alert, persisted across stop → remove → recreate on the same volume, `HostDiskFillingUp` still delivered; inhibition not exercised. **Success criterion — a genuine production alert reaching the intended human, and its recovery — is NOT met; production alerting is not restored and must not be reported as restored.**

## Exporters, tracing and telemetry gaps

* **postgres-exporter — recommend `v0.17.1` pinned by digest** (already in `docker-compose.prod.yml`; running `v0.16.0`). v0.16.0 fails `pg_scrape_collector_success{collector="stat_bgwriter"}` on PG 17 (`column "checkpoints_timed" does not exist`, logged every 15 s); v0.17.1 succeeds and exports checkpointer metrics; no metric the existing rules use disappeared (`pg_settings_max_connections`, `pg_stat_activity_count`, `pg_stat_database_blks_hit/read` present in both). **`PostgresDeadTuplesHigh` stays blind**: the `stat_user_tables` collector reports success but emits 0 `pg_stat_user_tables_*` series because it only queries the DSN's database (`postgres`), while `pg_stat_database_*` covers all 9. Tested on a scratch PG 17 with two app DBs: `PG_EXPORTER_AUTO_DISCOVER_DATABASES=true` (log: "DEPRECATED") → still 0 series; comma-separated DSNs → `/metrics` **HTTP 500** (shared `host:port` fingerprint); `/probe` not tested. Remediation (owner decision, not started): one exporter per application DB (9 × 128 MB), a SQL exporter with per-database queries, or re-express the rule on a metric the exporter emits.
* **cAdvisor — defer, do not change.** v0.49.1 on snap Docker 29.8 (containerd snapshotter): zero named container series, 61 unnamed zero-limit system cgroups. v0.60.5 (Phase 8, isolated): needs `--containerd=/var/run/snap.docker/containerd/containerd.sock` and `DOCKER_ROOT_DIR=/var/snap/docker/common/var-lib-docker` (unset in `.env.prod`; a recreate without it fails with `invalid spec` *after* the old container is removed), sees containers but **`name` stays empty**, and `container_cpu_cfs_*` stay absent. Options (none applied): wait for a cAdvisor release supporting the containerd snapshotter; map `id` → name by relabelling from the Docker API; replace cAdvisor for container metrics. `ContainerTelemetryMissing` makes the gap visible meanwhile. Unused cAdvisor v0.60.5 image (digest-only, ~107 MB) is on the host.
* **Tracing — do not enable now.** Every service has a tracer gated on `OTEL_EXPORTER_OTLP_ENDPOINT` (Python `app/tracing.py`; graph-gw `src/tracing.ts`; Go `main.go`; shared Kafka propagation in `services/shared/tracing`); none has it set. `.env.prod` is the `env_file` of every service and lacks it. Collector `0.115.1` and Tempo `2.6.1` are up; Tempo uses local disk (`/var/tempo`; its own comment says not for production). Not now because: disk 99%, no Tempo retention budget, no sampling policy (every request would be traced). Prerequisites: free disk, Tempo retention + object store or size cap, a sampler ratio, then enable one low-risk service first (`telemetry-svc`) via `.env.prod` + single-service recreate and verify spans.
* **Disk (Observed 2026-11-05; nothing deleted).** 191/193 GB; inodes 19%. Not one cause: `/home/ubuntu` 95 G (BlissWork 15 G, `.gradle` 12 G, `.vscode-server` 8.4 G, 40 scratch/worktree trees 39 G, Android 5.2 G, `.cache` 4.6 G, `.npm` 3.8 G); Docker 76 G (containerd 42 G, volumes 30 G, container logs 4.7 G; 99 images 22.1 G with 11.2 G reclaimable; 371 volumes 31.1 G with 25.4 G unused across 347; build cache 22.7 G by `builder du` vs 1.4 G reclaimable by `system df` — reconcile before pruning); `/var/log` 2.4 G; `/var/backups/blisswork` 1.5 G. Prometheus is not a cause (TSDB 3.0 G, flat). Running observability containers predate the compose `logging:` cap (`10m × 3`) and the daemon sets no `log-opts` (cAdvisor's own log 1.7 GB; integrations-svc dev 1.8 GB). Candidates, each needing the operator: recreate cAdvisor to pick up the log cap (~1.7 G; **must pass `DOCKER_ROOT_DIR`**); remove rebuildable cache volumes (`*_node_modules`, `*_electron_cache` ≈ 4.6 G) after inspecting — **an anonymous hash-named volume may be old database data (largest 1.25 G); never `volume prune`**; `builder prune --filter until=…` (1.4–22.7 G); dangling images only (not `image prune -a`); truncate the three largest dev-project logs (~2.3 G); remove the unused cAdvisor image by digest. Other sessions' trees are not the alerting owner's to judge.
* Remaining risks: Postgres, Kafka and Redis share the full volume; no log rotation on running containers; no headroom policy for session scratch.

## Still-open alert gaps

* Production alerting is not delivering (webhook, S12, disk, `authorization.yml` decision).
* **Blind rules:** `PostgresDeadTuplesHigh`, `ContainerCPUThrottled`, `ContainerMemoryNearLimit`, `ContainerMemoryHighNoLimit`, `ContainerOOMKilled` (Docker containers). Container-level telemetry and per-table Postgres metrics are unimplemented.
* **No heartbeat / dead-man alert:** nothing detects Prometheus → Alertmanager silently breaking beyond `AlertmanagerDown`/`AlertmanagerNotificationsFailing`.
* Docker daemon `log-opts` not set; uncapped logs on running containers.
* The 44 rules added after Phase 9 (extmail, meetings, calling_quality, vm_memory, billing_sync) have no activation inventory or live-data evaluation; `vm_memory` metrics have no running producer.
* WebSocket runbook §10 covers 8 of the 28 ws-gateway alerts; the 20 delivery alerts are inert until a reload.
* `PythonServiceOutboxDeadLettered` has no data from sticky-svc until the `sticky-svc` scrape job loads (stale `prometheus.yml` inode).
* `KafkaConsumerLagHigh`/`Growing` exclude `auth-routing-*`: revisit on any multi-site deployment (`SITE_ENDPOINT_MAP` set).
* `ConsumerDeadLettersPending`: the parked `task_projector` row needs authorised triage (re-drive via `cmd/redrive-dead-letters`, or mark resolved).

## Operational instructions

### Running the stack locally (dev) — opt-in `observability` profile

```bash
docker compose --profile observability up -d          # [WRITE] starts containers
# Prometheus  http://localhost:9091   (Status > Rules, Alerts tabs)
# Alertmanager http://localhost:9093
# Grafana     http://localhost:3000   (anonymous admin)
```

Reload rules after editing without a restart: `docker compose --profile observability exec prometheus kill -HUP 1` **[WRITE]** (or `curl -X POST http://localhost:9091/-/reload` **[WRITE]**, needs `--web.enable-lifecycle`; production has it off, so production reload is `SIGHUP` on the container PID).

### Extending

1. Add a rule to a group in the relevant file, or a new `*.yml` in `rules/` — **the glob picks it up and it loads on the next production reload**, so decide ownership first. Confirm the label set against a real scrape.
2. Validate (read-only): `promtool check rules infra/observability/prometheus/rules/*.yml` (the `prom/prometheus` image bundles `promtool`); unit tests `promtool test rules infra/observability/tests/rules/<file>.test.yml`; `promtool check config` on the host `prometheus.yml` (Phase 8: SUCCESS on host config + all rule files).
3. Reload Prometheus and watch Status > Rules.
4. For a new receiver add it under `receivers:` and a matching route branch; validate with `amtool check-config` and `scripts/check-alertmanager-prod.mjs`.
5. Pre-flight guards: `node scripts/preflight-alertmanager-webhook.mjs` (boolean output, never prints the URL) and `node scripts/check-alertmanager-prod.mjs`.

### Test evidence (Phases 8–9, 2026-11-05)

| Check | Result |
| --- | --- |
| `promtool check rules` per file; `promtool check config` host `prometheus.yml` + all rule files (22/16/34 incl. 6 recording/7/8 rules for saturation/eventpipeline/gateway/security/authorization) | SUCCESS |
| `promtool test rules alert_rules.test.yml` | SUCCESS, 25 cases |
| All 81 expressions evaluated read-only against production | 0 errors; true now: the four listed above |
| `amtool check-config alertmanager.prod.yml` (dummy secret, `--network none`); `amtool config routes test` | SUCCESS (1 receiver, 1 inhibit rule); critical/warning/unlabelled → `oncall` |
| `otelcol-contrib validate`; `docker compose … config -q`; `--dry-run up -d --no-deps --force-recreate <svc>` for the four services | exit 0; each touches only its own container |
| `check-alertmanager-prod.mjs` / `preflight-alertmanager-webhook.mjs` (live host) | OK / **FAIL** (expected; no URL) |
| Markdown link check (Phase 8) | 354 links OK |

## Known limitations

* No evidence in this document is newer than 2026-11-05 for production state; Prometheus/Alertmanager may have changed since (**Unknown**). `lastConfigTime` was 2026-09-29T09:36:29Z with `reloadConfigSuccess=true`.
* `increase()`-based rules miss the first event of a series born at a non-zero value.
* Alertmanager resolved notices lag by up to `group_interval` (5 min).
* Scratch hygiene lesson (Phase 8 incident): a test wrapper used a broad `pkill -x python3 -f …` that could have killed other sessions' processes; use PID files and exact container names only.

## Worker metrics (merged from WORKER_METRICS.md)

Three metrics, one definition, three runtimes. **Implemented in Phase 6B (2026-12-04); code is cited as `docs/WORKER_METRICS.md`** (see `services/shared/outbox_dlq/worker_metrics.py`, `services/shared/workermetrics/workermetrics.go`, `rust-services/crates/bliss-worker-metrics`; also summarised in [architecture/OUTBOX_AND_EVENT_PUBLISHING.md](architecture/OUTBOX_AND_EVENT_PUBLISHING.md)). It replaces an earlier attempt that reported wall-clock time as CPU, Go `TotalAlloc` as RSS and a hard-coded queue depth (reverted). Fixed-string labels only (`runtime` ∈ `python`, `go`, `rust`); no tenant, user, task or event identifiers. No alert rule uses these metrics today.

| Metric | Type | Unit | Labels | Definition |
| --- | --- | --- | --- | --- |
| `worker_queue_depth` | gauge | items | `service`, `worker`, `runtime` | Items waiting for a worker: the last value the worker reported. Outbox workers report the **bounded** count of rows with `published_at IS NULL AND dead_lettered_at IS NULL` (includes rows leased by an in-flight publish; excludes published and dead-lettered). Saturates at 10 000 (a reading of 10 000 means "at least 10 000"). No series until a worker has reported |
| `worker_cpu_seconds_total` | counter (family `worker_cpu_seconds`) | seconds | `service`, `worker="process"`, `runtime` | Cumulative user+system CPU of the **process** (all threads); one series per process, so two workers in a process are never double counted |
| `worker_rss_bytes` | gauge | bytes | `service`, `worker="process"`, `runtime` | Resident set size of the **process** |

### Measurement source and cadence

| | Python | Go | Rust |
| --- | --- | --- | --- |
| Module | `services/shared/outbox_dlq/worker_metrics.py` | `services/shared/workermetrics` | `rust-services/crates/bliss-worker-metrics` |
| CPU | `time.process_time()` | `getrusage(RUSAGE_SELF)` user+sys | `/proc/self/stat` utime+stime ÷ 100 (`USER_HZ`) |
| RSS | `/proc/self/statm` × page size | `/proc/self/statm` × page size | `/proc/self/status` `VmRSS` |
| Refresh | computed **at scrape** by a custom collector (no thread/timer) | computed **at scrape** (`CounterFunc`/`GaugeFunc`) | sampled every 15 s by one Tokio task (reads on the blocking pool) |
| Depth emission point | `claim_rows(..., service=)` samples inside the claim transaction in a SAVEPOINT | `PendingSampler` in the poll loop | `OutboxWorker::sample_depth` after each cycle |
| Depth cadence | ≤ once / 5 s per service, bounded `LIMIT` count (cost ∝ cap, not table size) | same | same |

### Coverage (from the repository, not assumed)

| Service | Runtime | Worker | Queue source | Metrics now |
| --- | --- | --- | --- | --- |
| task-svc, auth-svc, billing-svc, sticky-svc | Python | outbox poller | `outbox` table | all three |
| integrations-svc | Python | outbox drain | `outbox` table | all three |
| messaging-svc | Go | outbox poller | `outbox` table | all three |
| notification-svc | Go | outbox publisher | `outbox` table | all three |
| task-svc, billing-svc, integrations-svc | Rust | `bliss-outbox-worker` | `outbox` table | all three (via the shared worker; requires the service's existing `bliss_http_metrics` recorder) |
| task-svc | Python/Rust | schedule worker, deadline sweeper | `task_schedules` / tasks | **not covered** |
| task/sticky/telemetry/integrations/auth/email-worker | Python/Rust | Kafka consumers, telemetry rollup/sweeper, token refresh | broker / tables | **not covered** (CPU/RSS appear only where the outbox hook is also present) |
| messaging-svc | Go / Rust | ext-mail syncer, org purge, Kafka consumers; Rust `outbox_poller.rs` | various | **not covered** |
| ws-gateway | Go | fan-out / presence | n/a | **not covered** (not a queue worker; already exports `ws_*`) |

Complete worker coverage is **not** claimed.

### Worker metrics limitations and verification

* Linux only for RSS (and Rust CPU). Where `/proc` is unreadable the series is **omitted**; peak RSS (`getrusage`) and Go heap statistics are different quantities and deliberately not substituted.
* Rust CPU has **1-second resolution** (the `metrics` crate counters are `u64`; the exporter publishes `floor(total)`; error < 1 s, never accumulates). Python/Go report fractional seconds.
* Process-level CPU/RSS: in a multi-process Python server (gunicorn) each process reports its own; the default registry is not multiprocess-aware. All current services run a single uvicorn process.
* Queue depth is a sampled backlog, up to 5 s stale, saturating at 10 000. The counter sample is `worker_cpu_seconds_total` (Prometheus convention); `worker_cpu_seconds` is the family name.
* **Implemented / verified (2026-12-04):** Python 9 unit tests + 5 real-PostgreSQL tests (`services/shared/outbox_dlq/tests/test_worker_metrics*.py`); Go 7 tests under `-race` (messaging-svc and notification-svc build and vet; messaging-svc kafka tests pass); Rust 10 unit tests (`bliss-outbox`/`bliss-outbox-worker` compile and pass clippy `-D warnings`).
* **Live scrapes of the real workers in local test stacks (2026-12-04, PG 17, stand-in broker; the metrics read through the real exposition path):** Python task-svc (`tests/integration/test_worker_metrics_live.py`: depth 0 → 250 → 150 → 50 (broker down, stays 50) → 0; CPU 3.114 → 3.591 s, +0.306 s after a 0.3 s burn; RSS ≈115 MB; types gauge/counter/gauge, no negative value, no duplicate series, only labels `service`, `worker`, `runtime`); Go messaging-svc and notification-svc (`promhttp` handler; depth 0 → 40/30 → 0, CPU +0.41 s after a 0.4 s burn; depth sampler 100 ms in the tests vs 5 s in production); Rust `OutboxWorker` (billing-svc PG test: depth 0 → 30 → 0, `worker_cpu_seconds_total` 3, RSS 15.3 MB; the 15 s process sampler is bound to the first worker's runtime, a test artefact); `OutboxTx::pending_count` executed on PG 17 (sticky-svc test 1 → 0 across `mark_published`); Go shared package 7/7 `-race`. Depth is the claim-time backlog, so it includes the batch being claimed. Figures are test-process values, not sizing baselines.
* **Not run:** a scrape of any deployed service; collection-overhead measurement; dashboards and alert rules (none use these metrics). Nothing here is deployed.

## Related documentation

[SECURITY.md](SECURITY.md) · [OPERATIONS.md](OPERATIONS.md) · [DEPLOY.md](DEPLOY.md) · [TELEMETRY.md](TELEMETRY.md) (retention variable names) · [PERFORMANCE_REMEDIATION_STATUS.md](PERFORMANCE_REMEDIATION_STATUS.md) · [operations/DEPLOYMENT_AND_INFRASTRUCTURE.md](operations/DEPLOYMENT_AND_INFRASTRUCTURE.md) (§5.1 observed production state, §5.2/§5.3 corrections) · [operations/OWNER_GOVERNANCE.md](operations/OWNER_GOVERNANCE.md) · [operations/memory-reservations.md](operations/memory-reservations.md) · [architecture/WEBSOCKET_ARCHITECTURE.md](architecture/WEBSOCKET_ARCHITECTURE.md) · [architecture/REDIS_AND_SCALABILITY.md](architecture/REDIS_AND_SCALABILITY.md) · [architecture/OUTBOX_AND_EVENT_PUBLISHING.md](architecture/OUTBOX_AND_EVENT_PUBLISHING.md).

Merged from: `PHASE_8_PRODUCTION_ALERTING_REMEDIATION_REPORT.md`, `PHASE_9_PRODUCTION_ALERTING_ACTIVATION_REPORT.md`, `WORKER_METRICS.md` (no links), and the previous `OBSERVABILITY-ALERTS.md`.

## Last verified

2026-12-05 — the "Worker metrics" verification bullets were updated from the Phase 6B worker-metrics report (live scrapes dated 2026-12-04); `docs/WORKER_METRICS.md` confirmed absent from the tree (the definitions live in this section); nothing else in this document was re-checked on this date.

2026-12-04 — consolidated from 4 source documents. Production facts are as Observed on 2026-11-05 (read-only) and not re-verified against a live system. Re-checked in the tree on 2026-12-04: per-file `- alert:` counts of `infra/observability/prometheus/rules/*.yml` (working tree 125; HEAD 129 via `git show`), that `authorization.yml` is tracked at HEAD, that `docs/operations/OWNER_GOVERNANCE.md` exists, that `prometheus.yml` still uses the `*.yml` rule glob, that `saturation.yml` carries the Phase 8/9 rules (22 alerts, `auth-routing-.*` exclusion, `ContainerTelemetryMissing`) and that the worker-metrics modules exist. Alert expressions for the 44 post-Phase-9 rules were summarised from their rule files, not unit-test-run here.
