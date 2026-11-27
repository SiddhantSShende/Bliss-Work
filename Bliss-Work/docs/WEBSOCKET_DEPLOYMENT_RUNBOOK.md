# WebSocket reliability work — deployment runbook (Phases 1–4 + consolidated review)

**Status (2026-11-05): the code this runbook describes has been running in production since 2026-11-03** (commit `99244974`, normal deploy), but there is **no record that this runbook was followed** and **Prometheus has not been reloaded** (last load 2026-09-29), so the new alerts named in §10 do not exist in production yet. Observed state: `operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` §5.1. The sequence below remains the procedure for any further rollout; the original warning follows. Nothing in this paragraph was verified by following the runbook. Do the whole
sequence on staging first; staging evidence is what turns the "risks" in
the conditions in [`architecture/WEBSOCKET_ARCHITECTURE.md`](architecture/WEBSOCKET_ARCHITECTURE.md) §4 into facts. Commands that change state are marked **[WRITE]**.
Names such as `task-board-prod-kafka-1` come from the audit-time `docker ps`; re-read them.

Docker needs `sudo -n` on this host. Never print `docker compose config` or `.env.prod` (real secrets).

## 0. Order at a glance

1. Pre-flight checks (read-only) — consumer group, topics, images, health.
2. Create `ws.fanout.parked.v1` **[WRITE]**.
3. Decide the gateway consumer group and **preserve its offsets** (§2) — the one step that can lose events.
4. Deploy `messaging-svc` (migrations 0041–0043), one replica at a time.
5. Deploy `ws-gateway` with an explicit `WS_BROADCAST_GROUP_ID`.
6. Reload Prometheus and verify rules/targets.
7. Verify delivery, replay, renewal, lag.
8. Ship client builds (web with the deploy; desktop via its own release channel; mobile separately).

Not part of this rollout: routed mode, signing keys (§6), the F-07 group migration, deleting orphan groups.

## 1. Pre-flight (read-only)

```bash
# Which gateway group is actually live, and does it have committed offsets on all five topics?
docker exec <kafka> /opt/kafka/bin/kafka-consumer-groups.sh --bootstrap-server <KAFKA_BROKERS> --list | grep -E 'ws-gateway|delivery-svc'
docker exec <kafka> /opt/kafka/bin/kafka-consumer-groups.sh --bootstrap-server <KAFKA_BROKERS> --describe --group <candidate>
# Which id does the RUNNING container use? (print only this variable)
docker exec <ws-gateway-container> sh -c 'echo "${WS_BROADCAST_GROUP_ID:-<unset: hostname-derived>}"; hostname'
```

Record, in the change ticket: the group name, STATE (`Stable` = has live members), and for every
`topic/partition` its `CURRENT-OFFSET` and `LAG`. The five topics are `messaging.events.v1`,
`task.events.v1`, `notification.events.v1`, `integration.events.v1`, `auth.events`.
A group whose CURRENT-OFFSET shows `-` has **no committed offset** — starting under it begins at the log tip.

Also record: running image tags (`docker inspect --format '{{.Config.Image}}'`), `/readyz` of each service,
Prometheus `/api/v1/status/config` load time (audit F-08: the loaded config may be weeks old).

## 2. Consumer group — preserve offsets, never start a new group at the tip

Facts (verified in the tree): the gateway's group comes from `WS_BROADCAST_GROUP_ID`; if unset it is
`ws-gateway-<hostname>`. `docker-compose.prod.yml` defaults it to **`ws-gateway-prod`**, a group that
**does not exist yet** in production. A reader with no committed offset starts at `kafka.LastOffset`.
So a naive `make prod-deploy` of this tree starts a brand-new group at the tip and **permanently skips
every event published between the old gateway stopping and the new one's first fetch** (no live push,
no replay-outbox write; only REST resync heals lists). This is audit F-07 and this change set does not
alter that behaviour.

Choose one:

**A. Reuse the live group (preferred; no tooling).** In the deploy environment set
`WS_BROADCAST_GROUP_ID=<exact live group name from §1>`. The new container joins the same group and
resumes from its committed offsets; the old container must be stopped before or as the new one starts
(overlap only triggers a rebalance). The name stays valid across later recreates because it is now explicit.

**B. Move to `ws-gateway-prod` (F-07 migration; separate change).** Only with the gateway stopped (group
empty): export the live group's offsets, then
`kafka-consumer-groups.sh --bootstrap-server … --group ws-gateway-prod --reset-offsets --from-file <csv> --dry-run`,
inspect, then `--execute` **[WRITE]**, then `--describe` to confirm all 5 topics have offsets.

**Gate (do not proceed without it):** `--describe --group <value you will deploy>` shows a numeric
CURRENT-OFFSET for every partition of all five topics. If any shows `-`, stop.

Never delete the old/orphan groups as part of this rollout, never `--reset-offsets` the live group to
`--to-latest`, and keep the group name identical for rollbacks (§9).

## 3. Create the parked topic before any version that needs it **[WRITE]**

The new gateway (and delivery-svc) **refuse to start** if parking is enabled and the broker says the topic
does not exist — deliberately, so a missing topic fails the deploy, not an incident days later.

```bash
KAFKA_BROKERS=<…> infra/kafka/create-topics.sh        # NOTE (2026-11-26): the script calls /opt/kafka/bin/kafka-topics.sh, which exists inside the Kafka image (the compose `kafka-init` service), not on this host — run it in that container, not directly on the host. Idempotent (--if-not-exists); creates ws.fanout.parked.v1
docker exec <kafka> /opt/kafka/bin/kafka-topics.sh --bootstrap-server <KAFKA_BROKERS> --describe --topic ws.fanout.parked.v1
```
Expect 3 partitions, the cluster's replication factor, `retention.ms=604800000`. `kafka-init` is a one-shot
compose service; do not assume it re-ran — check with `--describe`. To run without parking, set
`WS_FANOUT_PARK_TOPIC=` (empty): it logs a WARN, exports `ws_fanout_parking_enabled 0` and raises
`WSGatewayParkingDisabled` — a temporary measure only.

## 4. Migrations and messaging-svc

Migrations `0041_consumer_dead_letters`, `0042_outbox_wakeup_and_backoff`, `0043_outbox_row_rejections` are
additive (new table; trigger + columns; one `NOT NULL DEFAULT 0` column — metadata-only). The runner applies
them at service start under an advisory lock in one transaction, keyed on file name (so the repo's three
pre-existing duplicated number prefixes are harmless).

* **Rehearse on a staging copy first**, especially 0042: it takes `ACCESS EXCLUSIVE` on `outbox` with
  `lock_timeout = 3s`. A long Kafka-write claim held by an *old* replica can make the new replica's migration
  time out and **crash-loop until the claim clears**. Deploy off-peak.
* Roll `messaging-svc` **one replica at a time** (`messaging-svc-1`, then `-2`). Old binary + new schema is safe
  (it ignores the trigger/columns); new binary + old schema cannot start (migration failure exits before the poller).
* Verify per replica: `/readyz`; `messaging_outbox_listener_up == 1`; `messaging_outbox_unpublished` falling to ~0;
  `messaging_outbox_deferred == 0`.
* `OUTBOX_LISTEN=false` or a transaction-mode pooler disables the listener (polling still works, with the tick latency).

## 5. ws-gateway rollout

Single instance (compose): restarting disconnects everyone; clients back off and reconnect with REST resync.
Prefer a quiet window.

1. Ensure §2 gate and §3 topic are satisfied and `WS_BROADCAST_GROUP_ID` is set explicitly.
2. Optional env (safe defaults): `WS_PRESENCE_BATCH_MS=200`, `WS_PRESENCE_SNAPSHOT_TTL_MS=300`,
   `WS_TOKEN_RENEW_LEAD_SECONDS=60`, `WS_FANOUT_PARK_AFTER_S=900`. Leave `WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH` unset.
3. Deploy; watch the startup log for: `replay-outbox parking enabled`, the consumer-group line, no `origin` spam.
4. Web assets deploy with the usual web release (client changes are backward compatible both ways: old client +
   new gateway ignores `replay.failed`; new client + old gateway ignores `caps`).
5. Desktop: the Origin fix needs a rebuilt app (packaging/Store review). Already-installed builds keep failing the
   empty-Origin check until updated (they cannot self-update if they are 0.1.0).

## 6. Signing keys — only if routed or multi-gateway mode is enabled

Not needed for the single-gateway broadcast deployment (prod has no `/internal/push` callers). Before
enabling routed mode: generate Ed25519 keypairs per `KEY-ROTATION.md` §5 (*Generating the push signing keys*); the **private** seeds go
only to the process that signs (never the shared `.env.prod`, which every service reads) and the public keys to the
gateways; the same variable name needs a *different* value on `delivery-svc` and on each gateway, and
`docker-compose.prod.yml` has no per-service scaffold for that — add it first. Rotation: `docs/KEY-ROTATION.md`
(one key per role; peer-role pushes are lost during a roll).

## 7. Prometheus (do not reload production from this runbook's authors' laptops — follow the deploy process)

```bash
docker run --rm -v $PWD/infra/observability/prometheus/rules:/rules:ro --entrypoint promtool prom/prometheus:v3.1.0 check rules /rules/*.yml
docker run --rm -v $PWD/infra/observability:/o:ro --entrypoint promtool prom/prometheus:v3.1.0 check config /o/prometheus.yml
```
Then apply the config (**[WRITE]**: `POST /-/reload` if lifecycle API is enabled, otherwise recreate the container;
the file is a single-file bind mount, so an editor that replaces the inode needs a recreate — audit F-08/Caddyfile
precedent). Verify afterwards, not before:

* `GET /api/v1/status/config` — load timestamp is now, contains job `delivery-svc` (no targets while routed is off).
* `GET /api/v1/rules` — contains `WSGatewayReplayFailing`, `WSGatewayRecipientsParked`, `WSGatewayParkFailing`,
  `WSGatewayParkingDisabled`, `WSGatewayConsumerPaused`, `WSRoutedConsumerStuck`, `WSRoutedLivePushAbandoned`,
  `OutboxOldestEventStale*`, `OutboxRowsRejectedByBroker`, `OutboxListenerDown`, `ConsumerStuckOnOneEvent`,
  `ConsumerDeadLettersPending`, `ConsumerQuarantineSpike`.
* `GET /api/v1/targets` — `ws-gateway` and both `messaging-svc` replicas `up`.
* Instant queries return a value (not empty): `ws_fanout_parking_enabled` (=1), `ws_fanout_consumer_paused` (=0),
  `ws_replay_outcomes_total`, `ws_token_renew_lead_seconds` (=60), `messaging_outbox_listener_up` (=1).
* Routed alerts (`WSRouted*`) are expected to stay silent while routed mode is off; they cannot fire without a
  `delivery-svc` target. There is no `absent()` guard anywhere — a missing scrape is only caught by the generic `up` alerts.

## 8. Post-deploy verification (staging first)

| Check | How | Expect |
| --- | --- | --- |
| Group continuity | `kafka-consumer-groups --describe --group <group>` | same group, LAG → 0, no partition `-` |
| No gap | produce a canary event before and after the roll; client receives both (live or replay) | both seen |
| Live delivery | send a message between two users | push < 1 s; `ws_fanout_delivery_latency_seconds` p95 |
| Durability | `ws_fanout_persist_backlog` | 0; `ws_fanout_outbox_writes_total{result="error"}` flat |
| Replay | reconnect a client with a cursor | `ws_replay_outcomes_total{outcome="ok"}` rises; `unavailable` ~0 |
| Renewal | leave a client connected > 5 min | `ws_token_renewals_total{result="success"}` rises, `ws_token_expiry_closes_total` flat, no presence flap |
| Parking | `ws_fanout_parked_recipients_total` | 0 (any increase is an operator task, §10) |
| Outbox | `messaging_outbox_oldest_pending_age_seconds`, `_deferred`, `_listener_up` | ≈0, 0, 1 |
| Consumers | `messaging_consumer_head_event_age_seconds`, `messaging_consumer_dead_letters` | ≈0, 0 |
| Desktop (packaged build) | connect | no `ws origin rejected origin=""` for that build |
| Mobile | check gateway logs for `ws origin rejected origin=…` from mobile | none (else extend the allowlist/headers — unverified) |
| Shutdown | restart the gateway | users not shown online afterwards; consumer log shows clean stop |

**Not covered by the in-process end-to-end test (`lifecycle_e2e_test.go` — the staging checklist it points to):** (1) the business-database transaction → outbox row → poller → Kafka stage in messaging-svc (covered by that service's own tests, not re-run); (2) a multi-broker cluster, real network partitions, and broker restarts during a park; (3) Redis Cluster slot failure (the cluster path is classified by error type only); (4) real web, Electron and mobile clients against the new gateway, and a rolling deploy; (5) a soak of the retrier at the 5 000-outstanding bound with real latency. Carried from the former `WEBSOCKET_PHASE4_REMEDIATION.md` §7.

## 9. Rollback

* **ws-gateway:** redeploy the previous image with **the same `WS_BROADCAST_GROUP_ID`**. Do not delete the group,
  do not reset offsets. Unknown new env vars are ignored by the old image. Events published during the swap are
  re-read from the committed offset. Parked records stay in `ws.fanout.parked.v1`; the old image has no redrive
  tool, so keep the new image available to run `outbox-redrive` from (`docker run --rm --entrypoint outbox-redrive …`).
* **messaging-svc:** redeploy the previous binary; 0041–0043 stay applied and are ignored by it (the trigger only
  `NOTIFY`s; extra columns are unused). Do not drop objects. The previous binary's backoff/quarantine behaviour
  returns, so re-check audit F-06/F-17 exposure while rolled back.
* **Clients:** a rolled-back gateway ignores `caps`; clients fall back to their replay timer (35 s).
* **Prometheus:** restore the previous rules/config and reload; the new alerts simply stop existing.
* Schema is never rolled back by this procedure.

## 10. Recovery procedures

> **Alerts named below are not all loaded in production** (checked 2026-11-05, Phase 8): Prometheus last loaded its rules on 2026-09-29 and holds 8 of the 28 `WSGateway*`/`WSRouted*` alerts — the cross-node, capacity and TURN ones. The parking, backlog, dead-letter, consumer-paused and routed alerts below do not exist in production until an authorized reload. All 28 reference metrics that exist in the gateway code and are scraped from `ws-gateway:8080`; the coverage table is in `PHASE_8_PRODUCTION_ALERTING_REMEDIATION_REPORT.md` §6.

**Parked replay-outbox writes** (`WSGatewayRecipientsParked`): find the cause in the gateway log
(`replay-outbox write parked …` has eventId, reason, offset — never payloads). `reason=rejected` → inspect the
key (`redis-cli TYPE outbox:user:<id>`; a non-`zset` is the usual cause) and fix it; `reason=timeout` → the shard/
Redis fault. Then `docker exec <ws-gateway> outbox-redrive` (dry run: prints `would_write`), then
`outbox-redrive -apply` **[WRITE]**; re-run until `failed=0`. Idempotent; reads the topic without a consumer group;
skips records older than the 24 h outbox TTL. A redrive restores replay for recipients who have not reconnected past
the event's score; others are covered by the reconnect REST resync. The alert stays up 24 h by design.

**Parking itself failing** (`WSGatewayParkFailing`): the offset is held. Check the topic exists and Kafka is reachable;
nothing is lost.

**Consumer paused** (`WSGatewayConsumerPaused`): 5,000 records uncommittable. Look at
`ws_fanout_persist_oldest_age_seconds`, `ws_fanout_retries_total`, Redis health (`WSGatewayRedisSlow`,
`RedisMemoryCritical` — noeviction OOM is the classic). Restore Redis; the backlog drains by itself.

**Redis outage:** live delivery continues; nothing is committed or parked; after recovery everything is written.
A gateway restart during the outage re-reads from the committed offset (duplicates reach sockets; clients dedupe).

**messaging dead letters** (`ConsumerDeadLettersPending`): `docker exec <messaging-svc> /app/redrive-dead-letters`
(dry run), fix the cause, then with `-apply`. Only the task projector parks; `-limit` is oldest-first.

**Task events stuck because assignees have no email** (the case behind the first `ConsumerDeadLettersPending`; carried from the former `WEBSOCKET_PHASE1_REMEDIATION.md` §6.3, *as of 2026-10-23: 21 of 52 projected users had none — re-count before relying on that*). On first boot the new messaging-svc retries each stuck event ≈ 90 s and **parks** it, then moves on; the inbox rows already exist. Repair the cause, then replay: (1) per org, from inside the compose network (`/internal` is 404 at the edge), `curl -fsS -X POST -H "X-Internal-Token: $AUTH_INTERNAL_TOKEN" http://auth-svc:8001/internal/users/reproject/<orgId>` **[WRITE]**; (2) `docker exec task-board-prod-messaging-svc-1 /app/redrive-dead-letters` (dry run, prints coordinates only); (3) the same with `-apply` **[WRITE]**. Rows that still fail stay parked (exit status 1). If auth-svc has no address for a user, no mail-history record can be built for them: close those rows deliberately with `UPDATE consumer_dead_letters SET resolved_at = now(), resolution = 'no_address' WHERE consumer='task_…' AND …` (take the exact consumer name and predicate from the parked rows). Until `reproject` runs, each new assignment to such a user costs ≈ 90 s of delay for that partition and one dead-letter row. Migration `0040_outbox_retry_recovery.sql` (un-quarantines non-oversized dead-lettered `outbox` rows; idempotent) was **not applied in prod** when written (ledger ended at 0039; prod had 0 such rows, so a no-op) — pre-flight with `SELECT filename FROM schema_migrations ORDER BY 1 DESC LIMIT 3;`.

**Legacy clients** (no `caps`) get no explicit signal on a failed Redis replay read; only updated clients benefit from `replay.failed`. `timeout` parking needs evidence that Redis serves other writes, so on a quiet deployment with a single-recipient event and a dead shard it keeps retrying (the safe direction); refused writes park regardless.

**Outbox rows rejected by the broker** (`OutboxRowsRejectedByBroker`): create the missing topic / fix the policy;
deferred rows retry with backoff and no longer block other rows.

## 11. Before routed mode may be enabled (not enabled by this rollout)

1. Per-service secret wiring for the push signing seed and per-replica `WS_ADVERTISE_ADDR` (compose has neither).
2. `delivery-svc` runs under group `delivery-svc`, which does not exist: its first start is at the tip — seed offsets
   or accept the gap. Never flip a gateway to `routed` with no `delivery-svc` running (then nobody writes the outbox).
3. Accept the **serial consumer**: one slow record stalls the partition set (`ws_route_stuck_seconds`); throughput
   during degradation is bounded; no commit watermark. Soak-test at production event rates first.
4. Add the `delivery-svc` target to monitoring and confirm `WSRouted*` alerts can fire (inject a failure in staging).
5. Switch the `ws-gateway` scrape job to DNS discovery for multi-gateway fleets (static single target interleaves counters).
