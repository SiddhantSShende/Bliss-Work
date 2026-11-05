# Phase 8 — Production alerting restoration: Stage A report

**Date:** 2026-11-05 · **Stage:** A only (investigate, correct the repository, validate offline, prepare the plan) · **Production mutations performed: none.**
Stage B (every production change below) needs a separate, explicit authorization. This report does not claim that production alerting is restored.

## 1. Executive summary

* **No alert reaches a human in production today, and fixing that needs more than recreating a container.** The running Alertmanager mounts the dev-sink config (S12 confirmed), *and* the webhook secret on the host is **not a URL** (35 characters, no scheme). A recreate would report "ready" and then fail every notification. The owner must supply a real https webhook URL first.
* **58 alerts are firing in production right now, 56 of them false.** The loaded `ContainerMemoryNearLimit` divides by a zero memory limit (+Inf). They go to the dev sink, so nobody is paged. Recreating Alertmanager *before* the rules are fixed would page the real receiver with all 58. The execution plan therefore reloads Prometheus first (§10).
* **A `SIGHUP` alone is not enough.** The running Prometheus holds a stale inode of `prometheus.yml` (older than the host file, missing four scrape jobs). Rules come from a directory mount and are fresh; scrape config is not. Loading both needs the Prometheus container recreated.
* **Repository defects corrected** (validated offline/isolated): `RedisRejectingWrites` (never could fire for a full Redis), `OutboxNotDraining` (queried a metric nobody exports), `ContainerMemoryNearLimit` (56 false criticals), the collector's self-metrics bind (the `otel-collector-self` job could never be up), the retention variable name in `.env.prod.example`, postgres-exporter not pinned by digest. **Added:** 4 alerts (`RedisRejectingConnections`, `RedisUnreachable`, `AlertmanagerDown`, `AlertmanagerNotificationsFailing`), 15 promtool unit tests, a webhook preflight script, a retention config test.
* **Two rules are blind and stay blind** (`PostgresDeadTuplesHigh`, `ContainerCPUThrottled`); both need exporter work, not rule work (§7). cAdvisor `v0.60.5` does not fix container naming on this host — **defer**. postgres-exporter `v0.17.1` is validated — **recommend**. Tracing: **do not enable** now (§8).
* **Rule count:** the prompt said 72; **79** are in the repository on 2026-11-05 (72 at Phase 7 → 75 when Phase 8 began, because other sessions added rules → +4 mine). **32 are loaded.**
* **Verdict: PARTIAL** (§15). Everything that can be prepared and proven offline is; the destination webhook is not configured, so human delivery is unverified and cannot be verified until the owner supplies it.

## 2. Production baseline (read-only, 2026-11-05)

| Item | Phase 7 claim | Re-verified in Phase 8 |
|---|---|---|
| S12 Alertmanager on dev config | yes | **Confirmed.** Container `task-board-prod-alertmanager-1`, `prom/alertmanager:v0.27.0`, created 2026-09-08, mounts `infra/observability/alertmanager/alertmanager.yml` (dev), volume `alertmanagerdata` |
| P01 Prometheus last reload | 2026-09-29 | **Confirmed**: start 2026-09-29T09:36:25Z, config 09:36:29Z, `reloadConfigSuccess=true` |
| P02/P03 rules loaded | 32 of 72 | **32 of 79** (repository grew) |
| P04 `RedisRejectingWrites` defective | yes | **Confirmed live** (loaded expr is `rate(redis_rejected_connections_total[5m]) > 0`) |
| P05 postgres-exporter | v0.16.0 | Confirmed (created 2026-09-08) |
| P06 cAdvisor | v0.49.1 | Confirmed |
| P07 no tracing env | yes | Confirmed — `OTEL_EXPORTER_OTLP_ENDPOINT` is in `.env` but **not** in `.env.prod`, the file services read; collector and Tempo are up |
| P08 JWT TTL 300 | yes | Not re-queried (unchanged in Phase 7 evidence) |
| P09 retention name | mismatch, effective 90 | Confirmed: live `.env.prod` has `TELEMETRY_RAW_RETENTION_DAYS` set, `RAW_RETENTION_DAYS` unset |

Other facts: Prometheus API `127.0.0.1:9091`, `--web.enable-lifecycle` **off**, retention 30d / 8 GB; one Alertmanager (`alertmanager:9093`) active; app images tagged `99244974` (`.deploy/last-good`), repository HEAD `8e2fe50a`; **root disk 99 % (191 of 193 GB, ~2.7 GB free)**; `task-board-sticky-relay-1` (a *different* compose project, the dev stack) is restarting — not part of production and not touched; 8 git stashes preserved.

**Alerts firing now:** `ContainerMemoryNearLimit` ×56 (critical, false), `KafkaConsumerLagHigh` ×1, `HostDiskFillingUp` ×1.

## 3. S12 root cause

1. `docker-compose.prod.yml` specifies `alertmanager.prod.yml` plus a secret mounted from `${ALERTMANAGER_WEBHOOK_URL_FILE:?…}` with `create_host_path: false`. That spec is correct and guarded (`scripts/check-alertmanager-prod.mjs`).
2. The container was **created 2026-09-08**, when the compose file still mounted the dev `alertmanager.yml`. Compose never recreates a container unless it is asked to up it, and the Makefile's `DEPLOY_*` lists **deliberately exclude the observability stack**, so every `make prod-deploy` since has skipped it. The spec was fixed; the running container never picked it up.
3. A config *reload* cannot fix it: the mount source (the file) is different, and a single-file bind mount does not follow it. Only a recreate remounts.
4. **Additional finding (new in Phase 8):** the host webhook secret file exists, is mode 644, single line — and its content is **not a URL** (no scheme, no host; boolean checks only, value never printed). Alertmanager reads `url_file` lazily per notification: it starts and reports ready with garbage in the file, then every notification fails. The existing repo guard checks the compose/config text only, not the secret. `scripts/preflight-alertmanager-webhook.mjs` (new, boolean output) now fails on this file; it passes a synthetic valid file and fails a directory.
5. **Consequence for ordering:** Prometheus currently delivers ≈2.3 M notifications with 0 errors to the dev sink — "0 errors" there is not evidence of delivery.

Record: dev-sink container unchanged and recoverable (§11); the previous config is the git-tracked `alertmanager.yml`.

## 4. Rule inventory (all 79)

Method: parsed every `alert:` in `infra/observability/prometheus/rules/*.yml`; compared with `GET /api/v1/rules`; extracted metric names from each expression, checked each against `GET /api/v1/label/__name__/values` and the `job` carrying it; evaluated every expression against production data (instant query, read-only: **0 evaluation errors**); `promtool check rules` on every file; 15 unit tests for the rules changed.

Totals: 79 alerts (46 warning, 33 critical) — `gateway.yml` 28, `saturation.yml` 20 (incl. 2 new `observability-meta`), `eventpipeline.yml` 16, `authorization.yml` 8 (untracked, another session), `security.yml` 7. Loaded: 32. No duplicate names. Ten loaded rules differ in text from the repository; **three semantically** (the three corrected ones), seven only in label order/number formatting. Classes: **safe 62**, new-safe 4, defective-FIXED 3, valid-but-metric-absent 8, blind 2.

Eight rules reference metrics absent from production **because the code that emits them is not deployed or the series is born on first event** (valid, silent until then): `AuthzPublisherStalled`, `AuthzPublishFailing`, `AuthzFailClosed`, `AuthzDegradedFallback`, `AuditArchiveNotConfigured`, `AuditArchiveExportStalled`, `AuditArchiveAuthdbGap`, `PythonServiceOutboxDeadLettered`. All are present in service source. `ContainerOOMKilled` lacked a `description` annotation — added. Seven alerts had no documentation (`AuditArchive*` ×3 not documented anywhere; the 4 new ones now are).

### Activation readiness
* **Day-one firing on reload** (the condition is true now): `HostDiskFillingUp` (**real** — disk 99 %), `KafkaConsumerLagHigh` (`auth-routing-site-a`, benign, owner decision), `ConsumerDeadLettersPending` (one parked `messaging-svc` row — triage), `AlertmanagerNotificationsFailing` (only while the secret is invalid; `for: 10m`). The 56 false criticals disappear.
* **`authorization.yml` is untracked and is loaded automatically** by the `/etc/prometheus/rules/*.yml` glob; it cites a missing runbook (`docs/operations/OWNER_GOVERNANCE.md`). Its 8 rules are inert (metrics absent) but the owning session must be told before a reload.
* **Scrape jobs not loaded in production** (container holds a stale `prometheus.yml`): `sticky-svc` (2 replicas running, expose `outbox_dead_lettered_total`), `billing-svc` (2 replicas, `:8010`), `sticky-relay`, `otel-collector-self`. Without them `PythonServiceOutboxDeadLettered` has no data from sticky-svc. `otel-collector-self` could never come up (collector bound 8888 to localhost) — fixed in the repository, effective only when the collector is recreated; until then that one target shows down.

### Full table
| # | Alert | File / group | Sev | for | Loaded | Class | Live eval now | Note |
|---|---|---|---|---|---|---|---|---|
| 1 | `AuthzPublisherStalled` | authorization.yml / authorization-freshness | critical | 1m | no | valid-metrics-absent | no series | service-side metric not deployed yet (owner-governance build undeployed) |
| 2 | `AuthzPublishFailing` | authorization.yml / authorization-freshness | critical | 5m | no | valid-metrics-absent | no series | service-side metric not deployed yet (owner-governance build undeployed) |
| 3 | `AuthzFailClosed` | authorization.yml / authorization-freshness | critical | 2m | no | valid-metrics-absent | no series | service-side metric not deployed yet (owner-governance build undeployed) |
| 4 | `AuthzDegradedFallback` | authorization.yml / authorization-freshness | warning | 10m | no | valid-metrics-absent | no series | service-side metric not deployed yet (owner-governance build undeployed) |
| 5 | `OwnerNoticeEmailDeadLettered` | authorization.yml / owner-deletion-notices | warning | 0m | no | safe | no series | valid; becomes active on reload |
| 6 | `AuditArchiveNotConfigured` | authorization.yml / audit-archive | warning | 1h | no | valid-metrics-absent | no series | audit-archive build undeployed (alerts also not in OBSERVABILITY-ALERTS.md before Phase 8) |
| 7 | `AuditArchiveExportStalled` | authorization.yml / audit-archive | critical | 5m | no | valid-metrics-absent | no series | audit-archive build undeployed (alerts also not in OBSERVABILITY-ALERTS.md before Phase 8) |
| 8 | `AuditArchiveAuthdbGap` | authorization.yml / audit-archive | critical | 0s | no | valid-metrics-absent | no series | audit-archive build undeployed (alerts also not in OBSERVABILITY-ALERTS.md before Phase 8) |
| 9 | `OutboxDeadLettered` | eventpipeline.yml / event-pipeline | critical | 0m | yes | safe | no series |  |
| 10 | `PythonServiceOutboxDeadLettered` | eventpipeline.yml / event-pipeline | critical | 0m | no | valid-metrics-absent | no series | counter is born on first dead-letter (valid; silent until then) |
| 11 | `OutboxDeadLetterBacklog` | eventpipeline.yml / event-pipeline | warning | 10m | yes | safe | no series |  |
| 12 | `OutboxNotDraining` | eventpipeline.yml / event-pipeline | critical | 15m | yes | defective-FIXED | no series | expression corrected in repo; loaded copy is the OLD (defective) one until reload |
| 13 | `OutboxOldestEventStale` | eventpipeline.yml / event-pipeline | warning | 2m | no | safe | no series | valid; becomes active on reload |
| 14 | `OutboxOldestEventStaleCritical` | eventpipeline.yml / event-pipeline | critical | 5m | no | safe | no series | valid; becomes active on reload |
| 15 | `OutboxRowsRejectedByBroker` | eventpipeline.yml / event-pipeline | warning | 15m | no | safe | no series | valid; becomes active on reload |
| 16 | `OutboxListenerDown` | eventpipeline.yml / event-pipeline | warning | 10m | no | safe | no series | valid; becomes active on reload |
| 17 | `MessageDeliveryAckSlow` | eventpipeline.yml / delivery-latency | warning | 15m | no | safe | no series | valid; becomes active on reload |
| 18 | `MessagingConsumerFallingBehind` | eventpipeline.yml / delivery-latency | warning | 10m | no | safe | no series | valid; becomes active on reload |
| 19 | `ConsumerStuckOnOneEvent` | eventpipeline.yml / event-consumers | warning | 5m | no | safe | no series | valid; becomes active on reload |
| 20 | `ConsumerDeadLettersPending` | eventpipeline.yml / event-consumers | warning | 1h | no | safe | firing-condition TRUE | FIRES on reload: messaging-svc has 1 parked row - triage or silence |
| 21 | `ConsumerQuarantineSpike` | eventpipeline.yml / event-consumers | critical | 0m | no | safe | no series | valid; becomes active on reload |
| 22 | `PythonConsumerStuckOnOneEvent` | eventpipeline.yml / python-event-consumers | warning | 30m | no | safe | no series | valid; becomes active on reload |
| 23 | `PythonAuthRoutingConsumerStuck` | eventpipeline.yml / python-event-consumers | critical | 15m | no | safe | no series | valid; becomes active on reload |
| 24 | `AuthRateLimitingSaturated` | eventpipeline.yml / auth-rate-limits | warning | 10m | yes | safe | no series |  |
| 25 | `WSGatewayCrossNodeDeliveryUnroutable` | gateway.yml / ws-gateway-cross-node | critical | 15m | yes | safe | no series |  |
| 26 | `WSGatewayCrossNodePushFailing` | gateway.yml / ws-gateway-cross-node | warning | 10m | yes | safe | no series |  |
| 27 | `WSGatewayRefusingConnectionsAtNodeCap` | gateway.yml / ws-gateway-capacity | critical | 2m | yes | safe | no series |  |
| 28 | `WSGatewayPerUserCapHit` | gateway.yml / ws-gateway-capacity | warning | 10m | yes | safe | no series |  |
| 29 | `WSGatewaySheddingSlowConsumers` | gateway.yml / ws-gateway-capacity | warning | 10m | yes | safe | no series |  |
| 30 | `WSGatewayOutboxWriteErrors` | gateway.yml / ws-gateway-capacity | critical | 5m | yes | safe | no series |  |
| 31 | `WSGatewayRedisSlow` | gateway.yml / ws-gateway-capacity | warning | 10m | yes | safe | no series |  |
| 32 | `WSGatewayClientsNotRenewingTokens` | gateway.yml / ws-gateway-capacity | warning | 20m | no | safe | no series | valid; becomes active on reload |
| 33 | `WSGatewayPersistBacklog` | gateway.yml / ws-gateway-delivery | warning | 2m | no | safe | no series | valid; becomes active on reload |
| 34 | `WSGatewayPersistStuck` | gateway.yml / ws-gateway-delivery | critical | 2m | no | safe | no series | valid; becomes active on reload |
| 35 | `WSGatewayConsumeLagAgeHigh` | gateway.yml / ws-gateway-delivery | warning | 10m | no | safe | no series | valid; becomes active on reload |
| 36 | `WSGatewayDeliveryLatencyHigh` | gateway.yml / ws-gateway-delivery | warning | 10m | no | safe | no series | valid; becomes active on reload |
| 37 | `WSGatewayDeliveryAcksFailing` | gateway.yml / ws-gateway-delivery | warning | 10m | no | safe | no series | valid; becomes active on reload |
| 38 | `WSGatewayReplayHydrateFailing` | gateway.yml / ws-gateway-delivery | warning | 10m | no | safe | no series | valid; becomes active on reload |
| 39 | `WSGatewayReplayFailing` | gateway.yml / ws-gateway-delivery | warning | 10m | no | safe | no series | valid; becomes active on reload |
| 40 | `WSGatewayRecipientsParked` | gateway.yml / ws-gateway-delivery | warning | 1m | no | safe | no series | valid; becomes active on reload |
| 41 | `WSGatewayParkFailing` | gateway.yml / ws-gateway-delivery | critical | 5m | no | safe | no series | valid; becomes active on reload |
| 42 | `WSGatewayParkingDisabled` | gateway.yml / ws-gateway-delivery | warning | 10m | no | safe | no series | valid; becomes active on reload |
| 43 | `WSGatewayConsumerPaused` | gateway.yml / ws-gateway-delivery | critical | 5m | no | safe | no series | valid; becomes active on reload |
| 44 | `WSRoutedConsumerStuck` | gateway.yml / ws-gateway-delivery | critical | 2m | no | safe | no series | valid; becomes active on reload |
| 45 | `WSRoutedLivePushAbandoned` | gateway.yml / ws-gateway-delivery | warning | 1m | no | safe | no series | valid; becomes active on reload |
| 46 | `WSGatewayStageTimeouts` | gateway.yml / ws-gateway-delivery | warning | 15m | no | safe | no series | valid; becomes active on reload |
| 47 | `WSGatewayClientFramesRejected` | gateway.yml / ws-gateway-delivery | warning | 10m | no | safe | no series | valid; becomes active on reload |
| 48 | `WSGatewayFramesShedBehindSlowDependency` | gateway.yml / ws-gateway-delivery | warning | 5m | no | safe | no series | valid; becomes active on reload |
| 49 | `WSGatewayHelloSlow` | gateway.yml / ws-gateway-delivery | warning | 10m | no | safe | no series | valid; becomes active on reload |
| 50 | `WSGatewayPushShed` | gateway.yml / ws-gateway-delivery | warning | 10m | no | safe | no series | valid; becomes active on reload |
| 51 | `WSGatewayInternalPushRejected` | gateway.yml / ws-gateway-delivery | warning | 5m | no | safe | no series | valid; becomes active on reload |
| 52 | `WSGatewayTurnUnavailable` | gateway.yml / ws-gateway-media | critical | 15m | yes | safe | no series |  |
| 53 | `PostgresConnectionsHigh` | saturation.yml / saturation-postgres | warning | 5m | yes | safe | no series |  |
| 54 | `PostgresConnectionsCritical` | saturation.yml / saturation-postgres | critical | 2m | yes | safe | no series |  |
| 55 | `PostgresCacheHitRatioLow` | saturation.yml / saturation-postgres | warning | 15m | yes | safe | no series |  |
| 56 | `PostgresDeadTuplesHigh` | saturation.yml / saturation-postgres | warning | 30m | yes | blind | no series | blind: postgres-exporter connects only to the `postgres` DB, so pg_stat_user_tables_* never covers app tables (needs per-database exporter targets; owner decision) |
| 57 | `DbPoolNearExhaustion` | saturation.yml / saturation-db-pools | warning | 5m | no | safe | no series | valid; becomes active on reload |
| 58 | `MessagingDbPoolNearExhaustion` | saturation.yml / saturation-db-pools-messaging | warning | 5m | no | safe | no series | valid; becomes active on reload |
| 59 | `MessagingDbPoolAcquireFailuresSustained` | saturation.yml / saturation-db-pools-messaging | critical | 5m | no | safe | no series | valid; becomes active on reload |
| 60 | `RedisMemoryHigh` | saturation.yml / saturation-redis | warning | 10m | yes | safe | no series |  |
| 61 | `RedisMemoryCritical` | saturation.yml / saturation-redis | critical | 2m | yes | safe | no series |  |
| 62 | `RedisRejectingWrites` | saturation.yml / saturation-redis | critical | 1m | yes | defective-FIXED | no series | expression corrected in repo; loaded copy is the OLD (defective) one until reload |
| 63 | `RedisUnreachable` | saturation.yml / saturation-redis | critical | 2m | no | new (safe) | no series | added in Phase 8; not loaded until reload |
| 64 | `RedisRejectingConnections` | saturation.yml / saturation-redis | critical | 1m | no | new (safe) | no series | added in Phase 8; not loaded until reload |
| 65 | `KafkaConsumerLagHigh` | saturation.yml / saturation-kafka | warning | 10m | yes | safe | firing-condition TRUE | FIRES on reload: auth-routing-site-a lag (benign) - owner decision/silence |
| 66 | `KafkaConsumerLagGrowing` | saturation.yml / saturation-kafka | critical | 5m | yes | safe | no series |  |
| 67 | `ContainerCPUThrottled` | saturation.yml / saturation-containers | warning | 10m | yes | blind | no series | blind: cAdvisor v0.49.1 on snap Docker exposes no cfs_* series in prod; cadvisor v0.60.5 pin did not fix naming (deferred) |
| 68 | `ContainerMemoryNearLimit` | saturation.yml / saturation-containers | critical | 5m | yes | defective-FIXED | no series | expression corrected in repo; loaded copy is the OLD (defective) one until reload |
| 69 | `ContainerOOMKilled` | saturation.yml / saturation-containers | critical | 0s | yes | safe | no series |  |
| 70 | `HostDiskFillingUp` | saturation.yml / saturation-host | warning | 15m | yes | safe | firing-condition TRUE | FIRES on reload: root disk 99% (2.7G free) - REAL |
| 71 | `AlertmanagerDown` | saturation.yml / observability-meta | critical | 5m | no | new (safe) | no series | added in Phase 8; not loaded until reload |
| 72 | `AlertmanagerNotificationsFailing` | saturation.yml / observability-meta | critical | 10m | no | new (safe) | firing-condition TRUE | FIRES on reload while the webhook secret is not a URL - clears after Gate 1/4 |
| 73 | `AuthCredentialStuffingBurst` | security.yml / security.auth | warning | 2m | yes | safe | no series |  |
| 74 | `AuthCredentialStuffingHigh` | security.yml / security.auth | critical | 1m | yes | safe | no series |  |
| 75 | `RateLimitRejectionsSpike` | security.yml / security.ratelimit | warning | 2m | yes | safe | no series |  |
| 76 | `PythonRateLimitRejectionsSpike` | security.yml / security.ratelimit | warning | 2m | yes | safe | no series |  |
| 77 | `ServiceHigh5xxErrorRate` | security.yml / security.errors | warning | 5m | yes | safe | no series |  |
| 78 | `ServiceCritical5xxErrorRate` | security.yml / security.errors | critical | 2m | yes | safe | no series |  |
| 79 | `CoreServiceDown` | security.yml / security.availability | critical | 1m | yes | safe | no series |  |

### Appendix — exact expressions, labels, metric dependencies and scrape job
| Alert | Exact expression | Labels | Metric dependencies (scrape job) |
|---|---|---|---|
| `AuthzPublisherStalled` | `time() - authz_publisher_last_success_timestamp_seconds > 90` | severity | authz_publisher_last_success_timestamp_seconds (ABSENT) |
| `AuthzPublishFailing` | `increase(authz_publish_failures_total[5m]) > 0` | severity | authz_publish_failures_total (ABSENT) |
| `AuthzFailClosed` | `sum by (service) (rate(authz_check_total{result=~"fail_closed_.*"}[5m])) > 0` | severity | authz_check_total (ABSENT) |
| `AuthzDegradedFallback` | `sum by (service) (rate(authz_check_total{result=~"degraded_allow_.*"}[10m])) > 0` | severity | authz_check_total (ABSENT) |
| `OwnerNoticeEmailDeadLettered` | `increase(kafka_topic_partition_current_offset{topic="email-worker-dlq"}[15m]) > 0` | severity | kafka_topic_partition_current_offset (kafka) |
| `AuditArchiveNotConfigured` | `audit_archive_enabled == 0` | severity | audit_archive_enabled (ABSENT) |
| `AuditArchiveExportStalled` | `audit_archive_enabled == 1 and time() - audit_archive_last_success_timestamp_seconds > 300` | severity | audit_archive_enabled (ABSENT); audit_archive_last_success_timestamp_seconds (ABSENT) |
| `AuditArchiveAuthdbGap` | `increase(audit_archive_authdb_gaps_total[15m]) > 0` | severity | audit_archive_authdb_gaps_total (ABSENT) |
| `OutboxDeadLettered` | `increase(messaging_outbox_dead_lettered_total[15m]) > 0` | severity | messaging_outbox_dead_lettered_total (messaging-svc) |
| `PythonServiceOutboxDeadLettered` | `sum by (service) (increase(outbox_dead_lettered_total[15m])) > 0` | severity | outbox_dead_lettered_total (ABSENT) |
| `OutboxDeadLetterBacklog` | `messaging_outbox_dead_lettered > 0` | severity | messaging_outbox_dead_lettered (messaging-svc) |
| `OutboxNotDraining` | `rate(messaging_outbox_published_total[10m]) == 0 and on() sum(rate(http_requests_total{job="messaging-svc",method="POST"}[10m])) > 0` | severity | http_requests_total (auth-svc,graph-gw,integrations-svc,messaging-svc,notification-svc,task-svc,telemetry-svc,ws-gateway); messaging_outbox_published_total (messaging-svc) |
| `OutboxOldestEventStale` | `messaging_outbox_oldest_pending_age_seconds > 30` | severity | messaging_outbox_oldest_pending_age_seconds (messaging-svc) |
| `OutboxOldestEventStaleCritical` | `messaging_outbox_oldest_pending_age_seconds > 300` | severity | messaging_outbox_oldest_pending_age_seconds (messaging-svc) |
| `OutboxRowsRejectedByBroker` | `messaging_outbox_deferred > 0` | severity | messaging_outbox_deferred (messaging-svc) |
| `OutboxListenerDown` | `messaging_outbox_listener_up == 0` | severity | messaging_outbox_listener_up (messaging-svc) |
| `MessageDeliveryAckSlow` | `histogram_quantile(0.95, sum by (le) (rate(messaging_delivery_ack_latency_seconds_bucket[10m]))) > 10` | severity | messaging_delivery_ack_latency_seconds_bucket (messaging-svc) |
| `MessagingConsumerFallingBehind` | `histogram_quantile(0.95, sum by (le, consumer) (rate(messaging_consumer_event_age_seconds_bucket[10m]))) > 60` | severity | messaging_consumer_event_age_seconds_bucket (messaging-svc) |
| `ConsumerStuckOnOneEvent` | `max by (consumer) (messaging_consumer_head_event_age_seconds) > 300` | severity | messaging_consumer_head_event_age_seconds (messaging-svc) |
| `ConsumerDeadLettersPending` | `messaging_consumer_dead_letters > 0` | severity | messaging_consumer_dead_letters (messaging-svc) |
| `ConsumerQuarantineSpike` | `increase(messaging_consumer_quarantined_total[15m]) > 5` | severity | messaging_consumer_quarantined_total |
| `PythonConsumerStuckOnOneEvent` | `( max by (service, topic, consumer_group) (kafka_consumer_oldest_inflight_event_age_seconds) > 1800 ) and on (topic, consumer_group) ( label_replace( sum by (topic, consumergroup) (kafka_consumergroup_lag), "consumer_group", "$1", "consumergroup", "(.*)" ) > 0 )` | severity | kafka_consumer_oldest_inflight_event_age_seconds (integrations-svc,task-svc,telemetry-svc); kafka_consumergroup_lag (kafka) |
| `PythonAuthRoutingConsumerStuck` | `( max by (service, topic, consumer_group) (kafka_consumer_oldest_inflight_event_age_seconds{service="auth-svc"}) > 900 ) and on (topic, consumer_group) ( label_replace( sum by (topic, consumergroup) (kafka_consumergroup_lag), "consumer_group", "$1", "consumergroup", "(.*)" ) > 0 )` | severity | kafka_consumer_oldest_inflight_event_age_seconds (integrations-svc,task-svc,telemetry-svc); kafka_consumergroup_lag (kafka) |
| `AuthRateLimitingSaturated` | `sum(rate(http_requests_total{job="auth-svc",status="429"}[5m])) > 0.5 * sum(rate(http_requests_total{job="auth-svc"}[5m]))` | severity | http_requests_total (auth-svc,graph-gw,integrations-svc,messaging-svc,notification-svc,task-svc,telemetry-svc,ws-gateway) |
| `WSGatewayCrossNodeDeliveryUnroutable` | `sum(rate(ws_node_fanout_unroutable_total[10m])) / clamp_min(sum(rate(ws_node_fanout_recipients_total[10m])) + sum(rate(ws_node_fanout_unroutable_total[10m])), 1) > 0.5` | severity | ws_node_fanout_recipients_total (ws-gateway); ws_node_fanout_unroutable_total (ws-gateway) |
| `WSGatewayCrossNodePushFailing` | `sum(rate(ws_node_fanout_requests_total{result="error"}[5m])) / clamp_min(sum(rate(ws_node_fanout_requests_total[5m])), 1) > 0.1` | severity | ws_node_fanout_requests_total (ws-gateway) |
| `WSGatewayRefusingConnectionsAtNodeCap` | `sum(rate(ws_connections_rejected_total{reason="node"}[5m])) > 0` | severity | ws_connections_rejected_total (ws-gateway) |
| `WSGatewayPerUserCapHit` | `sum(rate(ws_connections_rejected_total{reason="per_user"}[5m])) > 1` | severity | ws_connections_rejected_total (ws-gateway) |
| `WSGatewaySheddingSlowConsumers` | `sum(rate(ws_connections_shed_total[5m])) > 1` | severity | ws_connections_shed_total (ws-gateway) |
| `WSGatewayOutboxWriteErrors` | `sum(rate(ws_fanout_outbox_writes_total{result="error"}[5m])) > 0` | severity | ws_fanout_outbox_writes_total (ws-gateway) |
| `WSGatewayRedisSlow` | `histogram_quantile(0.99, sum by (le, purpose) (rate(ws_redis_op_duration_seconds_bucket[5m]))) > 0.05` | severity | ws_redis_op_duration_seconds_bucket (ws-gateway) |
| `WSGatewayClientsNotRenewingTokens` | `( sum(rate(ws_token_expiry_closes_total[15m])) / clamp_min(sum(rate(ws_token_renew_requests_total[15m])), 0.001) > 0.5 ) and on() (max(ws_token_renew_lead_seconds) > 0)` | severity | ws_token_expiry_closes_total (ws-gateway); ws_token_renew_lead_seconds (ws-gateway); ws_token_renew_requests_total (ws-gateway) |
| `WSGatewayPersistBacklog` | `ws_fanout_persist_backlog > 0` | severity | ws_fanout_persist_backlog (ws-gateway) |
| `WSGatewayPersistStuck` | `ws_fanout_persist_oldest_age_seconds > 300` | severity | ws_fanout_persist_oldest_age_seconds (ws-gateway) |
| `WSGatewayConsumeLagAgeHigh` | `histogram_quantile(0.95, sum by (le) (rate(ws_fanout_event_age_seconds_bucket[5m]))) > 5` | severity | ws_fanout_event_age_seconds_bucket (ws-gateway) |
| `WSGatewayDeliveryLatencyHigh` | `histogram_quantile(0.95, sum by (le) (rate(ws_fanout_delivery_latency_seconds_bucket[5m]))) > 1` | severity | ws_fanout_delivery_latency_seconds_bucket (ws-gateway) |
| `WSGatewayDeliveryAcksFailing` | `sum(rate(ws_stage_terminal_failures_total{stage="ack_post"}[10m])) > 0` | severity | ws_stage_terminal_failures_total (ws-gateway) |
| `WSGatewayReplayHydrateFailing` | `sum(rate(ws_stage_terminal_failures_total{stage="hydrate"}[10m])) > 0` | severity | ws_stage_terminal_failures_total (ws-gateway) |
| `WSGatewayReplayFailing` | `sum(rate(ws_replay_outcomes_total{outcome="unavailable"}[10m])) / clamp_min(sum(rate(ws_replay_outcomes_total{outcome=~"ok\|unavailable"}[10m])), 0.001) > 0.05 and sum(rate(ws_replay_outcomes_total{outcome="unavailable"}[10m])) > 0.005` | severity | ws_replay_outcomes_total (ws-gateway) |
| `WSGatewayRecipientsParked` | `sum(increase(ws_fanout_parked_recipients_total[24h])) > 0` | severity | ws_fanout_parked_recipients_total (ws-gateway) |
| `WSGatewayParkFailing` | `sum(increase(ws_fanout_park_failures_total[10m])) > 0` | severity | ws_fanout_park_failures_total (ws-gateway) |
| `WSGatewayParkingDisabled` | `min(ws_fanout_parking_enabled) == 0` | severity | ws_fanout_parking_enabled (ws-gateway) |
| `WSGatewayConsumerPaused` | `max by (instance) (ws_fanout_consumer_paused) == 1` | severity | ws_fanout_consumer_paused (ws-gateway) |
| `WSRoutedConsumerStuck` | `max(ws_route_stuck_seconds) > 300` | severity | ws_route_stuck_seconds (ws-gateway) |
| `WSRoutedLivePushAbandoned` | `sum(increase(ws_route_abandoned_total[10m])) > 0` | severity | ws_route_abandoned_total (ws-gateway) |
| `WSGatewayStageTimeouts` | `sum by (stage) (rate(ws_stage_errors_total{kind="timeout"}[10m])) > 0.05` | severity | ws_stage_errors_total (ws-gateway) |
| `WSGatewayClientFramesRejected` | `sum by (reason) (rate(ws_frames_rejected_total{reason!="queue_full"}[10m])) > 1` | severity | ws_frames_rejected_total (ws-gateway) |
| `WSGatewayFramesShedBehindSlowDependency` | `sum(rate(ws_frames_rejected_total{reason="queue_full"}[5m])) > 0` | severity | ws_frames_rejected_total (ws-gateway) |
| `WSGatewayHelloSlow` | `histogram_quantile(0.95, sum by (le) (rate(ws_hello_duration_seconds_bucket[10m]))) > 5` | severity | ws_hello_duration_seconds_bucket (ws-gateway) |
| `WSGatewayPushShed` | `sum(rate(ws_push_shed_total[10m])) > 0` | severity | ws_push_shed_total (ws-gateway) |
| `WSGatewayInternalPushRejected` | `sum by (result) (rate(ws_push_received_total{result=~"unauthorized\|legacy_rejected\|downgrade_rejected\|replayed\|replay_guard_full\|forbidden\|forbidden_type\|too_large"}[10m])) > 0` | severity | ws_push_received_total (ws-gateway) |
| `WSGatewayTurnUnavailable` | `sum(rate(ws_turn_credentials_total{turn="unavailable"}[15m])) > 0` | severity | ws_turn_credentials_total (ws-gateway) |
| `PostgresConnectionsHigh` | `sum(pg_stat_activity_count) / min(pg_settings_max_connections) > 0.6` | severity | pg_settings_max_connections (postgres); pg_stat_activity_count (postgres) |
| `PostgresConnectionsCritical` | `sum(pg_stat_activity_count) / min(pg_settings_max_connections) > 0.85` | severity | pg_settings_max_connections (postgres); pg_stat_activity_count (postgres) |
| `PostgresCacheHitRatioLow` | `sum(rate(pg_stat_database_blks_hit[10m])) / (sum(rate(pg_stat_database_blks_hit[10m])) + sum(rate(pg_stat_database_blks_read[10m]))) < 0.95` | severity | pg_stat_database_blks_hit (postgres); pg_stat_database_blks_read (postgres) |
| `PostgresDeadTuplesHigh` | `pg_stat_user_tables_n_dead_tup > 5000000` | severity | pg_stat_user_tables_n_dead_tup (ABSENT) |
| `DbPoolNearExhaustion` | `db_pool_checked_out / db_pool_max_capacity > 0.9` | severity | db_pool_checked_out (auth-svc,integrations-svc,task-svc,telemetry-svc); db_pool_max_capacity (auth-svc,integrations-svc,task-svc,telemetry-svc) |
| `MessagingDbPoolNearExhaustion` | `messaging_db_pool_acquired_conns / messaging_db_pool_max_conns > 0.9` | severity | messaging_db_pool_acquired_conns (messaging-svc); messaging_db_pool_max_conns (messaging-svc) |
| `MessagingDbPoolAcquireFailuresSustained` | `increase(messaging_db_pool_canceled_acquires_total[5m]) > 0` | severity | messaging_db_pool_canceled_acquires_total (messaging-svc) |
| `RedisMemoryHigh` | `redis_memory_used_bytes / redis_memory_max_bytes > 0.75` | severity | redis_memory_max_bytes (redis); redis_memory_used_bytes (redis) |
| `RedisMemoryCritical` | `redis_memory_used_bytes / redis_memory_max_bytes > 0.9` | severity | redis_memory_max_bytes (redis); redis_memory_used_bytes (redis) |
| `RedisRejectingWrites` | `sum by (instance) (increase(redis_errors_total{err="OOM"}[5m])) > 0` | severity | redis_errors_total (redis) |
| `RedisUnreachable` | `redis_up == 0 or up{job="redis"} == 0` | severity | redis_up (redis); up (alertmanager,auth-svc,cadvisor,coturn,graph-gw,integrations-svc,kafka,livekit,messaging-svc,notification-svc,otel-collector,postgres,prometheus,pushgateway,redis,task-svc,telemetry-svc,ws-gateway) |
| `RedisRejectingConnections` | `rate(redis_rejected_connections_total[5m]) > 0` | severity | redis_rejected_connections_total (redis) |
| `KafkaConsumerLagHigh` | `sum by (consumergroup, topic) (kafka_consumergroup_lag) > 10000` | severity | kafka_consumergroup_lag (kafka) |
| `KafkaConsumerLagGrowing` | `sum by (consumergroup) (delta(kafka_consumergroup_lag[30m])) > 50000` | severity | kafka_consumergroup_lag (kafka) |
| `ContainerCPUThrottled` | `rate(container_cpu_cfs_throttled_periods_total[5m]) / rate(container_cpu_cfs_periods_total[5m]) > 0.25` | severity | container_cpu_cfs_periods_total (ABSENT); container_cpu_cfs_throttled_periods_total (ABSENT) |
| `ContainerMemoryNearLimit` | `container_memory_working_set_bytes{name!=""} / (container_spec_memory_limit_bytes{name!=""} > 0) > 0.9` | severity | container_memory_working_set_bytes (cadvisor); container_spec_memory_limit_bytes (cadvisor) |
| `ContainerOOMKilled` | `increase(container_oom_events_total[15m]) > 0` | severity | container_oom_events_total (cadvisor) |
| `HostDiskFillingUp` | `(container_fs_usage_bytes{device=~".*sda.*"} / container_fs_limit_bytes{device=~".*sda.*"}) > 0.8` | severity | container_fs_limit_bytes (cadvisor); container_fs_usage_bytes (cadvisor) |
| `AlertmanagerDown` | `up{job="alertmanager"} == 0` | severity | up (alertmanager,auth-svc,cadvisor,coturn,graph-gw,integrations-svc,kafka,livekit,messaging-svc,notification-svc,otel-collector,postgres,prometheus,pushgateway,redis,task-svc,telemetry-svc,ws-gateway) |
| `AlertmanagerNotificationsFailing` | `sum by (integration) (rate(alertmanager_notifications_failed_total[10m])) > 0` | severity | alertmanager_notifications_failed_total (alertmanager) |
| `AuthCredentialStuffingBurst` | `sum by (job, handler) ( rate(http_requests_total{job="auth-svc", handler=~"/auth/(login\|refresh)", status="401"}[5m]) ) > 1` | category,severity | http_requests_total (auth-svc,graph-gw,integrations-svc,messaging-svc,notification-svc,task-svc,telemetry-svc,ws-gateway) |
| `AuthCredentialStuffingHigh` | `sum by (job, handler) ( rate(http_requests_total{job="auth-svc", handler=~"/auth/(login\|refresh)", status="401"}[5m]) ) > 10` | category,severity | http_requests_total (auth-svc,graph-gw,integrations-svc,messaging-svc,notification-svc,task-svc,telemetry-svc,ws-gateway) |
| `RateLimitRejectionsSpike` | `sum by (job) ( rate(http_requests_total{job=~"messaging-svc\|notification-svc\|ws-gateway", status="429"}[5m]) ) > 1` | category,severity | http_requests_total (auth-svc,graph-gw,integrations-svc,messaging-svc,notification-svc,task-svc,telemetry-svc,ws-gateway) |
| `PythonRateLimitRejectionsSpike` | `sum by (job) ( rate(http_requests_total{job=~"auth-svc\|task-svc", status="429"}[5m]) ) > 1` | category,severity | http_requests_total (auth-svc,graph-gw,integrations-svc,messaging-svc,notification-svc,task-svc,telemetry-svc,ws-gateway) |
| `ServiceHigh5xxErrorRate` | `( sum by (job) (rate(http_requests_total{status=~"5.."}[5m])) / sum by (job) (rate(http_requests_total[5m])) ) > 0.05` | category,severity | http_requests_total (auth-svc,graph-gw,integrations-svc,messaging-svc,notification-svc,task-svc,telemetry-svc,ws-gateway) |
| `ServiceCritical5xxErrorRate` | `( sum by (job) (rate(http_requests_total{status=~"5.."}[5m])) / sum by (job) (rate(http_requests_total[5m])) ) > 0.20` | category,severity | http_requests_total (auth-svc,graph-gw,integrations-svc,messaging-svc,notification-svc,task-svc,telemetry-svc,ws-gateway) |
| `CoreServiceDown` | `up{job=~"auth-svc\|messaging-svc\|task-svc"} == 0` | category,severity | up (alertmanager,auth-svc,cadvisor,coturn,graph-gw,integrations-svc,kafka,livekit,messaging-svc,notification-svc,otel-collector,postgres,prometheus,pushgateway,redis,task-svc,telemetry-svc,ws-gateway) |

## 5. Redis remediation (Phase C)

* **Defect:** the expression `rate(redis_rejected_connections_total[5m]) > 0` counts `maxclients` refusals. Under `noeviction`, a write at `maxmemory` returns `-OOM`, counted in `redis_errors_total{err="OOM"}` and `redis_commands_rejected_calls_total`. Live in production today.
* **Correction** (`saturation.yml`): `RedisRejectingWrites` = `sum by (instance) (increase(redis_errors_total{err="OOM"}[5m])) > 0`, `for: 1m`, critical, with summary and description. Old expression kept as `RedisRejectingConnections`. `RedisUnreachable` added (`redis_up == 0 or up{job="redis"} == 0`, 2m).
* **Isolated proof** (throwaway `redis:7.4-alpine`, `maxmemory` + `noeviction`, redis_exporter v1.67.0, scratch Prometheus on a private network, all containers removed): OOM counter appeared; new rule `pending` → `firing`; `RedisRejectingConnections` silent; the old expression stayed silent in the same scenario.
* **Unit tests:** `infra/observability/tests/rules/alert_rules.test.yml` — 15 cases, all pass (new rule fires/doesn't; connections rule; unreachable; the +Inf division; `OutboxNotDraining` both halves; the documented limitation).
* **Limitation (pinned by a test):** `increase()` cannot see the *first* OOM of a labelled series born at a non-zero value. A full Redis produces OOMs continuously, so it fires. `RedisMemoryCritical` (>90 %) and `WSGatewayOutboxWriteErrors` remain the earlier signals.
* **Not live** until the Prometheus reload (Gate F).

## 6. WebSocket alert coverage (Phase D)

All **28** `WSGateway*`/`WSRouted*` alerts (+ the generic `RateLimitRejectionsSpike`, which includes ws-gateway): every metric is **defined in `services/ws-gateway/internal/metrics/metrics.go`**, **present in live Prometheus** (series counts checked for the parking, consumer-paused, routed-stuck, hello, redis-op, event-age and delivery-latency families), scraped from the single `ws-gateway:8080` target (**up**), all rules evaluate without error and **none is firing now**. Labels used by the rules (`result`, `reason`, `stage`, `kind`, `outcome`, `purpose`, `le`) exist on the metrics they query. `severity` is the only rule label; no rule needs a route-specific label.

| Group | Alerts | Loaded in prod | Runbook (`WEBSOCKET_DEPLOYMENT_RUNBOOK.md` §10) |
|---|---|---|---|
| cross-node | `WSGatewayCrossNodeDeliveryUnroutable`, `…CrossNodePushFailing` | yes | not mentioned |
| capacity | `…RefusingConnectionsAtNodeCap`, `…PerUserCapHit`, `…SheddingSlowConsumers`, `…OutboxWriteErrors`, `…RedisSlow` | yes | `RedisSlow` only |
| capacity | `…ClientsNotRenewingTokens` | **no** | not mentioned |
| media | `…TurnUnavailable` | yes | not mentioned |
| delivery (19) | persist backlog/stuck, consume-lag-age, delivery-latency, acks, hydrate, replay-failing, **recipients-parked, park-failing, parking-disabled, consumer-paused**, routed-stuck, routed-abandoned, stage-timeouts, frames-rejected, frames-shed, hello-slow, push-shed, internal-push-rejected | **no** (all inert) | the 8 named in the recovery section are documented; 11 are not |

Thresholds are the Phase 1–4 design values and are documented per rule in the file comments; they were not changed. **Caveats:** the `…Routed*` alerts and routed-mode metrics only matter if routed fan-out is on (it is off). The parking, backlog and consumer-paused alerts — the ones that detect the WebSocket Phase 4 failure modes — are **not active in production until the reload**; the runbook now says so. Documentation gap: 20 of 28 alerts have no runbook entry (all are in `OBSERVABILITY-ALERTS.md`).

## 7. Exporter assessment (Phases E, F)

**postgres-exporter — recommend `v0.17.1`, pinned by digest** (`@sha256:38606faa…699b17`, applied to `docker-compose.prod.yml`). Not "newest"; chosen because it is the first release with PG17 collectors. Evidence (scratch container on a private network, against a scratch Postgres 17, then the same image's `/metrics`): `v0.16.0` fails `pg_scrape_collector_success{collector="stat_bgwriter"}` on PG 17 (queries columns PG17 moved to `pg_stat_checkpointer`); `v0.17.1` succeeds and exports the checkpointer metrics. No metric the existing rules use disappeared. **Limit:** the exporter connects only to the DSN's database (`postgres`), so `pg_stat_user_tables_n_dead_tup` never covers app tables → `PostgresDeadTuplesHigh` stays blind. Fixing that needs a per-database exporter target (new service) — an owner decision. `PG_EXPORTER_AUTO_DISCOVER_DATABASES` did not change this in v0.17.1.

**cAdvisor — defer.** Pinned `v0.60.5` (already in compose) was run in isolation on this host (snap Docker 29.8, containerd snapshotter): the Docker factory only registers with `--containerd=/var/run/snap.docker/containerd/containerd.sock`, and **even then `name` stays empty**, so the 56-false-alert class of problem would persist for name-based rules, and `container_cpu_cfs_*` are absent (→ `ContainerCPUThrottled` blind). It also requires `DOCKER_ROOT_DIR=/var/snap/docker/common/var-lib-docker`, unset in `.env.prod` (the compose default does not exist here; a recreate fails with `invalid spec`). Keep `v0.49.1` running; the memory rule no longer depends on `name`. The compose cAdvisor block was **not** edited. `DOCKER_ROOT_DIR` is documented (commented) in `.env.prod.example`.

## 8. Tracing assessment (Phase G) — do not enable now

* **Code:** every service has a tracer gated on `OTEL_EXPORTER_OTLP_ENDPOINT` (auth, task, sticky, telemetry, integrations: `app/tracing.py`; graph-gw: `src/tracing.ts`; Go: ws-gateway, messaging-svc, notification-svc `main.go`; shared Kafka propagation in `services/shared/tracing`). No service has it set.
* **Mechanism:** `.env.prod` is the `env_file` of every service and lacks the variable (it is in `.env`, which feeds compose interpolation only). **Copying `.env.prod.example` over `.env.prod` would turn tracing on for every service at once** — the example ships it enabled. Treat that as a hidden activation risk.
* **Backend:** collector `0.115.1` and Tempo `2.6.1` are up 5 weeks; Tempo uses **local disk** (`/var/tempo`, 180 KB now); comment in `tempo.yaml` says not for production.
* **Why not now:** root disk is 99 % with ~2.7 GB free; Tempo would grow on it with no retention budget agreed; no sampling policy is set (every request would be traced); the collector would need the self-metrics change and a recreate. Prerequisites to enable later: free disk, set a Tempo retention and an object-store or a size cap, set a sampler ratio, then enable one low-risk service first (`telemetry-svc`) via `.env.prod` + a single-service recreate, and verify spans in Tempo. Nothing was enabled or installed.

## 9. Retention variable (Phase H)

* Canonical name: **`RAW_RETENTION_DAYS`** (with `VISIBLE_WINDOW_DAYS`, `INTERVAL_RETENTION_DAYS`) — `Settings` has no `env_prefix` and ignores extras. Defaults 90 / 7 / 90.
* **Repository:** `.env.prod.example` now ships `RAW_RETENTION_DAYS=90` with a comment explaining the unprefixed names and the trap; `docs/TELEMETRY.md` rewritten accordingly; `services/telemetry-svc/tests/test_config_env_names.py` (new, 5 tests, **pass**) pins the defaults, that the unprefixed names are honoured, and that the prefixed ones are ignored (it fails loudly if someone adds an `env_prefix`).
* **Production unchanged:** the live `.env.prod` was not touched; effective retention remains **90 days** either way. To align it later: rename the key in `.env.prod`, recreate `telemetry-svc` only. No behaviour change.

## 10. Production execution plan (Stage B — NOT authorized)

**Order differs from the prompt's gate sequence, deliberately:** run the Prometheus change (Gate F) *before* the Alertmanager recreate (Gate D). Otherwise the first thing a human receives is 58 alerts, 56 false. The gate names are kept.

Common prefix (as in the Makefile's `PROD_COMPOSE`; the images are running `99244974`):

    cd /home/ubuntu/BlissWork/Bliss-Work
    DC="sudo env IMAGE_TAG=$(cat .deploy/last-good) REGISTRY_PREFIX=task-board docker compose --env-file .env --env-file .env.prod -f docker-compose.prod.yml"

Never `down`, never an un-named `up -d`. Every command names its single service and uses `--no-deps`.

**Prerequisites (owner):** (1) a real https webhook URL written to the file named by `ALERTMANAGER_WEBHOOK_URL_FILE` (do not paste it in a terminal history/chat); (2) a decision for `KafkaConsumerLagHigh` on `auth-routing-site-a` (reset the group or accept one warning); (3) a decision on the real `HostDiskFillingUp` (free disk: image prune of stopped builds, old logs — separate task); (4) the owner of `authorization.yml` confirms it may load; (5) a maintenance window of ~15 min.

**Gate A — Alertmanager readiness** (read-only): `node scripts/preflight-alertmanager-webhook.mjs` must print `OK`; `node scripts/check-alertmanager-prod.mjs`; offline `amtool check-config` on `alertmanager.prod.yml` (done, SUCCESS). Stop on any FAIL.

**Gate B — Redis rule** (read-only): `promtool test rules infra/observability/tests/rules/alert_rules.test.yml` → SUCCESS (15 cases). The rule itself ships in Gate F.

**Gate C — Prometheus rule readiness** (read-only): `promtool check config` on the host `prometheus.yml` + rules (SUCCESS, 4 files incl. `authorization.yml`); evaluate every expression against live Prometheus — expected firing set exactly: `HostDiskFillingUp`, `KafkaConsumerLagHigh`, `ConsumerDeadLettersPending`, `AlertmanagerNotificationsFailing`(pending until `for` elapses; harmless while the dev sink is in place). Save a rollback copy: `cp infra/observability/prometheus.yml ~/p8-rollback/prometheus.yml.host` and the container's current file `docker exec task-board-prod-prometheus-1 cat /etc/prometheus/prometheus.yml > ~/p8-rollback/prometheus.yml.running`.

**Gate F — Prometheus** (do this before Gate D). Because the container's `prometheus.yml` is a stale inode, a `SIGHUP` loads only the rules. Choose:
* *F1 (rules only, lowest risk):* `sudo kill -HUP $(docker inspect -f '{{.State.Pid}}' task-board-prod-prometheus-1)`. Loads 79 rules; new scrape jobs stay unloaded.
* *F2 (recommended, rules + scrape jobs):* `$DC up -d --no-deps --force-recreate prometheus` — TSDB is on the `promdata` volume (kept); expect a scrape gap of ~15–30 s and a WAL replay. Flags (`30d`, `8GB`) unchanged.
Verify: `/api/v1/status/runtimeinfo` `lastConfigTime` is now, `reloadConfigSuccess=true`; `/api/v1/rules` shows **79** alerting rules; `/api/v1/alerts` shows only the expected set above (the 56 false criticals gone); `/api/v1/targets`: every active target `up` except `otel-collector-self` (down until the collector is recreated — acceptable, or recreate the collector `--no-deps` in the same window; it has no persistent state).

**Gate D — Alertmanager recreation:** `$DC up -d --no-deps --force-recreate alertmanager`. The `alertmanagerdata` volume (silences, nflog) is kept. Verify: container mounts `alertmanager.prod.yml` (`docker inspect`), `/-/ready` 200, `/api/v2/status` shows one receiver `oncall`, Prometheus `/api/v1/alertmanagers` lists it active. If `KafkaConsumerLagHigh` is accepted as noise, create a time-boxed silence immediately (`amtool silence add alertname=KafkaConsumerLagHigh group=auth-routing-site-a --duration=…`) — or resolve it before this gate.

**Gate E — notification verification:** with the receiver's owner watching, send **one** clearly labelled test: `amtool --alertmanager.url=http://127.0.0.1:9093 alert add alertname=Phase8DeliveryTest severity=warning job=manual --annotation=summary="Phase 8 delivery test — ignore"`. Evidence required: the receiver shows it (screenshot/ticket id), and `alertmanager_notifications_failed_total{integration="webhook"}` stays 0. A pass is *human receipt*, not a counter. Then expire it.

**Gate G — postgres-exporter:** `docker pull` already done on the host (`v0.17.1`); `$DC up -d --no-deps --force-recreate postgres-exporter`; verify the target is up, `pg_scrape_collector_success{collector="stat_bgwriter"}==1`, `pg_stat_checkpointer_*` present, `PostgresConnections*` rules still evaluate, no `column … does not exist` in the exporter log. Independent of the alerting gates.

**Gate H — end-to-end:** (a) `AlertmanagerDown` test: not run in production (would page); proven in the scratch stack. (b) confirm `AlertmanagerNotificationsFailing` is **not** firing 15 min after Gate E. (c) Confirm the day-one alerts were delivered once, each. (d) Update §5.1 of `DEPLOYMENT_AND_INFRASTRUCTURE.md` with the observed result.

**Never in Stage B without further authorization:** cAdvisor recreate, tracing env, `.env.prod` edits, collector recreate beyond what is listed, per-database postgres exporters.

**Isolated Alertmanager test already done (Stage A):** a scratch Alertmanager `v0.27.0` on loopback high ports, running the production `alertmanager.prod.yml` with a *dummy* secret file and a local mock webhook receiver; alerts were POSTed straight to its API (no scratch Prometheus in this test). Observed with the production timers: one notification per alertname group, the warning sibling of a critical suppressed by the inhibit rule, duplicates not re-sent. Observed with a derived fast-timer copy: repeat interval honoured, `send_resolved` delivers the resolution, a failing receiver increments `alertmanager_notifications_failed_total`, delivery resumes on recovery. With a placeholder-shaped secret Alertmanager started and reported ready while every notification failed — the mode that reproduces the host's current secret, and the reason the preflight exists. The real secret was never used.

## 11. Rollback

| Gate | Rollback | Notes |
|---|---|---|
| F (Prometheus) | F1: revert the rule files (`git show 8e2fe50a:Bliss-Work/infra/observability/prometheus/rules/<f>`; remove untracked `authorization.yml` only if its owner agrees) and `kill -HUP` again. F2: restore the running-config copy saved in Gate C into place **and recreate** (the mount is by inode), or recreate again after reverting the host file | TSDB/`promdata` untouched, so no metric history is lost |
| D (Alertmanager) | `git show` the dev `alertmanager.yml` is the existing file; revert the compose mount line and recreate `alertmanager`. The image `prom/alertmanager:v0.27.0` is unchanged; silences are kept in the volume | Rollback returns to *no human delivery* — only use it if the new one floods |
| E | Expire the test alert/silence (`amtool silence expire`, `alert` auto-resolves) | |
| G (exporter) | `v0.16.0` is still in the local image store: set the image back and recreate `postgres-exporter` only | The old version re-logs the bgwriter error |
| Collector (optional) | Revert the `telemetry:` block and recreate; the collector holds no state | |

## 12. Test evidence

| Check | Result |
|---|---|
| `promtool check rules` saturation (20), eventpipeline (16) | SUCCESS |
| `promtool check config` host `prometheus.yml` + all rule files (incl. `gateway.yml` 34 rules) | SUCCESS |
| `promtool test rules infra/observability/tests/rules/alert_rules.test.yml` | SUCCESS, 15 cases |
| `amtool check-config alertmanager.prod.yml` (dummy secret, `--network none`) | SUCCESS |
| Collector `validate --config otel-collector.yaml` (0.115.1, offline) | exit 0 |
| `docker compose … config -q` on the edited prod compose, example env files | exit 0, no output |
| `services/telemetry-svc/tests/test_config_env_names.py` (scrubbed env) | 5 passed |
| `scripts/preflight-alertmanager-webhook.mjs` — live host / synthetic good / directory | FAIL (expected) / OK / FAIL |
| Isolated Redis OOM end-to-end | pending → firing, as designed |
| All 79 expressions evaluated against production data | 0 errors |
| Markdown link check | 354 links, the only broken one was this report before it existed |
| Production unchanged | Prometheus `lastConfigTime` still 2026-09-29T09:36:29Z; Alertmanager container still created 2026-09-08 (started 2026-09-29, i.e. not by me); no production container created or recreated; `p8-*` containers and `p8net` gone; 8 stashes intact. The host's running-container count moved 61 → 60 during the session; the production stack is `task-board-prod-*` and the rest are other sessions' test/dev containers, which I did not touch |

**Disclosure — an incident during testing:** my scratch Alertmanager wrapper cleaned up with a broad `pkill -x python3 -f …`. Same-user `python3` processes of other sessions could have been killed. Production was verified unaffected afterwards. The pattern was removed from my scripts; no other session reported a loss. **Images pulled to the host during Stage A:** `postgres-exporter:v0.17.1` (needed for Gate G) and cAdvisor `v0.60.5` (digest-only; unused, ~107 MB — remove after review). All scratch containers (`p8-*`) and the `p8net` network were removed.

## 13. Modified files

Repository (all uncommitted; mixed working tree — other sessions' changes are untouched):
* `infra/observability/prometheus/rules/saturation.yml` — Redis rules, memory-limit guard, 2 meta alerts, OOM description
* `infra/observability/prometheus/rules/eventpipeline.yml` — `OutboxNotDraining` fix; comment
* `infra/observability/prometheus/rules/gateway.yml` — comment only (Phase 6 pointer)
* `infra/observability/tests/rules/alert_rules.test.yml` — new, 15 tests
* `infra/observability/otel-collector.yaml` — self-metrics bind
* `docker-compose.prod.yml` — postgres-exporter digest pin (only that block)
* `.env.prod.example` — `RAW_RETENTION_DAYS`, `DOCKER_ROOT_DIR` comment
* `scripts/preflight-alertmanager-webhook.mjs` — new
* `services/telemetry-svc/tests/test_config_env_names.py` — new
* Docs: `OBSERVABILITY-ALERTS.md`, `architecture/REDIS_AND_SCALABILITY.md`, `operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` (§5.2), `PERFORMANCE_REMEDIATION_STATUS.md`, `WEBSOCKET_DEPLOYMENT_RUNBOOK.md`, `TELEMETRY.md`, `README.md`, this report.

Outside the repository: `/home/ubuntu/scratch-p8/` (scratch, safe to delete). **Not touched:** `.env`, `.env.prod`, any running container, `authorization.yml`, other sessions' files.

## 14. Outstanding authorizations and decisions

1. **Owner:** supply the real webhook URL (blocks Gates D/E).
2. **Operator:** authorize Gate F (reload/recreate Prometheus) — and tell the `authorization.yml` owner first.
3. **Operator:** authorize Gate D, E (one test notification to a human), G.
4. **Owner decisions:** `KafkaConsumerLagHigh` (reset vs silence), `HostDiskFillingUp` (free disk — also a prerequisite to any tracing), per-database postgres exporters for `PostgresDeadTuplesHigh`, cAdvisor path (defer, or a different collector for container metrics).
5. Separate: align the live `.env.prod` retention name (no behaviour change); never copy the example over `.env.prod` without reviewing `OTEL_EXPORTER_OTLP_ENDPOINT`.
6. The webhook value must never be printed or logged during any of the above.

## 15. Final readiness verdict

**PARTIAL.** The repository is correct and validated, the plan and rollbacks are written, and nothing in production changed. It is **not** `READY_FOR_PRODUCTION_AUTHORIZATION` because the destination webhook URL does not exist yet (the host file is not a URL), so human delivery cannot be verified and Gates D/E cannot pass. Once the owner supplies the URL and the preflight prints `OK`, the verdict becomes `READY_FOR_PRODUCTION_AUTHORIZATION` for Gates A–H as ordered in §10. Production alerting is **not** restored and must not be reported as restored until an authorized operator has run those gates and a human has confirmed receipt.
