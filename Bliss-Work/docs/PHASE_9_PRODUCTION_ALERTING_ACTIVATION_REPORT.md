# Phase 9 — Production Alerting Activation Report (Stage A)

**Status: Stage A complete, Stage B not authorized. Verdict: BLOCKED** (see §15 for exactly what unblocks it).
**Date:** 2026-11-05 (inspection 08:50–09:20 UTC). **Host:** this machine is production (compose project `task-board-prod`).
**Not applied to production:** nothing. No container was recreated, Prometheus was not reloaded, no notification was sent to a human, no environment file was edited, nothing was deleted or pruned. Evidence in §2 (config time, container creation times) and §13.

Vocabulary used for every claim below: **Prepared** (written, not run) · **Validated offline** (run in scratch, no production contact) · **Observed** (read-only on the live host, with date) · **Applied** (changed production — *none*) · **Runtime verified** · **Human receipt confirmed** (*not achieved*).

---

## 1. Executive summary

**Verdict: BLOCKED.** All safe repository, validation and preparation work is finished. Three conditions prevent reliable production execution, and none can be cleared from this session:

1. **No real webhook URL.** `node scripts/preflight-alertmanager-webhook.mjs` still fails 3 of 7 checks on the host secret file (not a URL, not https, no host). Alertmanager recreation and every notification test are stopped at Gate A. *(owner)*
2. **The root disk is at 98.6 %** (191 G of 193 G, 2.9 G free). The prompt forbids recreation until an operator addresses this. §10 lists measured consumers and candidate actions; nothing was deleted. *(operator)*
3. **`authorization.yml` has no owner decision.** It belongs to the unfinished Owner-governance work, loads automatically on the first Prometheus config activation, and 7 of its 8 rules depend on metrics that do not exist in production. *(owner of that file)*

**What changed in the repository (all offline-validated):**

* `ContainerMemoryNearLimit` split into three alerts with accurate semantics (`…NearLimit`, new `ContainerMemoryHighNoLimit`, new `ContainerTelemetryMissing`). Against live production data the old rule matches 56 series; the corrected rule matches **0**.
* `KafkaConsumerLagHigh`/`KafkaConsumerLagGrowing` no longer treat the dormant cross-region `auth-routing-*` consumer group (zero members by design on this single-site deployment) as an incident.
* `.env.prod.example` no longer ships tracing **enabled** (it would have switched tracing on fleet-wide if copied over `.env.prod`).
* 10 new promtool unit tests (25 total, all pass).
* Alertmanager config reviewed; one misleading comment corrected; behaviour proven end-to-end in an isolated Alertmanager over **HTTPS** with the production config unchanged (§11).

**Key findings that change the plan:**

* **cAdvisor v0.49.1 exports no Docker container at all** on this host — only systemd cgroups. So every container-level rule is blind, and the 56 false criticals were `system.slice`/`user.slice` cgroups with no limit. This is worse than Phase 8 recorded (it said "empty `name`").
* **Phase 9 order creates a first-notification problem** (§7): recreating Alertmanager *before* Prometheus means the first thing the human receives would be the 56 false criticals. Mitigation prepared and tested: two time-boxed, exact-match silences created in the same command as the recreate; they survive the recreate (tested).
* **`PostgresDeadTuplesHigh` stays blind even after postgres-exporter v0.17.1** (tested 3 ways, §9). Phase 8's "needs exporter work" was right; the exact limitation is now measured.
* **Running containers have uncapped Docker logs** (created before the compose `logging:` cap). cAdvisor's own log is 1.7 GB.

**Predicted production state after a full, authorized rollout:** 81 rules in the repository, 73 loaded if `authorization.yml` is excluded (81 if included). Day-one firing set: `HostDiskFillingUp` (real), `ConsumerDeadLettersPending` (real, after 1 h), `ContainerTelemetryMissing` (real gap, after 15 m) — down from 58.

**Production changes performed: none.** **Production alerting is not restored.**

---

## 2. Updated production baseline (Observed, read-only, 2026-11-05 08:50–09:20 UTC)

| Item | State |
|---|---|
| Repo HEAD / deployed tag | `8e2fe50a` / `99244974` (`.deploy/last-good`); 8 stashes preserved; 453 working-tree entries (concurrent sessions) |
| Disk `/` | 193 G total, 191 G used, **2.9 G free, 99 %** (98.55 % by `container_fs_usage_bytes`); inodes 19 % |
| Alertmanager | `prom/alertmanager:v0.27.0` (`sha256:e13b6ed5cb92…`), created **2026-09-08**, mounts the **dev** `alertmanager.yml`; its dev-sink webhook returns **404** on every delivery (`alertmanager_notifications_failed_total{integration="webhook"}` ≈ 0.01/s). Created before the prod config existed; never recreated because the Makefile deploy lists exclude observability |
| Prometheus | `prom/prometheus:v3.1.0` (`sha256:6559acbd5d77…`), started 2026-09-29, **last config load 2026-09-29T09:36:29Z**, `reloadConfigSuccess=true`; flags `--storage.tsdb.retention.time=30d --storage.tsdb.retention.size=8GB`; `--web.enable-lifecycle` off. TSDB 3.0 GB (flat: 2.98 G a week ago, 3.08 G a month ago), WAL 0.12 G, 14,528 head series, ~890 samples/s |
| Rules loaded | **32** of **81** in the repository, 15 groups, 4 files |
| Mounts | `prometheus.yml` single-file bind (**stale inode**: container sees 19 jobs, file has 23); `prometheus/rules` directory bind (live) |
| Other versions | postgres-exporter **v0.16.0** (`sha256:6999a7657e2f…`); otel-collector `0.115.1` (`sha256:d2da12c4336a…`); cAdvisor `v0.49.1` (`3cde6faf0791`); grafana 11.4.0; loki 3.3.2; tempo 2.6.1; redis_exporter v1.67.0; app images `99244974` |
| Active alerts | **58 firing** (56 `ContainerMemoryNearLimit`, 1 `HostDiskFillingUp`, 1 `KafkaConsumerLagHigh`) — classified in §4 |
| Restart baseline | prod containers with restarts: `postgres` 10, `kafka-exporter` 7 (pre-existing; compare after rollout) |
| Tracing | off: `.env` has `OTEL_EXPORTER_OTLP_ENDPOINT` present but **empty** (Phase 8 said "set" — corrected), `.env.prod` lacks it, running auth/task/messaging/ws-gateway have it unset |
| Docker | snap Docker 29.8, root `/var/snap/docker/common/var-lib-docker`, 60 containers running (some belong to other sessions / the dev project), no deleted-but-open files on disk (the `/dev/zero` entries are Postgres shared memory) |

---

## 3. Webhook readiness

| Check | Result |
|---|---|
| Real https URL supplied | **No.** The prompt forbids inventing or deriving one |
| `node scripts/preflight-alertmanager-webhook.mjs` (live, 2026-11-05 ~08:55) | **FAIL**, exit 1: PASS set / regular file / single line / no placeholder; **FAIL** parses as URL / scheme https / host present. The value was never printed |
| `node scripts/check-alertmanager-prod.mjs` | OK |
| `amtool check-config alertmanager.prod.yml` (offline, `--network none`) | SUCCESS: 1 receiver, 1 inhibit rule |
| Receiver | `oncall` — one `webhook_configs` entry, `url_file: /etc/alertmanager/secrets/webhook_url`, `send_resolved: true`. The URL is outside git, outside the environment and outside `docker inspect` |
| Routing | single route, receiver `oncall`. `amtool config routes test`: `severity=critical → oncall`, `severity=warning → oncall`, no severity label → `oncall`. No `continue`, no catch-all that drops, no dev-sink receiver in the prod file |
| Timers | `group_by [alertname, job]`, `group_wait 30s`, `group_interval 5m`, `repeat_interval 4h`, `resolve_timeout 5m` — reasonable; verified by observation in §11 |
| Inhibition | `critical` suppresses `warning` with equal `alertname`+`job`. **Every alertname is unique (81/81), so it matches nothing today.** Behaviour is harmless and deliberate; the comment claimed "same service" — corrected. A job-wide inhibit would hide distinct problems, so it was not changed |
| Notification timeout | v0.27 has no per-webhook `timeout` (added in v0.28); delivery is bounded by Alertmanager's default notify timeout and retry within `group_interval`. Not configurable here without an upgrade |
| Notification loop | none possible: Alertmanager only receives from Prometheus, and the webhook is outbound |
| Credentials in tracked files | none (`check-alertmanager-prod.mjs` OK; `url_file` indirection) |
| **Human delivery confirmed** | **No — not attempted** (Stage B) |

**Gate A: NOT PASSED.** Rollback configuration exists (§12).

---

## 4. Alert storm disposition (Gate C)

### 4.1 Firing now (58) and would-fire-on-activation

| Alert | Count | Class | Evidence | Disposition |
|---|---|---|---|---|
| `ContainerMemoryNearLimit` | 56 | **FALSE_POSITIVE** | All 56 are non-Docker cgroups (`/system.slice/*`, `/user.slice/*`) with `container_spec_memory_limit_bytes == 0` and no `name`; `x / 0 = +Inf > 0.9` | Expression corrected; new expression matches **0** live series; 9 unit tests |
| `KafkaConsumerLagHigh` | 1 | **FALSE_POSITIVE** (benign by design) | `auth-routing-site-a` on `routing.events.v1`, partition 11, lag 17,436, 0 members, +2.9k/day. `SITE_ENDPOINT_MAP` unset in `.env`, `.env.prod` and the running container, so `auth-svc/app/main.py:93` never starts the consumer. Same finding as Phase 5.3 (`PERFORMANCE_REMEDIATION_STATUS.md` §4.9) | `auth-routing-.*` excluded from both lag alerts, with a comment saying when to remove it; unit test |
| `HostDiskFillingUp` | 1 | **REAL_INCIDENT** | `/dev/sda1` 98.55 % | Not an expression defect. §10 |
| `ConsumerDeadLettersPending` *(loads on reload)* | 1 | **REAL_INCIDENT** (low severity) | One `consumer_dead_letters` row: `task_projector`, `task.assigned`, partition 3 offset 8, reason `retries_exhausted`, 8 attempts, quarantined **2026-10-23** (13 days old), error "assignee has no projected email". Metadata read through a read-only session; payload untouched | A person's task-assignment mail was never sent. **Not deleted, not re-driven** (needs authorization). Operator: `cmd/redrive-dead-letters` or mark resolved. Until then it pages every 4 h |
| `ContainerTelemetryMissing` *(new)* | 1 | **REAL_INCIDENT** (observability gap) | cAdvisor up, zero named container series | Fires 15 m after reload, by design |
| `AlertmanagerNotificationsFailing` *(loads on reload)* | 1 | **REAL_INCIDENT** (S12 symptom) | true now only because the dev sink 404s | Clears once Alertmanager is recreated — one more reason Alertmanager goes first |

**Totals:** 58 firing now → **57 FALSE_POSITIVE, 1 REAL_INCIDENT, 0 UNKNOWN.** Predicted firing after a full authorized rollout: **3 REAL, 0 false** (`HostDiskFillingUp`, `ConsumerDeadLettersPending`, `ContainerTelemetryMissing`) plus the transient `AlertmanagerNotificationsFailing` if Prometheus ever loads before Alertmanager is fixed. All 81 expressions were evaluated against live data (read-only): 0 errors, and only these five are true.

### 4.2 `ContainerMemoryNearLimit` redesign

cgroup v2 reports an unlimited limit as `0`; v1 reports ~9.2e18. The old form divided by it. Three questions, three alerts:

| Alert | Question | Expression essence | Sev |
|---|---|---|---|
| `ContainerMemoryNearLimit` | near an **enforced** limit? | `working_set{name!=""} / (limit{name!=""} > 0 < 1e15) > 0.9`, 5 m | critical |
| `ContainerMemoryHighNoLimit` *(new)* | high with **no** enforced limit (zero, v1 sentinel, or no limit series)? | `(working_set / on(instance) group_left machine_memory_bytes > 0.5) unless on(id,name,instance,job) (limit > 0 < 1e15)`, 10 m. `unless`, not `and`, so a container whose limit series is missing entirely is still evaluated. The 50 % threshold is a **judgement** (one container holding half the RAM), stated as such in the annotation — there is no measured baseline because cAdvisor cannot see containers | warning |
| `ContainerTelemetryMissing` *(new)* | no per-container data at all? | `up{job="cadvisor"} == 1 and on() absent(working_set{job="cadvisor",name!=""})`, 15 m | warning |

This does **not** hide real memory pressure: no limit no longer means "silently ignored" (that is `HighNoLimit`), and a blind source is itself an alert. The only thing the three cannot do is see containers cAdvisor does not export — which is why `ContainerTelemetryMissing` exists and fires today.

### 4.3 Regression tests (`infra/observability/tests/rules/alert_rules.test.yml`, 25 cases, all pass)

The eight cases the prompt required, plus the sentinel and the Kafka exclusion:

| # | Scenario | Result |
|---|---|---|
| 1 | normal usage (50 % of enforced limit) | nothing fires |
| 2 | near limit (95 %) | `NearLimit` fires (Phase 8 case, kept) |
| 3 | zero limit, high usage | `NearLimit` quiet, `HighNoLimit` fires; cgroup-v1 9.2e18 sentinel behaves identically |
| 4 | missing limit series | `NearLimit` quiet, `HighNoLimit` fires (not silently dropped) |
| 5 | missing metric | `TelemetryMissing` fires after 15 m (not at 10 m); quiet if named containers exist; quiet if cAdvisor is down |
| 6 | container restart (old id stale, new id appears) | only the new id alerts |
| 7 | several containers | `NearLimit` for the near one only, `HighNoLimit` for the unbounded one only |
| 8 | label changes (rename; empty `name`) | renamed container alerts under its new name; empty-`name` series never alerts |
| 9 | Kafka lag | dormant `auth-routing` group excluded; a real group at the same lag fires |

---

## 5. Rule inventory (all 81)

**Counts:** 81 alert rules in the repository (79 at Phase 8 + `ContainerMemoryHighNoLimit` + `ContainerTelemetryMissing`), all alertnames unique. By file: `gateway.yml` 28, `saturation.yml` 22, `eventpipeline.yml` 16, `authorization.yml` 8 (untracked, other session), `security.yml` 7. **Loaded in production: 32** (`security.yml` 7, `saturation.yml` 13, `gateway.yml` 8, `eventpipeline.yml` 4). `promtool check rules`: all 5 files SUCCESS. Owner of every tracked rule file: this repository (platform/infra); `authorization.yml`: the Owner-governance work stream (§6).

Columns: **Loaded** = exists in the running Prometheus today. **Unit-tested** = covered by a promtool case. **Live eval** = the expression, evaluated read-only against production now (`TRUE` = the condition holds at this instant, before `for`). Syntactic validity is not semantic correctness: the semantic review (exact expressions, labels and metric dependencies) is in the Phase 8 report's appendix; Phase 9 re-evaluated all 81 against live data and reviewed every rule that is TRUE, blind, or changed in Phases 8–9.

| # | Alert | File / group | Sev | for | Loaded | Unit-tested | Live eval | Activation decision |
|---|---|---|---|---|---|---|---|---|
| 1 | `AuditArchiveAuthdbGap` | authorization.yml / audit-archive | critical | 0s | no | no | no series | HOLD - owner decision required (section 6) |
| 2 | `AuditArchiveExportStalled` | authorization.yml / audit-archive | critical | 5m | no | no | no series | HOLD - owner decision required (section 6) |
| 3 | `AuditArchiveNotConfigured` | authorization.yml / audit-archive | warning | 1h | no | no | no series | HOLD - owner decision required (section 6) |
| 4 | `AuthzDegradedFallback` | authorization.yml / authorization-freshness | warning | 10m | no | no | no series | HOLD - owner decision required (section 6) |
| 5 | `AuthzFailClosed` | authorization.yml / authorization-freshness | critical | 2m | no | no | no series | HOLD - owner decision required (section 6) |
| 6 | `AuthzPublishFailing` | authorization.yml / authorization-freshness | critical | 5m | no | no | no series | HOLD - owner decision required (section 6) |
| 7 | `AuthzPublisherStalled` | authorization.yml / authorization-freshness | critical | 1m | no | no | no series | HOLD - owner decision required (section 6) |
| 8 | `OwnerNoticeEmailDeadLettered` | authorization.yml / owner-deletion-notices | warning | 0m | no | no | no series | HOLD - owner decision required (section 6) |
| 9 | `AuthRateLimitingSaturated` | eventpipeline.yml / auth-rate-limits | warning | 10m | yes | no | no series | Include (already loaded) |
| 10 | `MessageDeliveryAckSlow` | eventpipeline.yml / delivery-latency | warning | 15m | no | no | no series | Include (activates on reload; quiet on live data) |
| 11 | `MessagingConsumerFallingBehind` | eventpipeline.yml / delivery-latency | warning | 10m | no | no | no series | Include (activates on reload; quiet on live data) |
| 12 | `ConsumerDeadLettersPending` | eventpipeline.yml / event-consumers | warning | 1h | no | no | TRUE | Include. WILL FIRE after 1h - REAL (1 parked row, 13 d old); operator triage |
| 13 | `ConsumerQuarantineSpike` | eventpipeline.yml / event-consumers | critical | 0m | no | no | no series | Include (activates on reload; quiet on live data) |
| 14 | `ConsumerStuckOnOneEvent` | eventpipeline.yml / event-consumers | warning | 5m | no | no | no series | Include (activates on reload; quiet on live data) |
| 15 | `OutboxDeadLetterBacklog` | eventpipeline.yml / event-pipeline | warning | 10m | yes | no | no series | Include (already loaded) |
| 16 | `OutboxDeadLettered` | eventpipeline.yml / event-pipeline | critical | 0m | yes | no | no series | Include (already loaded) |
| 17 | `OutboxListenerDown` | eventpipeline.yml / event-pipeline | warning | 10m | no | no | no series | Include (activates on reload; quiet on live data) |
| 18 | `OutboxNotDraining` | eventpipeline.yml / event-pipeline | critical | 15m | yes | yes | no series | Include (already loaded); expression corrected in repo - live copy is the old one until reload |
| 19 | `OutboxOldestEventStale` | eventpipeline.yml / event-pipeline | warning | 2m | no | no | no series | Include (activates on reload; quiet on live data) |
| 20 | `OutboxOldestEventStaleCritical` | eventpipeline.yml / event-pipeline | critical | 5m | no | no | no series | Include (activates on reload; quiet on live data) |
| 21 | `OutboxRowsRejectedByBroker` | eventpipeline.yml / event-pipeline | warning | 15m | no | no | no series | Include (activates on reload; quiet on live data) |
| 22 | `PythonServiceOutboxDeadLettered` | eventpipeline.yml / event-pipeline | critical | 0m | no | no | no series | Include. dormant: counter born on first event (`outbox_dead_lettered_total`) |
| 23 | `PythonAuthRoutingConsumerStuck` | eventpipeline.yml / python-event-consumers | critical | 15m | no | no | no series | Include (activates on reload; quiet on live data) |
| 24 | `PythonConsumerStuckOnOneEvent` | eventpipeline.yml / python-event-consumers | warning | 30m | no | no | no series | Include (activates on reload; quiet on live data) |
| 25 | `WSGatewayClientsNotRenewingTokens` | gateway.yml / ws-gateway-capacity | warning | 20m | no | no | no series | Include (activates on reload; quiet on live data) |
| 26 | `WSGatewayOutboxWriteErrors` | gateway.yml / ws-gateway-capacity | critical | 5m | yes | no | no series | Include (already loaded) |
| 27 | `WSGatewayPerUserCapHit` | gateway.yml / ws-gateway-capacity | warning | 10m | yes | no | no series | Include (already loaded) |
| 28 | `WSGatewayRedisSlow` | gateway.yml / ws-gateway-capacity | warning | 10m | yes | no | no series | Include (already loaded) |
| 29 | `WSGatewayRefusingConnectionsAtNodeCap` | gateway.yml / ws-gateway-capacity | critical | 2m | yes | no | no series | Include (already loaded) |
| 30 | `WSGatewaySheddingSlowConsumers` | gateway.yml / ws-gateway-capacity | warning | 10m | yes | no | no series | Include (already loaded) |
| 31 | `WSGatewayCrossNodeDeliveryUnroutable` | gateway.yml / ws-gateway-cross-node | critical | 15m | yes | no | no series | Include (already loaded) |
| 32 | `WSGatewayCrossNodePushFailing` | gateway.yml / ws-gateway-cross-node | warning | 10m | yes | no | no series | Include (already loaded) |
| 33 | `WSGatewayClientFramesRejected` | gateway.yml / ws-gateway-delivery | warning | 10m | no | no | no series | Include (activates on reload; quiet on live data) |
| 34 | `WSGatewayConsumeLagAgeHigh` | gateway.yml / ws-gateway-delivery | warning | 10m | no | no | no series | Include (activates on reload; quiet on live data) |
| 35 | `WSGatewayConsumerPaused` | gateway.yml / ws-gateway-delivery | critical | 5m | no | no | no series | Include (activates on reload; quiet on live data) |
| 36 | `WSGatewayDeliveryAcksFailing` | gateway.yml / ws-gateway-delivery | warning | 10m | no | no | no series | Include (activates on reload; quiet on live data) |
| 37 | `WSGatewayDeliveryLatencyHigh` | gateway.yml / ws-gateway-delivery | warning | 10m | no | no | no series | Include (activates on reload; quiet on live data) |
| 38 | `WSGatewayFramesShedBehindSlowDependency` | gateway.yml / ws-gateway-delivery | warning | 5m | no | no | no series | Include (activates on reload; quiet on live data) |
| 39 | `WSGatewayHelloSlow` | gateway.yml / ws-gateway-delivery | warning | 10m | no | no | no series | Include (activates on reload; quiet on live data) |
| 40 | `WSGatewayInternalPushRejected` | gateway.yml / ws-gateway-delivery | warning | 5m | no | no | no series | Include (activates on reload; quiet on live data) |
| 41 | `WSGatewayParkFailing` | gateway.yml / ws-gateway-delivery | critical | 5m | no | no | no series | Include (activates on reload; quiet on live data) |
| 42 | `WSGatewayParkingDisabled` | gateway.yml / ws-gateway-delivery | warning | 10m | no | no | no series | Include (activates on reload; quiet on live data) |
| 43 | `WSGatewayPersistBacklog` | gateway.yml / ws-gateway-delivery | warning | 2m | no | no | no series | Include (activates on reload; quiet on live data) |
| 44 | `WSGatewayPersistStuck` | gateway.yml / ws-gateway-delivery | critical | 2m | no | no | no series | Include (activates on reload; quiet on live data) |
| 45 | `WSGatewayPushShed` | gateway.yml / ws-gateway-delivery | warning | 10m | no | no | no series | Include (activates on reload; quiet on live data) |
| 46 | `WSGatewayRecipientsParked` | gateway.yml / ws-gateway-delivery | warning | 1m | no | no | no series | Include (activates on reload; quiet on live data) |
| 47 | `WSGatewayReplayFailing` | gateway.yml / ws-gateway-delivery | warning | 10m | no | no | no series | Include (activates on reload; quiet on live data) |
| 48 | `WSGatewayReplayHydrateFailing` | gateway.yml / ws-gateway-delivery | warning | 10m | no | no | no series | Include (activates on reload; quiet on live data) |
| 49 | `WSGatewayStageTimeouts` | gateway.yml / ws-gateway-delivery | warning | 15m | no | no | no series | Include (activates on reload; quiet on live data) |
| 50 | `WSRoutedConsumerStuck` | gateway.yml / ws-gateway-delivery | critical | 2m | no | no | no series | Include (activates on reload; quiet on live data) |
| 51 | `WSRoutedLivePushAbandoned` | gateway.yml / ws-gateway-delivery | warning | 1m | no | no | no series | Include (activates on reload; quiet on live data) |
| 52 | `WSGatewayTurnUnavailable` | gateway.yml / ws-gateway-media | critical | 15m | yes | no | no series | Include (already loaded) |
| 53 | `AlertmanagerDown` | saturation.yml / observability-meta | critical | 5m | no | yes | no series | Include (activates on reload; quiet on live data) |
| 54 | `AlertmanagerNotificationsFailing` | saturation.yml / observability-meta | critical | 10m | no | yes | TRUE | Include. true now only because the dev sink 404s (S12); clears once Alertmanager is recreated - hence Alertmanager FIRST |
| 55 | `ContainerCPUThrottled` | saturation.yml / saturation-containers | warning | 10m | yes | no | no series | Include. BLIND - cAdvisor exports no `container_cpu_cfs_*` for Docker containers |
| 56 | `ContainerMemoryHighNoLimit` | saturation.yml / saturation-containers | warning | 10m | no | yes | no series | Include. BLIND until cAdvisor sees containers; new in Phase 9 |
| 57 | `ContainerMemoryNearLimit` | saturation.yml / saturation-containers | critical | 5m | yes | yes | no series | Include. BLIND until cAdvisor sees containers (fires nothing today, correctly); `ContainerTelemetryMissing` reports the blindness; expression corrected in repo - live copy is the old one until reload |
| 58 | `ContainerOOMKilled` | saturation.yml / saturation-containers | critical | 0s | yes | no | no series | Include. BLIND for Docker containers (cAdvisor exports none); can still fire for systemd cgroups, labelled by `id` |
| 59 | `ContainerTelemetryMissing` | saturation.yml / saturation-containers | warning | 15m | no | yes | TRUE | Include. WILL FIRE after 15m - REAL (observability gap); new in Phase 9 |
| 60 | `DbPoolNearExhaustion` | saturation.yml / saturation-db-pools | warning | 5m | no | no | no series | Include (activates on reload; quiet on live data) |
| 61 | `MessagingDbPoolAcquireFailuresSustained` | saturation.yml / saturation-db-pools-messaging | critical | 5m | no | no | no series | Include (activates on reload; quiet on live data) |
| 62 | `MessagingDbPoolNearExhaustion` | saturation.yml / saturation-db-pools-messaging | warning | 5m | no | no | no series | Include (activates on reload; quiet on live data) |
| 63 | `HostDiskFillingUp` | saturation.yml / saturation-host | warning | 15m | yes | no | TRUE | Include. FIRING - REAL (disk 98.6%); loaded already |
| 64 | `KafkaConsumerLagGrowing` | saturation.yml / saturation-kafka | critical | 5m | yes | no | no series | Include. quiet; same `auth-routing-.*` exclusion applied for consistency - expression changed in repo, live copy is the old one until reload |
| 65 | `KafkaConsumerLagHigh` | saturation.yml / saturation-kafka | warning | 10m | yes | yes | no series | Include. FIRING today (benign by design: `auth-routing-site-a`, zero members); FIXED - group excluded |
| 66 | `PostgresCacheHitRatioLow` | saturation.yml / saturation-postgres | warning | 15m | yes | no | no series | Include (already loaded) |
| 67 | `PostgresConnectionsCritical` | saturation.yml / saturation-postgres | critical | 2m | yes | no | no series | Include (already loaded) |
| 68 | `PostgresConnectionsHigh` | saturation.yml / saturation-postgres | warning | 5m | yes | no | no series | Include (already loaded) |
| 69 | `PostgresDeadTuplesHigh` | saturation.yml / saturation-postgres | warning | 30m | yes | no | no series | Include. BLIND - `pg_stat_user_tables_*` is not exported (the exporter queries only the DSN's database, `postgres`; v0.17.1 does not fix it, section 9) |
| 70 | `RedisMemoryCritical` | saturation.yml / saturation-redis | critical | 2m | yes | no | no series | Include (already loaded) |
| 71 | `RedisMemoryHigh` | saturation.yml / saturation-redis | warning | 10m | yes | no | no series | Include (already loaded) |
| 72 | `RedisRejectingConnections` | saturation.yml / saturation-redis | critical | 1m | no | yes | no series | Include (activates on reload; quiet on live data) |
| 73 | `RedisRejectingWrites` | saturation.yml / saturation-redis | critical | 1m | yes | yes | no series | Include (already loaded); expression corrected in repo - live copy is the old one until reload |
| 74 | `RedisUnreachable` | saturation.yml / saturation-redis | critical | 2m | no | yes | no series | Include (activates on reload; quiet on live data) |
| 75 | `AuthCredentialStuffingBurst` | security.yml / security.auth | warning | 2m | yes | no | no series | Include (already loaded) |
| 76 | `AuthCredentialStuffingHigh` | security.yml / security.auth | critical | 1m | yes | no | no series | Include (already loaded) |
| 77 | `CoreServiceDown` | security.yml / security.availability | critical | 1m | yes | no | no series | Include (already loaded) |
| 78 | `ServiceCritical5xxErrorRate` | security.yml / security.errors | critical | 2m | yes | no | no series | Include (already loaded) |
| 79 | `ServiceHigh5xxErrorRate` | security.yml / security.errors | warning | 5m | yes | no | no series | Include (already loaded) |
| 80 | `PythonRateLimitRejectionsSpike` | security.yml / security.ratelimit | warning | 2m | yes | no | no series | Include (already loaded) |
| 81 | `RateLimitRejectionsSpike` | security.yml / security.ratelimit | warning | 2m | yes | no | no series | Include (already loaded) |

**Dispositions:** 73 rules **Include** (of which 5 are blind and 1 dormant, labelled so); 8 **HOLD** (`authorization.yml`). No rule is "activated to reach 81/81": the `authorization.yml` eight wait for a decision.

**Blind rules — explicit:** `PostgresDeadTuplesHigh` (§9), `ContainerCPUThrottled` (no `container_cpu_cfs_*` for Docker containers), `ContainerMemoryNearLimit`, `ContainerMemoryHighNoLimit`, `ContainerOOMKilled` (cAdvisor exports no Docker container). Silence from these is **not** health; `ContainerTelemetryMissing` says so out loud. `PythonServiceOutboxDeadLettered` is dormant, not blind: its counter is born on the first dead-letter.

**Required checks:** `HostDiskFillingUp` real (§10). `KafkaConsumerLagHigh` benign, fixed (§4). `ConsumerDeadLettersPending` real, untouched (§4). `RedisRejectingWrites` — Phase 8 expression `sum by (instance) (increase(redis_errors_total{err="OOM"}[5m])) > 0`, unit-tested to fire on OOM errors and to stay quiet on rejected connections alone (`RedisRejectingConnections` handles those); Phase 8 also proved it end-to-end on a scratch Redis. Not re-run in Phase 9 (no change).

---

## 6. Authorization file

| Item | Evidence |
|---|---|
| Status | `infra/observability/prometheus/rules/authorization.yml`, **untracked**, 5,471 bytes, last modified 2026-11-05 06:33 UTC (today — the work is live, not abandoned) |
| Owner | the Owner-governance work stream: untracked siblings `services/auth-svc/migrations/0026…0031`, `app/authz_publish.py`, `app/audit_archive.py`, `services/shared/authz_version/`, `infra/postgres/audit/`, `docs/OWNER_GOVERNANCE_PHASE_*`. Its runbook `docs/operations/OWNER_GOVERNANCE.md` now exists (created 08:38 today, also untracked) — Phase 8's "missing" is out of date |
| Rules | 8: `AuthzPublisherStalled`, `AuthzPublishFailing`, `AuthzFailClosed`, `AuthzDegradedFallback`, `OwnerNoticeEmailDeadLettered`, `AuditArchiveNotConfigured`, `AuditArchiveExportStalled`, `AuditArchiveAuthdbGap` |
| Valid? | `promtool check rules`: SUCCESS, 8 rules. All 8 evaluate without error |
| Dependencies | 6 service metric families (`authz_publisher_last_success_timestamp_seconds`, `authz_publish_failures_total`, `authz_check_total`, `audit_archive_enabled`, `audit_archive_last_success_timestamp_seconds`, `audit_archive_authdb_gaps_total`) — **0 series in production**: the code that emits them is untracked and undeployed. Plus `kafka_topic_partition_current_offset{topic="email-worker-dlq"}`, which exists (12 series, all 0) |
| Operational consequence if loaded today | 7 of 8 can never fire (absent metrics → empty vector). `OwnerNoticeEmailDeadLettered` is live: `for: 0m` on any increase of the `email-worker-dlq` offset in 15 m — it would page on **any** email dead-letter, not only Owner notices (its own summary says "possibly"). **Later**, when governance deploys: `AuditArchiveNotConfigured` fires after 1 h unless `AUDIT_ARCHIVE_DATABASE_URL` is configured, and `AuthzPublisherStalled`/`AuthzFailClosed` are critical |
| Why it needs a decision | it loads through the `/etc/prometheus/rules/*.yml` glob without anyone choosing to; the prompt forbids letting an unreviewed file in "merely because it is mounted" and forbids editing/moving/excluding it by touching that file |

**Decision requested (none taken):**

* **A — Exclude for now (recommended).** Change `rule_files` in the *tracked* `prometheus.yml` from the glob to the four tracked files. Does not touch the other session's file; the other session re-adds one line when it deploys. Loaded count would be **73**. The change is small but it is a decision about a tracked config shared by dev compose, so it is **not applied**; the patch is in Appendix A.
* **B — Include.** Safe in effect today (7 inert + 1 live alert). Needs that owner's confirmation. Loaded count **81**.
* **C — Wait** for the owner; hold Prometheus.

---

## 7. Prometheus rollout (Prepared + Validated offline; **not applied**)

**What the recreate does:** loads the *current* `prometheus.yml` (23 jobs: adds `otel-collector-self`, `billing-svc`, `sticky-svc`, `sticky-relay`) and all rule files. Rules alone could be loaded by `SIGHUP`, but the stale single-file bind means the new jobs need a recreate. Image, flags (`30d`, `8GB`), network and the `promdata` volume are unchanged, so the TSDB and scrape history are kept. A scrape gap of ~15–30 s is expected.

**The four new jobs (reachability probed from the prod network, 2026-11-05):**

| Job | Target | Result |
|---|---|---|
| `billing-svc` | `billing-svc:8010` (dns_sd, 2 replicas running) | `/metrics` answers (51 lines) |
| `sticky-svc` | `sticky-svc:8008` (dns_sd, 2 replicas) | answers (198 lines) |
| `sticky-relay` | `sticky-relay:8010` (static) | answers (21 lines) |
| `otel-collector-self` | `otel-collector:8888` | **unreachable** until the collector is recreated (§8). It will show DOWN in the interval; no alert watches it, so nothing pages |

Note: billing-svc, sticky-svc and sticky-relay **are** running in production (healthy, 2 days). Older docs saying billing is "not running" are stale.

**The first-notification problem (new in Phase 9).** The prompt mandates Alertmanager first, human delivery confirmed, *then* Prometheus. Prometheus keeps re-sending its 58 alerts every minute, so a fresh Alertmanager would deliver them 30 s after it starts: one critical message carrying 56 false alerts, plus the Kafka warning. Grouping already limits this to **3 notifications, not 58** (observed in §11), but a false critical page on the first contact is a bad test of a pager.

*Mitigation (tested offline):* in the same command that recreates Alertmanager, add two time-boxed silences with exact matchers — `alertname=ContainerMemoryNearLimit` and `alertname=KafkaConsumerLagHigh consumergroup=auth-routing-site-a` (2 h). `HostDiskFillingUp` is deliberately **not** silenced, so the first genuine page is a real incident (this satisfies the phase's success criterion in itself). Tested: silences are stored in the Alertmanager data volume and survive stop → remove → recreate on the same volume; with silences in place the silenced alert produced no notification while `HostDiskFillingUp` was delivered. Timing margin: Prometheus resends at most every 60 s and `group_wait` is 30 s, so the silences must exist within ~30 s of the container starting; the command waits for `/-/ready` first. Expire the two silences after the corrected rules are loaded. **Creating these silences is a production mutation and needs authorization.** Alternative: accept the false critical (tell the human in advance).

**Post-recreate verification (Stage C):** `lastConfigTime` is now; `reloadConfigSuccess=true`; loaded alerting rules equals the decided number (73 or 81, **reported, not assumed**); 23 jobs; every target up except `otel-collector-self`; `/api/v1/alerts` shows none of the 56; no rule file other than the approved ones; `count(up offset 1d)` still returns data (TSDB preserved).

---

## 8. Collector rollout (Prepared + Validated offline; **not applied**)

* **Defect:** collector 0.115.1 binds its self-metrics to `localhost:8888`; verified unreachable from the network (`otel-collector:8888` refuses). `otel-collector-self` could never be up.
* **Fix (in repo):** `service: telemetry: metrics: address: 0.0.0.0:8888`. `otelcol-contrib validate`: exit 0 (re-run in Phase 9). The config is a single-file bind mount, so a **recreate** is required; the collector keeps no state.
* **Tracing stays off:** pipelines exist but no service exports (`OTEL_EXPORTER_OTLP_ENDPOINT` unset in every running service). This change does not alter that. Port 8888 is on the private compose network only; no host port is published.
* **Verify after recreate:** `otel-collector:8888/metrics` answers from the prod network; `up{job="otel-collector-self"} == 1`; `otelcol_*` series present; no service env changed.

---

## 9. Exporter rollout

### postgres-exporter (Prepared + Validated offline; **not applied**)

* Running: **v0.16.0**, on PG 17.10, where `stat_bgwriter` fails every 15 s (`column "checkpoints_timed" does not exist` — observed in its log 2026-11-05 09:16). Compose pins **v0.17.1 by digest** `sha256:38606faa…699b17`; the local image's digest was re-verified identical in Phase 9. `docker compose config -q`: exit 0.
* Alert dependencies present in both versions: `pg_settings_max_connections`, `pg_stat_activity_count`, `pg_stat_database_blks_hit/read`. No Grafana dashboard references any `pg_*` metric. No credentials or schemas change; PostgreSQL is not restarted.
* **`PostgresDeadTuplesHigh` remains blind.** Production's `stat_user_tables` collector reports success but emits **0** `pg_stat_user_tables_*` series: it only queries the database in the DSN (`postgres`), which has no user tables, though `pg_stat_database_*` covers all 9. Phase 9 tested whether v0.17.1 fixes this, on a scratch PG 17 with two app databases:

  | Attempt (v0.17.1) | Result |
  |---|---|
  | `PG_EXPORTER_AUTO_DISCOVER_DATABASES=true` (what compose sets; log: *"DEPRECATED"*) | still **0** `pg_stat_user_tables` series |
  | comma-separated DSNs, one per database | `/metrics` returns **HTTP 500** (all DSNs share the fingerprint `host:port`) |
  | `/probe` multi-target | not tested |

  **Remediation proposal (separate, owner decision):** one `postgres-exporter` per application database (9 × 128 MB limit), or a SQL exporter with an explicit per-database query, or re-express the rule on a metric the exporter does emit. Until then the rule is **BLIND**.

### cAdvisor (decision: **do not change**)

* Running **v0.49.1**. It logs `failed to identify the read-write layer ID` for every Docker container (≈600 lines per 10 min) and exports **no** `docker-*.scope` cgroup — zero named container series, 61 unnamed zero-limit system cgroups, one root.
* Phase 8 tested v0.60.5 (with the correct `DOCKER_ROOT_DIR`): it sees containers but still leaves `name` empty. It was **not** deployed and is not recommended. Phase 9 did not re-run that test.
* Container-level telemetry is therefore an open implementation gap. Options, none applied: wait for a cAdvisor release that supports the containerd snapshotter; map `id` → container name by relabelling from the Docker API; or replace cAdvisor for container metrics. Until then `ContainerCPUThrottled` stays classified **blind**, and `ContainerTelemetryMissing` makes the gap visible.
* Not changed: the compose cAdvisor block, the image, `.env.prod`. `DOCKER_ROOT_DIR` is documented in `.env.prod.example` (commented).

---

## 10. Disk remediation (nothing performed)

**Original usage:** 191 G / 193 G, 2.9 G free (98.6 %), inodes 19 %. **Root cause:** not one thing — the host is shared by many sessions' scratch work, Docker caches and uncapped logs, with no headroom policy. Prometheus is **not** a cause (3.0 G, flat).

| Consumer | Size | Notes |
|---|---|---|
| `/home/ubuntu` | **95 G** | `BlissWork` 15 G, `.gradle` 12 G, `.vscode-server` 8.4 G, `scratch-*`/`bw-*`/`bwfix-nav`/… trees **39 G** (40 directories: `scratch-*`, `bw-*`, `bwfix-nav`, `claude-scratch`, `deploy-worktrees`, `release-candidates`; the `scratch-*`/`bw-*` ones date from 2026-10-10 to today), `Android` 5.2 G, `.cache` 4.6 G, `.npm` 3.8 G |
| Docker (`/var/snap/docker/common/var-lib-docker`) | **76 G** | containerd content/snapshots 42 G; volumes 30 G; container logs 4.7 G; buildkit 0.1 G |
| Docker images | 22.1 G (99 images, 72 active) | **11.2 G reclaimable** |
| Docker volumes | 31.1 G (371; 24 in use) | **25.4 G unused** across 347 volumes |
| Docker build cache | 22.7 G (439 entries) | `system df` reports 1.4 G reclaimable, `builder du` 22.7 G — reconcile before pruning |
| `/var/log` 2.4 G · `/var/backups/blisswork` 1.5 G · journal 0.23 G · `/usr` 6.6 G · `/root` 0.6 G | | |
| Container logs (uncapped) | 4.7 G | integrations-svc (dev project) 1.8 G; **cAdvisor 1.7 G**; telemetry-svc 0.31 G; prod postgres 0.21 G; dev postgres 0.15 G. Running observability containers date from 2026-09-08, **before** the compose `logging:` cap (`10m × 3`), and the daemon sets no `log-opts` |

**Candidates (none executed; each needs the operator):**

| Action | Recovers | Risk | Rollback |
|---|---|---|---|
| Recreate cAdvisor (same image) so it picks up the log cap | ~1.7 G | brief metrics gap. **Must pass `DOCKER_ROOT_DIR=/var/snap/docker/common/var-lib-docker`** or the recreate fails *after* the old container is removed (Phase 8) | recreate again |
| Review the 347 unused volumes by name/label; remove only rebuildable caches (`*_node_modules`, `*_electron_cache`: ≈ 4.6 G) | ≈ 4.6 G, up to 25 G | **an anonymous hash-named volume may be old database data** (largest: 1.25 G) — inspect before removing; **never `volume prune`** | none for a removed volume — take a tarball first if unsure |
| Docker builder cache older than a threshold (`builder prune --filter until=…`) | 1.4–22.7 G | next builds are slower; check no build is running | rebuild |
| Dangling images only | part of 11.2 G | low; **not** `image prune -a` | re-pull/rebuild |
| Truncate the three largest dev-project json logs | ~2.3 G | those belong to the dev project and other sessions; losing log history | none |
| Remove unused cAdvisor v0.60.5 image `ghcr.io/google/cadvisor@sha256:763aecf1c32c2be8a1a75f9abfc2fc461005c9dbbaa39cb356b354aac1296dbe` (106,587,875 bytes, no tags, 0 containers, nothing references it) | 107 MB | none; re-pullable | `docker pull` by digest |
| My scratch: `/home/ubuntu/scratch-p7` (14 M), `scratch-p8` (34 M) | 48 M | none (mine) | — |
| Other sessions' scratch trees, `.gradle`, `.cache`, `.npm`, `Android` | up to ~35 G | **not mine to judge**; ask their owners | — |

**Target before Stage B:** bring `/` under **90 %** (≥ 19 G free) so the rollout has headroom and `HostDiskFillingUp` (> 80 %) is not still firing when it is activated — otherwise the first real page is permanent. The four images the rollout needs are **already on the host**; it pulls nothing. A monitoring change does not fix capacity: **the disk remains a critical operational risk regardless of anything in this report.**

Remaining risks: Postgres, Kafka and Redis share this volume (a full disk stops Postgres writes); no log rotation on running containers; no headroom policy for session scratch.

---

## 11. Notification verification

**Production: not performed** (blocked at Gate A; Stage B unauthorized). **Human receipt: not confirmed. Production alerting is not restored.**

**Isolated test (Validated offline).** A scratch `prom/alertmanager:v0.27.0` on the host network (loopback port 19093, cluster port disabled), running `alertmanager.prod.yml` **unchanged** except the secret-file path, pointed at a mock **HTTPS** receiver on 127.0.0.1 with a throw-away self-signed CA trusted through `SSL_CERT_FILE`. Throw-away URL, not a real secret. Alerts were POSTed to its API; no scratch Prometheus.

| Check | Observed |
|---|---|
| HTTPS delivery through the unchanged prod config | yes — mock received JSON v4 payloads, `receiver="oncall"` |
| Critical and warning both routed | yes (`P9CriticalTest`, `P9WarningTest`) |
| **56 identical alerts** (the real storm) | delivered as **one** notification with 56 alerts; 3 notifications total for 58 alerts |
| Timing | first delivery 09:10:02, 31 s after posting (= `group_wait`) |
| Deduplication | the same 58 alerts re-posted 76 s later produced **no** new notification |
| Resolved notification | critical resolved at 09:11:17; `status="resolved"` delivered **09:15:02** — i.e. up to `group_interval` (5 min) after the first notification, 3 min 45 s after the resolve. **Tell the human to expect that delay** |
| Silence | suppresses exactly the matched alert; persists across stop → remove → recreate on the same volume; `HostDiskFillingUp` still delivered |
| Inhibition | not exercised (matches nothing, §3) |

Cleanup: scratch containers, volume, network and mock receiver removed by exact name/PID file (no pattern kills). Production Alertmanager untouched (created 2026-09-08).

**Success criterion — a genuine production alert reaching the intended human, and its recovery — is NOT met.**

---

## 12. Rollback (Prepared; baseline captured read-only)

Previous state, recorded 2026-11-05 (env vars deliberately **not** captured — the exporter's contains the DB password):

| Service | Container created | Image | Config mounts | Restart | Limits |
|---|---|---|---|---|---|
| alertmanager | 2026-09-08 04:59:44 | `prom/alertmanager:v0.27.0` `sha256:e13b6ed5cb929eeaee733479dce55e10eb3bc2e9c4586c705a4e8da41e5eacf5` | `…/alertmanager/alertmanager.yml` (dev sink) → `/etc/alertmanager/alertmanager.yml`; volume `alertmanagerdata` → `/alertmanager` | unless-stopped | 128 M |
| prometheus | 2026-09-08 04:59:44 | `prom/prometheus:v3.1.0` `sha256:6559acbd5d770b15bb3c954629ce190ac3cbbdb2b7f1c30f0385c4e05104e218` | `prometheus.yml` (stale inode, sha `1d0bf79c…`) and `prometheus/rules` ro; volume `promdata` → `/prometheus` | unless-stopped | 512 M |
| otel-collector | 2026-09-08 04:59:44 | `otel/opentelemetry-collector-contrib:0.115.1` `sha256:d2da12c4336a79758826700be9e21ecf4a9f7d945b7f8a58ba55ee3fa45427c8` | `otel-collector.yaml` ro | unless-stopped | 256 M |
| postgres-exporter | 2026-09-08 04:59:44 | `prometheuscommunity/postgres-exporter:v0.16.0` `sha256:6999a7657e2f2fb0ca6ebf417213eebf6dc7d21b30708c622f6fcb11183a2bb0` | env only | unless-stopped | 128 M |

All four old images remain in the local image store, so no rollback needs a pull. Scratch copy of this record: `/home/ubuntu/scratch-p8/p9/rollback-baseline.jsonl`.

| Step | Rollback | Preserves | Limitation |
|---|---|---|---|
| Alertmanager recreate | point the compose mount line back at `alertmanager.yml` and `$DC up -d --no-deps --force-recreate alertmanager`. Silences/nflog live in `alertmanagerdata` (kept) | volume, image | returns to **no human delivery** (dev sink, 404). Use only if the new one floods or misbehaves |
| Routing / receiver | edit `alertmanager.prod.yml` (tracked; `git diff`), `amtool check-config`, then `POST 127.0.0.1:9093/-/reload` (lifecycle API is on by default in Alertmanager) or recreate | state | — |
| Prometheus recreate | restore the previous `prometheus.yml` content to the host file (`git show HEAD:Bliss-Work/infra/observability/prometheus.yml`, or the Step-0 copy), then recreate prometheus again. **A reload alone cannot revert the config** (the mount is by inode) | `promdata` untouched | the 4 jobs and all new rules come back off |
| Rule files | revert with `git show 8e2fe50a:Bliss-Work/infra/observability/prometheus/rules/<file>`, then `kill -HUP $(docker inspect -f '{{.State.Pid}}' task-board-prod-prometheus-1)` (rules dir is a live mount) | TSDB | do not delete `authorization.yml` unless its owner agrees |
| Collector | revert the `telemetry:` block, recreate `otel-collector` | — (stateless) | `otel-collector-self` goes DOWN again |
| postgres-exporter | set the compose image back to `prometheuscommunity/postgres-exporter:v0.16.0`, recreate `postgres-exporter` | metrics history | old version resumes logging the bgwriter error every 15 s |

If a previous image or config cannot be recovered the relevant gate is **BLOCKED**. Today all four can. Never use `down`, `rm -v`, volume removal or `system prune` as rollback.

---

## 13. Validation

| Check | Result |
|---|---|
| `promtool check config` (host `prometheus.yml` + all 5 rule files; 22/16/34/7/8 rules) | SUCCESS |
| `promtool check rules` per file | SUCCESS (`saturation.yml` 22) |
| `promtool test rules` (25 cases: 15 Phase 8 + 10 Phase 9) | SUCCESS |
| All 81 expressions evaluated read-only against production | 0 errors; true now: exactly `ConsumerDeadLettersPending`, `ContainerTelemetryMissing`, `HostDiskFillingUp`, `AlertmanagerNotificationsFailing` |
| New memory expressions vs live data | `NearLimit` 0 series (was 56), `HighNoLimit` 0, `TelemetryMissing` 1 |
| `amtool check-config alertmanager.prod.yml`; `amtool config routes test` | SUCCESS; critical/warning/unlabelled → `oncall` |
| Isolated Alertmanager over HTTPS (§11) | pass: delivery, grouping, dedupe, resolved, silence persistence |
| `otelcol-contrib validate` | exit 0 |
| `docker compose … -p task-board-prod config -q` | exit 0 |
| `docker compose … --dry-run up -d --no-deps --force-recreate <svc>` for alertmanager, prometheus, otel-collector, postgres-exporter | each touches only its own container |
| `scripts/check-alertmanager-prod.mjs` | OK |
| `scripts/preflight-alertmanager-webhook.mjs` (live) | **FAIL** (expected; no URL) |
| Scratch PG 17 + postgres-exporter v0.17.1 (auto-discover; multi-DSN) | no per-table series; multi-DSN → HTTP 500 |
| Retention (`RAW_RETENTION_DAYS`, `services/telemetry-svc/tests/test_config_env_names.py`) | Phase 8: 5 passed (not re-run; no change) |

**Not executed, and why:** any production recreation, reload, silence, test alert or human-receipt check (Stage B not authorized; no webhook URL); `/probe` multi-target exporter test (time-boxed); cAdvisor v0.60.5 re-test (Phase 8 evidence stands; prompt forbids deploying it); WebSocket alerts end-to-end (they are not loaded in production — verify after the reload).

**Incidents / disclosures:** (1) Phase 8: a scratch cleanup trap used a broad `pkill -x python3 -f`; Phase 9 used PID files and exact container names only. (2) Phase 9 started scratch containers `p9-*` and a Docker network/volume — all removed; `docker ps -a | grep ^p9-` = 0. (3) I pulled nothing new in Phase 9. (4) A Phase 8 statement was wrong and is corrected here and in `DEPLOYMENT_AND_INFRASTRUCTURE.md` §5.2: `.env` has `OTEL_EXPORTER_OTLP_ENDPOINT` present but empty, not set.

---

## 14. Changed files

**Repository (Phase 9, this session):**

| Path | Change |
|---|---|
| `infra/observability/prometheus/rules/saturation.yml` | `ContainerMemoryNearLimit` rewritten (enforced-limit only); new `ContainerMemoryHighNoLimit`, `ContainerTelemetryMissing`; `auth-routing-*` excluded from `KafkaConsumerLagHigh` and `KafkaConsumerLagGrowing` |
| `infra/observability/tests/rules/alert_rules.test.yml` | +10 cases (25 total) |
| `infra/observability/alertmanager/alertmanager.prod.yml` | comment only: inhibit rule described accurately |
| `.env.prod.example` | `OTEL_EXPORTER_OTLP_ENDPOINT` commented out with the reason |
| `docs/PHASE_9_PRODUCTION_ALERTING_ACTIVATION_REPORT.md` | new (this file) |
| `docs/OBSERVABILITY-ALERTS.md`, `docs/operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` (§5.2 correction, new §5.3), `docs/PERFORMANCE_REMEDIATION_STATUS.md`, `docs/README.md` | Phase 9 status |

Phase 8 changes (`docker-compose.prod.yml` postgres-exporter pin, `otel-collector.yaml`, `eventpipeline.yml`, preflight script, retention test, etc.) are unchanged and listed in the Phase 8 report §13.

**Production mutations: none.** Outside the repository: memory notes; scratch under `/home/ubuntu/scratch-p8/` (deletable). `authorization.yml` and every other session's file were read, not modified.

---

## 15. Remaining actions

**Owner decisions**
1. Supply the real https webhook URL through the secret file named by `ALERTMANAGER_WEBHOOK_URL_FILE` (never in chat or a terminal history); re-run the preflight until it prints OK.
2. `authorization.yml`: A (exclude via `rule_files`), B (include) or C (wait) — §6.
3. Choose how to handle the first notifications: the two tested silences (recommended) or accept a false critical.
4. Name a human to confirm receipt and recovery, and agree they will see a resolved notice up to ~5 min late.
5. `PostgresDeadTuplesHigh`: per-database exporters, a SQL exporter, or accept the blind spot. Container telemetry: how to replace what cAdvisor cannot export.

**Operator actions**
1. Reclaim disk to < 90 % (§10) — cAdvisor recreate needs the `DOCKER_ROOT_DIR` prefix.
2. Triage the parked `task_projector` row (re-drive or mark resolved) — authorization needed.
3. Schedule the maintenance window and run Appendix A once Stage B is authorized, naming each action.

**Implementation gaps (not done)**
* Container telemetry on snap Docker (cAdvisor).
* Per-table Postgres metrics.
* Docker daemon `log-opts` so uncapped containers stop growing.
* No heartbeat/dead-man alert (nothing detects Prometheus→Alertmanager silently breaking beyond `AlertmanagerDown`/`NotificationsFailing`).

**Runtime verification (after authorization):** Appendix A Steps 3–9.

**Authorization requested for Stage B must name:** recreate `alertmanager`; create the two silences; send one labelled test alert; recreate `prometheus`; recreate `otel-collector`; recreate `postgres-exporter`; expire the silences. Nothing is inferred from a valid URL, a passing preflight, this report, or the word "continue".

---

## Appendix A — Stage B runbook (NOT authorized; run only after explicit approval, one step at a time)

Mandatory order (prompt §15): disk → Alertmanager config → Alertmanager recreate → delivery → rule corrections → rule authorization → Prometheus → verify → collector → exporter → end-to-end. **Stop at the first failed step; do not run a later step to "see if it helps".**

```
cd /home/ubuntu/BlissWork/Bliss-Work
DC="sudo -n env IMAGE_TAG=$(cat .deploy/last-good) REGISTRY_PREFIX=task-board docker compose --env-file .env --env-file .env.prod -f docker-compose.prod.yml -p task-board-prod"
AMT="sudo -n docker run --rm --network host --entrypoint /bin/amtool prom/alertmanager:v0.27.0 --alertmanager.url=http://127.0.0.1:9093"
```
Never `down`, never an un-named `up -d`, never `--remove-orphans`. Do not print `$DC config` (it contains secrets); use `config -q`.

**Step 0 — snapshot (read-only).** `mkdir -p ~/p9-rollback`; `cp infra/observability/prometheus.yml ~/p9-rollback/prometheus.yml.host`; `$DC exec -T prometheus cat /etc/prometheus/prometheus.yml > ~/p9-rollback/prometheus.yml.running`; record `df -h /`, `curl -s 127.0.0.1:9091/api/v1/status/runtimeinfo`, and the `RestartCount` baseline (§2).

**Step 1 — Gate A (read-only).** `node scripts/preflight-alertmanager-webhook.mjs` must print **OK**; `node scripts/check-alertmanager-prod.mjs`; `df -h /` shows < 90 %; `$DC --dry-run up -d --no-deps --force-recreate alertmanager` lists only `alertmanager`. Any FAIL → stop.

**Step 2 — recreate Alertmanager and silence the two known-false alerts in one command (needs the mutation authorization).**
```
$DC up -d --no-deps --force-recreate alertmanager \
 && until curl -sf 127.0.0.1:9093/-/ready >/dev/null; do sleep 1; done \
 && $AMT silence add alertname=ContainerMemoryNearLimit --duration=2h --author="$USER" --comment="Phase 9: known-false rule (limit 0 -> +Inf); expire when corrected rules load" \
 && $AMT silence add alertname=KafkaConsumerLagHigh consumergroup=auth-routing-site-a --duration=2h --author="$USER" --comment="Phase 9: dormant routing consumer, benign by design; expire when corrected rules load"
```
Skip the two silence lines only if the owner chose to accept the false critical.

**Step 3 — verify the container.** `docker inspect` shows the mount `alertmanager.prod.yml` → `/etc/alertmanager/alertmanager.yml` and the secret bind; `curl 127.0.0.1:9093/-/ready` 200; `curl 127.0.0.1:9093/api/v2/status` shows receiver `oncall`; `$AMT silence query` shows exactly the two silences; Prometheus `/api/v1/alertmanagers` lists it active; `alertmanager_notifications_failed_total` does not increase.

**Step 4 — delivery test with the human watching (needs authorization).**
```
$AMT alert add alertname=Phase9DeliveryTest severity=warning job=manual --annotation=summary="Phase 9 delivery test - ignore" --end="$(date -u -d '+3 min' +%FT%TZ)"
```
Within ~30 s the human must report receipt of **Phase9DeliveryTest** and of the real **HostDiskFillingUp** (not silenced) — record who confirmed and when. Then: exactly one notification per group (dedupe); the test alert ends after 3 min and its *resolved* notice follows within ~5 min of the first — record it. A success counter or an HTTP 200 is **not** receipt. If delivery fails: stop, preserve `docker logs` and `/api/v2/status`, diagnose; do not proceed.

**Step 5 — rule decisions.** Decision on `authorization.yml` taken (A/B/C). If **A**: apply the Appendix-B patch to `prometheus.yml`, re-run `promtool check config`, and expect **73** rules.

**Step 6 — Prometheus (needs authorization).** `$DC --dry-run up -d --no-deps --force-recreate prometheus` → only `prometheus`; then `$DC up -d --no-deps --force-recreate prometheus`. Wait for `/-/ready`. Verify (§7). Expect the 56 to be gone and, over the next hour, `ConsumerDeadLettersPending` and (after 15 m) `ContainerTelemetryMissing`. Run `curl 127.0.0.1:9091/api/v1/rules` and **report the actual count**.

**Step 7 — expire the two silences** (only those IDs, from `$AMT silence query -q`): `$AMT silence expire <id> <id>`. Confirm no false alert is delivered afterwards.

**Step 8 — collector (needs authorization).** `$DC up -d --no-deps --force-recreate otel-collector`; verify §8.

**Step 9 — postgres-exporter (needs authorization).** `$DC up -d --no-deps --force-recreate postgres-exporter`; verify the target is up, `pg_scrape_collector_success{collector="stat_bgwriter"} == 1`, no `checkpoints_timed` in its log, `pg_stat_checkpointer_*` present, `PostgresConnectionsHigh` still evaluates. Do not touch PostgreSQL.

**Step 10 — end-to-end.** Confirm all 4 services healthy and `RestartCount` unchanged elsewhere; WebSocket monitoring: the 28 ws-gateway alerts are loaded and their metrics are scraped (`up{job="ws-gateway"} == 1`); the day-one set is exactly the three real alerts and each was delivered once; record the human's confirmation of recovery delivery. Update `DEPLOYMENT_AND_INFRASTRUCTURE.md` §5.1 with what was *observed*.

## Appendix B — prepared patch for option A (NOT applied)

`infra/observability/prometheus.yml`, replace

```yaml
rule_files:
  - /etc/prometheus/rules/*.yml
```
with
```yaml
rule_files:
  - /etc/prometheus/rules/eventpipeline.yml
  - /etc/prometheus/rules/gateway.yml
  - /etc/prometheus/rules/saturation.yml
  - /etc/prometheus/rules/security.yml
  # authorization.yml: held until the Owner-governance work deploys and its owner approves.
```
Effect: removes the glob trap (any future untracked rule file would otherwise load by accident). Cost: a new rule file must now be listed — which is the point.
