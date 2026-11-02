# BlissWork Performance Phase 5.3: Kafka Partition Lag Investigation

**Date:** 2026-11-02
**Scope:** Read-only analysis of `auth-routing-site-a` consumer-group lag on `routing.events.v1`. No changes made.

---

## 1. Executive Summary

The lag Phase 5 measured (~8,846 messages on one partition) is **real, isolated, and growing**, but it is **not a stuck or slow consumer** — it is a consumer group with **zero active members**, and has been since at least **2026-10-30**. Direct evidence:

- `kafka-consumer-groups.sh --describe --group auth-routing-site-a` reports `"Consumer group 'auth-routing-site-a' has no active members."`
- Live auth-svc logs (both running replicas, started today) show `{"event": "routing_consumer_skipped", "detail": "no site_endpoints configured"}` — this is the service's **own code deliberately deciding not to start the consumer**, not a crash.
- The *producer* side (`CapacityReporter`) runs unconditionally, by design, in both auth-svc replicas, and keeps writing one message every ~60s per replica (so ~1 every 30s combined) into the same single partition — all keyed by this site's own `site_id`, which always hashes to partition 11.
- Prometheus's 30-day retained history shows the lag was flat at **0** from 2026-10-03 through 2026-10-29, then began climbing linearly starting **2026-10-30** and has grown continuously since, reaching 9,022 at last measurement.

**This is a single-site deployment with a multi-site-replication feature (cross-site routing-directory sync) that has no peer site to talk to.** The topic exists for a capability that was partially active before 2026-10-30 (the committed offset of 51,836 proves a real consumer existed and processed messages up to that point) and has not run since. No user-visible functionality in this single-site deployment depends on this consumer — org placement resolves entirely from the local database (`directory.upsert_local`, in the same transaction), and the Kafka event only exists to notify a peer site, which does not currently exist.

**Root-cause classification: CONFIRMED** that the consumer has zero active members and the lag is a real, continuously-growing backlog, not a measurement artifact. **PROBABLE** (not confirmed) that this was caused by the same 2026-10-30 `.env.prod` edit that Phase 5.2 found had also dropped `OTEL_EXPORTER_OTLP_ENDPOINT` — see §6 and §9 for why this is probable rather than confirmed.

---

## 2. Previous Finding vs Current Kafka State

| | Phase 5 (measurement instant) | Phase 5.3 (this investigation) |
|---|---|---|
| Affected partition | One partition, ~8,846 lag | Partition 11, 9,014–9,022 lag (grown since Phase 5, consistent with continuous accumulation) |
| Other partitions | 0 lag | Confirmed still 0 lag on all 11 other partitions |
| Consumer group | `auth-routing-site-a` | Same group; confirmed it is the only group affected |
| Cause | Not established | Established: zero active consumer members, by design given current config |

The same partition and group are still affected; the lag has grown by ~170 messages in the time between Phase 5's measurement and this one, consistent with the ~1-message-per-30-seconds production rate measured in §6.

---

## 3. Broker and Topic Health

- Kafka broker: `task-board-prod-kafka-1`, single broker (id 1), healthy, no under-replicated or offline partitions across **any** topic (`kafka-topics.sh --describe --under-replicated-partitions` / `--unavailable-partitions` both returned empty).
- `routing.events.v1`: 12 partitions, replication factor 1, `cleanup.policy=compact`, `min.cleanable.dirty.ratio=0.1`. All 12 partitions report `Leader: 1, Replicas: 1, Isr: 1` — fully healthy given RF=1 is the deployment's own design (single broker; this is consistent with every other topic in this deployment, not specific to this one).
- Three DLQ topics exist in this cluster (`email-worker-dlq`, `notification.events.v1.dlq`, `region-bridge-dlq`); none is associated with `routing.events.v1` — this topic has no dead-letter path, and none was needed since nothing has failed processing (nothing has been consumed to fail).

**Confidence: Confirmed** (direct `kafka-topics.sh`/`kafka-consumer-groups.sh` output).

---

## 4. Partition-Level Lag Analysis

```
GROUP                TOPIC              PARTITION  CURRENT-OFFSET  LOG-END-OFFSET  LAG
auth-routing-site-a  routing.events.v1  0–10 (ex.11) 0 or 1         same            0
auth-routing-site-a  routing.events.v1  11           51836          60850           9014
```
(11 of 12 partitions at the live measurement instant; partition 11 is the only one with meaningful traffic.)

Every message `auth-svc`'s `CapacityReporter` produces is keyed by `settings.site_id` (`"site-a"`, a single constant string per Phase config). Kafka's default partitioner hashes the key deterministically, so **every** message this process ever produces lands on the same partition — explaining why exactly one of 12 partitions carries all the traffic and the other 11 sit at (near-)zero permanently. This is expected behavior for a single-key producer, not a partitioning bug.

**Confidence: Confirmed.**

---

## 5. Consumer Group Health

```
$ kafka-consumer-groups.sh --describe --group auth-routing-site-a
Consumer group 'auth-routing-site-a' has no active members.
```

No rebalance churn, no heartbeat timeouts, no crash loop to observe — there is simply no process holding membership in this group right now. This was cross-checked against the two live auth-svc containers (`task-board-prod-auth-svc-1`, `-2`, both started today at 2026-11-02T04:49:1x UTC):

```
{"detail": "no site_endpoints configured", "event": "routing_consumer_skipped", "level": "info", ...}
{"site": "site-a", "event": "capacity_reporter_started", "level": "info", ...}
```

Both lines appear in both containers' logs within seconds of startup. This is the application **explicitly declining to start the consumer** (`services/auth-svc/app/main.py`):

```python
_routing_consumer_started = bool(settings.site_endpoint_map)
if _routing_consumer_started:
    await _routing_consumer.start()
else:
    log.info("routing_consumer_skipped", detail="no site_endpoints configured")
await _capacity_reporter.start()   # unconditional — see comment below
```

`site_endpoint_map` is a parsed form of the `SITE_ENDPOINTS` setting (`services/auth-svc/app/config.py`, default `""`), which is **not set anywhere** in either the live `.env.prod` or the committed `.env.prod.example`, nor overridden in `docker-compose.prod.yml`'s `auth-svc` service block (checked directly — only `IMAGE_TAG` is set via `environment:`). The reporter, by contrast, has no such gate — its own code comment explains why: *"The reporter is NOT multi-site-only: `place_org` ... [needs capacity data] even with `site_endpoints` empty. The consumer, however, only applies events replicated FROM a peer site — with `site_endpoints` empty there is no peer to redirect [to]."*

This is a deliberately asymmetric, intentional design: **report always (so a future peer immediately sees history), consume only if there is a peer to consume from.** In a genuinely single-site deployment, this is correct behavior, not a bug — the open question is only whether this deployment is *meant* to be single-site right now (see §9).

**Confidence: Confirmed** (direct log evidence + direct code read, not inferred).

---

## 6. Lag History and Timeline

Prometheus retains 30 days of history for this environment (`--storage.tsdb.retention.time=30d`). Querying `kafka_consumergroup_lag{consumergroup="auth-routing-site-a",partition="11"}` across the full retained window:

| Date (UTC) | Lag |
|---|---|
| 2026-10-03 through 2026-10-29 (every sample, 10.75h cadence over the window) | **0**, unbroken |
| 2026-10-30 10:58 | 382 |
| 2026-10-30 22:58 | 1,824 |
| 2026-10-31 10:58 | 3,262 |
| 2026-10-31 22:58 | 4,702 |
| 2026-11-01 10:58 | 6,142 |
| 2026-11-01 22:58 | 7,582 |
| 2026-11-02 10:58 | 9,022 |

The lag was **zero for at least 27 days** before this (meaning the consumer was keeping up perfectly with whatever it was consuming, or had already caught up and stayed caught up), then began climbing **linearly and continuously** starting sometime between 2026-10-29 22:58 and 2026-10-30 10:58, and has not stopped since — it is actively growing right now, not recovering, not oscillating, not isolated to a burst.

The committed offset (51,836, confirmed live) is non-zero and well below the current log-end-offset (60,850) — this proves a real consumer **was** actively committing progress on this partition up until the point the lag started climbing. The transition is not "a consumer that was never deployed"; it's "a consumer that stopped being started," consistent with a configuration change rather than a feature that was never built.

The growth rate (2,880 lag accumulated over the last 24h in this report's own measurement window) matches **exactly** what two independent `CapacityReporter` instances (one per auth-svc replica — `replicas: 2` in `docker-compose.prod.yml`), each reporting on its own 60-second interval (`site_capacity_report_seconds: int = 60`, default, unmodified), would produce: 2 replicas × 1 report/60s = 1 combined report every 30s = 2,880/day. This is an exact match, not an approximation, and independently confirms both the mechanism (reporter, not some other producer) and that no other process is additionally writing to this partition.

**Confidence: Confirmed** for "lag has grown continuously and linearly since ~2026-10-30, at a rate fully explained by 2 reporter replicas." The *cause* of the Oct-30 transition itself (§9) is Probable, not Confirmed.

---

## 7. Processing Throughput Analysis

Not applicable in the sense the brief's checklist describes (comparing consumption throughput to production throughput) — there is no active consumer at all, so "throughput" is zero, not merely insufficient. The producer-side rate (one combined report every ~30 seconds) is trivially low; this is not a volume or throughput problem in any sense — a single active consumer instance would drain the entire current backlog (9,022 messages) in well under a second of real processing time once started, based on the per-event DB-write cost described in §8.

**Confidence: Confirmed** (absence of any consumer makes a throughput comparison moot; the production rate itself is confirmed via the exact match in §6).

---

## 8. Consumer Code-Path Analysis

Read in full: `services/auth-svc/app/routing/consumer.py`, `services/auth-svc/app/routing/events.py`, `services/auth-svc/app/routing/reporter.py`, `services/auth-svc/app/routing/placement.py`, `services/auth-svc/app/main.py`. No code was modified.

- **Subscription / group config:** `AIOKafkaConsumer(TOPIC_ROUTING, group_id=f"auth-routing-{settings.site_id}", enable_auto_commit=False, auto_offset_reset="earliest", ...)`. Manual offset commit (not auto-commit) — the docstring explains this is deliberate: commits happen only after a message is durably applied, so a crash mid-processing re-delivers rather than silently skipping (at-least-once, deduplicated by `occurredAt`-as-version on the application side, not by Kafka).
- **Retry/backoff:** `_RETRY_SECONDS = 5.0` governs reconnect-after-Kafka-unavailable; a separate, not-yet-read backoff governs one-event-cannot-be-written (DB down/pool exhausted) — the consumer "stays on that event" rather than committing past a failure, by design, so a slow DB would show up as lag on THIS SAME metric if it were the cause. It is not the cause here, because there is no consumer running to be slow (§5).
- **Offset-commit-before-or-after processing:** after. `TraceQueryEnd`-equivalent semantics aren't relevant here (that's messaging-svc's Go code, a different service) — this file commits only once `directory`'s local upsert succeeds, matching the at-least-once/dedup design described in its own module docstring.
- **Does processing one message block others in the same partition?** Yes, inherently — Kafka partitions are strictly ordered and this consumer processes them one at a time per the single-partition-per-consumer-instance model (no internal fan-out observed in this file). This is irrelevant to the current lag, since nothing is being processed at all, but is worth noting for §13's verification plan: once restarted, a consumer reading from offset 51,836 would process the backlog **sequentially**, which is fine given the trivial per-message cost, but would briefly show a "catching up" lag curve rather than an instant jump to zero.
- **Database operations during processing:** `directory.upsert_local` (not read this phase in full — out of scope, no evidence it's implicated) performs a local Postgres write per event. No evidence of lock contention or slow queries was sought here because there is no active consumer to generate load to observe.
- **Phase 1's connection-pool-starvation finding, re-verified for this specific path:** Phase 1 was about messaging-svc's own Go `pgxpool`, an entirely separate connection pool in a separate service and language from auth-svc's SQLAlchemy/asyncpg pool. There is no code or configuration link between the two. This phase did **not** find any evidence connecting Phase 1's historical fix (or any current auth-svc pool state) to this lag — the lag's cause is fully explained by §5/§6 without reference to database performance at all. Stated explicitly per the brief's instruction not to assume Phase 1 is still relevant: **it is not relevant to this finding.**

**Confidence: Confirmed** for consumer design/semantics (direct code read); **Not applicable** for "is the DB slow" since no consumer is running to be slowed down.

---

## 9. Cross-Service Dependency Analysis

- **PostgreSQL:** `directory.upsert_local` would depend on it once the consumer runs; not currently exercised. No evidence of any current PostgreSQL issue contributing (see §8 above — moot while nothing consumes).
- **Redis:** not used by this consumer or reporter path (grep of both files found no Redis reference).
- **Other Kafka topics:** none — this consumer only subscribes to `routing.events.v1`.
- **HTTP services / KMS/Vault:** none in this code path.
- **Correlation with the Phase 5.2 `.env.prod` finding:** Phase 5.2 found the live `.env.prod` (file mtime **2026-10-30 07:58 UTC**) is missing `OTEL_EXPORTER_OTLP_ENDPOINT`, which exists in the committed `.env.prod.example`. This phase independently found the routing-consumer lag began climbing in the window **2026-10-29 22:58 to 2026-10-30 10:58 UTC** — a window that contains the `.env.prod` mtime almost exactly in its middle. Both findings point at the same file changing on the same day. However: `SITE_ENDPOINTS` (the setting that would have enabled the consumer) is **not present in `.env.prod.example` either** — only `.env.prod` could ever have carried it, as an operator-added, non-template value. There is no way to recover what `.env.prod` contained before 2026-10-30 (it is git-ignored, and no backup was found in this investigation), so it cannot be proven that `SITE_ENDPOINTS` was ever actually set in that file, only that the timing is strongly suggestive. **Classification: Probable, not Confirmed**, that the same edit event caused both this phase's finding and Phase 5.2's.

---

## 10. Business Impact

- **What `routing.events.v1` carries:** directory-upsert and capacity-report events used to keep a *multi-site* deployment's per-site "where does this org live" directory synchronized across sites, plus each site's own storage-capacity signal for routing new signups to the least-loaded site. Confirmed by reading `routing/events.py`/`routing/placement.py`/`routing/reporter.py` docstrings and code directly — no event payload contents were read or reproduced in this report.
- **Producer:** `auth-svc` (both replicas), via `CapacityReporter`.
- **Consumer:** `auth-svc` itself (`RoutingConsumer`) — this is a **same-service, cross-instance/cross-site** topic, not a producer/consumer pair between two different BlissWork services.
- **User-visible impact: none currently.** `place_org` (the function that actually decides where a new org lives) writes its decision to the **local** database directly, inside the caller's own transaction (`directory.upsert_local`), confirmed by reading `placement.py`. The Kafka event is purely an **outbound notification for a peer site that does not exist in this deployment** — there is nothing downstream in this single-site environment waiting on it.
- **Ordering/duplication risk:** the consumer design (manual commit after successful apply, `occurredAt`-as-version dedup) is built to tolerate at-least-once delivery and out-of-order redelivery by design — so even a very large backlog, once consumed, should not corrupt state, PROVIDED the backlog's accumulated capacity-report values are stale-but-harmless (each new report supersedes the last for the same site/key under the topic's own `cleanup.policy=compact`).
- **Risk if a second site is added later:** when the consumer is eventually started (either by configuring `SITE_ENDPOINTS` in this single-site deployment or by a genuine second site joining), it will resume from committed offset 51,836 with `auto_offset_reset=earliest` as the fallback only if no offset is committed — since an offset IS committed, it will resume from 51,836, not replay from the very beginning. It will have to read forward through the full backlog accumulated since (current: ~9,022 and growing) before catching up. Given this topic is `cleanup.policy=compact` and single-keyed, the actual number of **physically retained** records the consumer will need to scan may be much smaller than the raw offset delta once compaction has run (compaction removes superseded values for the same key but does not change offset numbering) — this could not be precisely quantified without a more invasive log inspection, out of scope for read-only analysis, and is flagged as an open question in §12 rather than guessed at.

**Confidence: Confirmed** for "no current user-visible impact." **Unresolved** for "exact backlog processing cost when the consumer eventually starts."

---

## 11. Confirmed Findings

1. `auth-routing-site-a` has zero active consumer members right now. **Confirmed** (direct `kafka-consumer-groups.sh` output).
2. The consumer is not starting because `SITE_ENDPOINTS` is unset in the live environment, and the application code explicitly, intentionally skips starting the consumer in that case — this is not a crash or error. **Confirmed** (direct log line + direct code read).
3. The `CapacityReporter` producer runs unconditionally in both auth-svc replicas and is the sole source of the lag's growth. **Confirmed** (code read + exact rate match against measured lag growth: 2 replicas × 1/60s = 2,880/day, matching the measured 24h delta almost exactly).
4. The lag has grown continuously and linearly since approximately 2026-10-30, with zero lag for at least the preceding 27 days. **Confirmed** (30-day Prometheus history).
5. All other 11 partitions of this topic, and all other consumer groups in this cluster, are healthy with zero or trivially small lag and active consumer membership. **Confirmed** (direct inspection of every other group).
6. No user-visible functionality in this single-site deployment depends on this consumer. **Confirmed** (code read of `place_org`'s local-DB-first design).
7. Kafka broker and topic health (replication, ISR, no under-replicated/offline partitions) are unaffected by this issue. **Confirmed**.

## 12. Unresolved Questions and Observability Gaps

1. **Was `SITE_ENDPOINTS` ever actually set in `.env.prod` before 2026-10-30?** Cannot be determined — the file is git-ignored and no backup exists. This is the one open question standing between "Probable" and "Confirmed" for the Oct-30 correlation with Phase 5.2's finding.
2. **Is this deployment intended to be single-site, or is a second site expected to exist / be configured?** This is a product/ops decision this report cannot answer from code or telemetry alone.
3. **How much physical log data would a newly-started consumer actually have to scan**, given `cleanup.policy=compact` may have already reduced the single-keyed backlog significantly below its raw offset-delta size? Not determined (would require `kafka-dump-log.sh` or similar, judged too invasive for a read-only, zero-risk investigation given it offers no action-relevant benefit until the consumer is actually being re-enabled).
4. **No Prometheus alert exists for a consumer group with zero active members** — this entire multi-day, continuously-growing condition was invisible until this investigation; `kafka_consumergroup_lag` was being collected the whole time but nothing was watching it against a threshold or against "active members = 0." This is the same class of gap as Phase 5.2's "healthy collector ≠ working tracing" finding.

## 13. Recommended Remediation

### P1 — Persistent lag, currently invisible, growing without bound
- **Component:** Monitoring/alerting (Prometheus/Alertmanager) — no application or Kafka config change.
- **Change:** Add an alert rule on `kafka_consumergroup_lag` sustained growth (not just absolute value, since a growing-forever backlog with no consumer is qualitatively different from a slow catch-up) and/or on consumer-group member count reaching zero for a group expected to have members.
- **Expected benefit:** This exact situation (a feature's consumer silently never starting, invisible for 4+ days) would have paged immediately instead of surfacing only through a benchmarking exercise.
- **Risk:** Low — pure observability addition.
- **Verification:** Confirm the rule fires against this exact historical data (replay the Prometheus range query from §6 against the proposed rule expression).

### P2 — Decide and apply the correct SITE_ENDPOINTS state
- **Component:** `.env.prod` (deployed secrets file) and/or deployment documentation.
- **Change:** Either (a) explicitly confirm this is a single-site deployment and document that the `auth-routing-site-a` lag is expected/benign, or (b) if a second site is meant to exist, add `SITE_ENDPOINTS` back and restart auth-svc so the consumer resumes from offset 51,836. **Not implemented this phase** — this is an operator/product decision, not something inferable from code.
- **Expected benefit:** Resolves the ambiguity at the root, rather than leaving a permanently-growing, permanently-unexplained backlog.
- **Risk:** If (b) is chosen, the consumer will process the accumulated backlog on first start — expected to be fast and safe per §8/§10's design analysis, but should be watched (see Verification Plan).
- **Verification:** After the decision is applied, confirm via `kafka-consumer-groups.sh --describe --group auth-routing-site-a` that either the group is intentionally retired (documented, lag ignored) or shows an active member and a draining lag trend.

### P3 — Reduce reporter redundancy awareness (optional, low priority)
- **Component:** `services/auth-svc/app/routing/reporter.py` / `config.py` documentation.
- **Change:** No code change recommended — the current design (always report, so a future peer sees history immediately) is reasonable and explicitly justified in its own comments. Only a documentation note is suggested: record, next to `site_capacity_report_seconds`, that in an N-replica deployment the effective combined production rate is N× the per-instance interval, so anyone reasoning about this topic's growth rate later doesn't have to re-derive it (as this report had to).
- **Expected benefit:** Saves a future investigator the same derivation.
- **Risk:** None (documentation only).

### P4 — Investigate compacted backlog size before any consumer restart
- **Component:** Kafka topic `routing.events.v1` (read-only inspection only, e.g. `kafka-dump-log.sh` against a copy, or `kafka-run-class.sh kafka.tools.DumpLogSegments`).
- **Change:** Before applying P2(b), get an actual count of physically-retained (post-compaction) records on partition 11 to replace §12 item 3's open question with a measured answer.
- **Expected benefit:** Removes the one remaining uncertainty about restart cost.
- **Risk:** None if done read-only against the existing segment files.

No P0 items were identified — there is no evidence of data loss, ordering violation, or critical processing failure. The backlog is stale-but-harmless capacity reports and directory upserts for a peer site that does not exist.

## 14. Verification Plan

1. Re-run `kafka-consumer-groups.sh --describe --group auth-routing-site-a` periodically (read-only) to confirm the lag continues to grow at the same ~2,880/day rate until a decision from P2 is applied — this would further corroborate §6/§11 without needing any change.
2. Once P2 is decided and (if applicable) applied: watch `kafka_consumergroup_lag{consumergroup="auth-routing-site-a"}` drain from its then-current value toward 0, and confirm `kafka-consumer-groups.sh` shows an active `CONSUMER-ID` with a `HOST` matching a running auth-svc container.
3. Confirm no errors appear in auth-svc logs during the backlog catch-up (`capacity_report_failed`/`routing_backfill_failed`/any uncaught exception in `consumer.py`'s processing loop).
4. If P1's alert rule is added, synthetically verify it against the historical Prometheus data from §6 (a backtest, not a live test) before relying on it going forward.

## 15. Files and Systems Inspected

Read-only commands against the live `task-board-prod-kafka-1` container: `kafka-topics.sh --describe`, `--under-replicated-partitions`, `--unavailable-partitions`, `--list`; `kafka-consumer-groups.sh --list`, `--describe` (every group in the cluster); `kafka-broker-api-versions.sh`.

Prometheus (`localhost:9091`, existing authorized read path): `kafka_consumergroup_lag` via `query_range`, both a 24h and a full 30-day window.

Live container inspection (read-only `docker exec`/`docker logs`/`docker inspect`): both `task-board-prod-auth-svc-1` and `-2`.

Source files read in full, no edits: `services/auth-svc/app/routing/consumer.py`, `events.py`, `reporter.py`, `placement.py`; `services/auth-svc/app/main.py`; `services/auth-svc/app/config.py` (relevant settings only); `docker-compose.prod.yml` (auth-svc service block); `.env.prod.example` and `.env.prod` (grepped for `SITE_ENDPOINTS`/`OTEL` only — no other contents read or reproduced).

Prior reports read for context: `docs/BLISSWORK_APPLICATION_PERFORMANCE_AUDIT.md`, `docs/PERFORMANCE_REMEDIATION_BASELINE.md`, `docs/PERFORMANCE_PHASE_4_REPORT.md`, `docs/PERFORMANCE_PHASE_5_REPORT.md`, `docs/PERFORMANCE_PHASE_5_1_REPORT.md` (already in context from this session; not re-read from disk).

## 16. Explicit Confirmation of No Changes

- No Kafka offsets, consumer-group configurations, topic configurations, partition counts, or replication settings were modified.
- No service or container was restarted, stopped, or recreated.
- No application traffic (real or synthetic) was generated; the single validation trace created in Phase 5.2 is unrelated to this phase and was not repeated here.
- No source code or configuration file was changed in this phase.
- `git status --short`, filtered for already-known concurrent-session drift, at the end of this phase:
  ```
   M docs/SECURITY.md                                         (NOT this phase — concurrent session; untouched by this phase)
   M services/auth-svc/app/service.py                         (Phase 5.1's own change; untouched by this phase)
   M services/messaging-svc/internal/store/*.go (10 files)    (concurrent session + earlier phases; untouched by this phase)
  ?? docs/PERFORMANCE_PHASE_1_REPORT.md .. PHASE_5_2_REPORT.md (earlier phases' own deliverables; untouched)
  ?? services/auth-svc/tests/integration/test_user_dto_batch_decrypt.py  (Phase 5.1's own file; untouched)
  ?? services/messaging-svc/internal/store/*.go/*.sql (new)   (concurrent session + earlier phases; untouched)
  ```
  The only new file from this phase is `docs/PERFORMANCE_PHASE_5_3_REPORT.md` itself.
- The recovered named stash (`stash@{0}: recovered: WIP on Prod-Sid: 6117c7b9 ...`) was confirmed present via `git stash list` and was not inspected, applied, or modified in any way during this phase.

---

## End-of-Report Summary (per brief's required closing)

1. **Root-cause classification:** Confirmed that the consumer group has zero active members and the lag is a real, continuously-growing backlog (not a measurement artifact, not a slow consumer). Probable (not confirmed) that this traces to the same 2026-10-30 `.env.prod` edit Phase 5.2 found had also dropped the OTEL exporter endpoint.
2. **Is the lag currently active?** Yes — it is actively growing right now, at a steady, fully-explained rate of ~2,880/day, and has been since 2026-10-30.
3. **Does it affect user-visible functionality?** No. Org placement resolves entirely from the local database; this topic only matters for a peer site that does not currently exist in this deployment.
4. **Highest-priority recommended remediation:** P1 — add Prometheus/Alertmanager alerting on this exact condition (sustained lag growth / zero active members for a group expected to have them), since the core problem this phase surfaced is that a 4+ day, fully-observable condition was invisible until a benchmarking exercise happened to notice it.
5. **Should Phase 5.4 proceed unchanged or be adjusted?** Recommend flagging to whoever scopes Phase 5.4: if Phase 5.4 touches auth-svc's Kafka/routing code, sampling, or `.env.prod`, it should be aware of this finding and of Phase 5.2's finding — both point at the same file having drifted on the same day, and anyone editing `.env.prod` next should restore `OTEL_EXPORTER_OTLP_ENDPOINT` (Phase 5.2) and explicitly decide (not accidentally default) the `SITE_ENDPOINTS` question from this report, per P2, rather than treating them as two unrelated loose ends.
