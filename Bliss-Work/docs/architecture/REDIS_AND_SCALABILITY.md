# Redis architecture and 40K-user capacity

**Purpose.** What Redis is used for in BlissWork, how the replay outbox is sized, what has actually been measured about
capacity, and what is still only a model or a proposal.
**Scope.** The single production Redis instance and the services that share it; the ws-gateway replay outbox in detail.
Not covered: Postgres pooling (see [`../PERFORMANCE_REMEDIATION_STATUS.md`](../PERFORMANCE_REMEDIATION_STATUS.md) Appendix A),
Kafka, WebSocket protocol (see [`WEBSOCKET_ARCHITECTURE.md`](WEBSOCKET_ARCHITECTURE.md)).
**Last verified:** 2026-11-04 against the working tree (items marked *[2026-09-10]* come from the original measurements and
were not re-measured; production was not queried for this document).

> **Capacity is a model here, not a measurement.** No production instance has carried 40,000 users. Every capacity figure
> below is labelled **MEASURED** (real production sample or controlled experiment), **MODELED** (measured inputs combined
> by a stated formula) or **ASSUMED**. Do not quote a MODELED figure as production capacity.

## 1. Current implementation

### 1.1 The instance (verified in `docker-compose.prod.yml`)

| | |
|---|---|
| Image / topology | `redis:7.4-alpine` (digest-pinned), **single node**, private compose network, `requirepass` |
| Memory | `--maxmemory 2gb`, **`--maxmemory-policy noeviction`**; container limit `3G` (headroom for the AOF-rewrite fork), `2.00` CPU |
| Persistence | `--appendonly yes` (fsync policy left at Redis' default, `everysec`: at most ~1 s of writes lost on a crash) |
| TLS | documented but **commented out** (usable only with a public-CA cert or after the ws-gateway custom-CA follow-up) |
| Cluster mode | ws-gateway's `store.go` already branches to `redis.NewClusterClient` on a comma-separated `REDIS_URL` with hash-tagging (`s.tag()`); **never used in production** |

`noeviction` is deliberate (compose comment): a rejected write is recoverable because the event is still durable in
Kafka/Postgres; a silently evicted key is a silent loss of someone's catch-up data. It applies to the **whole shared keyspace**,
not just the outbox.

### 1.2 Who uses it *[2026-09-10 audit, code-verified then; not re-audited]*

Every Redis-touching service shares the one instance (`REDIS_URL` via the compose anchor). `notification-svc`, `graph-gw`,
`region-bridge`, `sticky-relay` use no Redis.

| Consumer | Keys | TTL | On Redis failure |
|---|---|---|---|
| ws-gateway replay outbox | `outbox:user:{id}` (ZSET of event copies) | 24 h, refreshed on append | **open** — logged, never blocks the socket |
| ws-gateway presence | `presence:u:{id}`, `presence:o:{orgId}` (ZSET) | 10 min key / 120 s staleness | open |
| ws-gateway node registry | `node:{nodeId}` | 30 s / 10 s heartbeat | open |
| ws-gateway RTC online-check | reads `presence:o:{orgId}` | — | **closed** — `Forward()` drops the frame (not retried) |
| auth-svc captcha | `captcha:{id}` | 300 s | **closed** — treated as "absent", blocking login/signup platform-wide |
| auth-svc sensitive-endpoint limiter | `authrl:{method}:{path}:{ip}` | fixed window | open, degrades to per-pod |
| auth-svc / integrations / sticky / task / telemetry global limiter | slowapi-managed | — | fully open (`swallow_errors=True`) |
| email-worker presence read | ws-gateway's `presence:u:{id}` | — | open **in the wrong direction**: an error is read as "user online", suppressing an offline email |
| messaging-svc read cache | `mc:up:…`, `mc:mail:…` | 10 / 5 min | fully open by design (50 ms timeout) |
| messaging-svc shared limiter | `rl:ip:…`, `rl:user:…` | 300 s | open, falls back to per-pod |

Known small inconsistency *[2026-09-10]*: email-worker hard-codes a 70 000 ms presence-staleness cutoff while ws-gateway uses
120 000 ms, so email-worker can call a user "offline" up to ~50 s before ws-gateway would.

### 1.3 The replay outbox (verified in `services/ws-gateway`)

Each recipient's undelivered-event copies live in `outbox:user:{id}`, scored by `occurredAt` (epoch ms). One chat message into an
N-member channel is stored N times, once per recipient — which is why this key dominates memory.

| Setting | Value now (code) | History |
|---|---|---|
| `outboxTTL` | **24 h** | was 7 days; stale 7-day wording survives in comments (`store.go`, `api.go`, a compose sizing comment) — the 24 h value is operative |
| `maxReplayHard` (cursor-based catch-up; also the write-time trim) | **100** | was 2000 (the capacity analysis recommended 200; the replay analysis then chose 100) |
| `maxReplayDefault` (fresh client, `lastSeenSeq == 0`) | **100** | was 200, which exceeded the 100 write-time cap and was dead configuration |
| Trim | every append trims the ZSET to `maxReplayHard` | the trim is the only thing bounding an active user's key |

Behaviour that matters for sizing: events beyond the cap are recovered over REST. `replay.done` carries `truncated: true` when the burst
was not the full backlog, `WsClient` logs a warning and forwards the frame, and `packages/app/src/lib/reconnectResync.ts` (2026-10-23)
invalidates every query root whose contents are pushed over the socket after each reconnect — so a truncated replay now triggers a
REST catch-up in the app. (The original analysis called the missing trigger a prerequisite; it has since been supplied.
*The `reconnectResync.ts` comment used to say "at most the last 200 events"; corrected 2026-11-05 to 100.*)
Also: the cursor-based path is only reachable by a socket reconnecting **inside a running client process**; every fresh launch
resets the cursor and uses the cursorless `maxReplayDefault` path.

### 1.4 What is stored per entry — implemented, committed 2026-09-10 (`6e2b324e`)

The replay analysis (`../REDIS-REPLAY-RECORD-OPTIMIZATION.md`) was written as "analysis only" and recommended *not* building the
minimal-reference record. **The code did build it**, so that document's "current / not implemented" wording is out of date:

- `contract.DeliveryPayload` strips routing-only fields from what is stored/delivered.
- `contract.TryCompact` stores, for **`message.created` only**, a 33-byte reference (marker `0x01` + two raw UUIDs) instead of the event.
  Every other event type is stored as JSON unchanged. Live delivery always uses the full payload; the compact form never reaches a client.
- `ws-gateway/internal/hydrate` rebuilds the full event at replay time through messaging-svc's internal `POST /internal/messages/hydrate`
  (bulk `WHERE id = ANY(...)`); wired in `fanout.go` and `router.go`, no feature flag.
- *Deployment state of this change is not verified here.* Tests exist in tree (`hydrate_db_test.go`, `outbox_truncation_test.go`).
- The sections of the replay document that source code cites by letter (**H** reconstruction design, **R** exact size, **S** minimum) remain
  the normative design record; keep that file's path.

## 2. Capacity model and measurements

### 2.1 Method

`outbox memory = users × bytes_per_user(cap)`, with `bytes_per_user(cap) = Σ min(entries, cap) × 600 B / sample` over a
weighted usage-class model (`random.seed(7)`, n = 200 000), against the **80 % safety target (1.6 GiB of the 2 GiB ceiling)**.

**Bytes per entry — MEASURED *[2026-09-10]*.** 225 real production entries: payload min/avg/P50/P95/P99/max = 226 / 420.3 / 381 / 579 / 796 / 804 B.
Controlled experiment (real payloads re-seeded to unique ids, loaded to 200/500/750/1000/2000 entries): all-in Redis bytes per entry
534 / 499 / 505 / 476 / 532 (mean ≈ 509). All ZSETs were `skiplist` (payloads always exceed the 64-byte listpack threshold). The ≈1.24× overhead
ratio applied to the real distribution gives all-in avg/P50/P95/P99 = 522 / 473 / 719 / 989 B (MODELED). **600 B/entry is the conservative planning
figure** (above both averages; consistent with the ~605 B quoted in `outbox.go`). It describes the *uncompacted* record; §1.4 changes it.

**Entries per user — ASSUMED.** Production was near-empty (`DBSIZE`=30, ~2.1 MB), so no real distribution exists. The model:

| Class | Share | Entries |
|---|---:|---|
| Light | 70 % | 1–50 |
| Normal | 20 % | 50–200 |
| Heavy | 8 % | 200–750 |
| Long-disconnected | 2 % | 1 000–2 000 |

Result (pre-cap): avg 110.4, P50 36, P95 541, P99 1 504. **This is the least-verified input** and everything downstream inherits its uncertainty;
replace it with a real `ZCARD` sweep once usage allows.

### 2.2 Projection (MODELED, outbox only, 600 B/entry, uncompacted record)

| Users | Cap 100 | Cap 200 | Cap 500 | Cap 750 | Cap 1000 | Cap 2000 |
|---:|---:|---:|---:|---:|---:|---:|
| 10 000 | 0.258 | 0.350 | 0.480 | 0.533 | 0.561 | 0.617 |
| 20 000 | 0.515 | 0.701 | 0.960 | 1.066 | 1.122 | 1.233 |
| 30 000 | 0.773 | 1.051 | 1.440 | 1.599 | 1.683 | 1.850 |
| **40 000** | **1.030** | 1.402 | 1.920 | 2.132 | 2.244 | 2.467 |
| 50 000 | 1.288 | 1.752 | 2.400 | 2.665 | 2.804 | 3.083 |

GiB. At 40 K: caps 100 and 200 are green (≤ 1.6), 500 is a warning (1.92), 750 and above exceed the 2 GiB ceiling — **the old cap of 2000 would have been
123 % of the ceiling** from the outbox alone. Users trimmed by each cap: 100 → 23.19 %, 200 → 9.90–10.06 %, 500 → 5.61 %, 750 → 2.02 %, 1000 → 2.00 %.
Break-even at the 80 % target: cap 100 ≈ **62 100 users** (≈ 77 700 at the hard ceiling); cap 200 ≈ 45 600.
**The shipped cap (100) therefore models at 1.030 GiB ≈ 51.5 % of the ceiling at 40 K users.** Non-outbox consumers (presence, registry, limiter
buckets, read cache) share the instance and were **not measured at scale** — expected to be small (short scalars per connection) but unproven.

Record-size options measured on a scratch Redis *[2026-09-10, replay analysis §J–S]*: full JSON ≈ 600 B all-in; dropping two unused fields
(`orgId`, `clientMsgId`) ≈ 536 B (−10.7 %); minimal reference ≈ **117 B all-in** (−84 % against a same-methodology baseline). A Redis Stream
instead of a ZSET gave only a 3.1 % improvement — rejected as not worth it. With §1.4 in code, outbox memory for `message.created` is far below the table;
the table is the **upper bound** (non-message events are still full JSON). No end-to-end figure for the compacted layout has been measured.

### 2.3 Reconnect storm — MEASURED, Redis layer only *[2026-09-10]*

20 000 synthetic users (1.16 GiB) on a scratch Redis; concurrent reads shaped exactly like `Replay()`:

| Concurrent reconnects | Redis CPU | p50 | p95 | p99 | max |
|---:|---:|---:|---:|---:|---:|
| 1 000 | ≤ 0.54 % | 14 ms | 64 ms | 127 ms | 210 ms |
| 5 000 | ≤ 0.54 % | ~30 ms | ~140 ms | ~270 ms | ~600 ms |
| 10 000 | ≤ 0.54 % | ~45 ms | ~220 ms | ~400 ms | ~1.0 s |
| 20 000 | ≤ 0.54 % | 67 ms | 327 ms | 527 ms | 1.4 s |

Latency growth with flat Redis CPU is the Python harness' own thread/GIL limit, **not** a server property. **Not tested:** 40 000 concurrent, real WebSockets,
JWT auth, messaging-svc CPU, DB connections, Kafka. Extrapolating the Redis side to 40 K is low-risk but is an extrapolation.

### 2.4 Wasted writes — MEASURED *[2026-09-10]*

From live ws-gateway metrics: **226 of 255 outbox writes (88.6 %)** were for recipients who were also delivered live. This motivates "skip the write when
delivery is confirmed" (§3, proposal P-1). A single-replica sample; small.

## 3. Status of each idea

| Item | Status |
|---|---|
| 2 GiB `maxmemory` + `noeviction`, AOF | **Implemented, verified in config** |
| Outbox TTL 24 h | **Implemented, verified in code** |
| `maxReplayHard` = `maxReplayDefault` = 100 | **Implemented, verified in code**; production effect not verified |
| Routing-field strip + compact `message.created` reference + hydration | **Implemented in code, committed; deployed state unverified** |
| Client REST catch-up after reconnect / `replay.done.truncated` | **Implemented, verified in code** |
| **P-1** Skip the outbox write after *confirmed* live delivery | **Proposed, not implemented** (no such branch in `fanout.go`). Design constraints: decide per device not per user; decide **after** the delivery attempt, never from a prior liveness check; source confirmation from the cross-node presence registry; default on any doubt = keep writing; treat socket-write success as provisional and watch the rate at which the client cursor fails to advance past a skipped event |
| **P-2** Rename/trim further event types (read/delivered/task/…) | **Proposed**; needs the same field-by-field evidence the replay analysis did for `message.created` |
| Cap 200 | **Rejected** in favour of 100 (superseded) |
| Larger / dedicated / managed Redis, off-host move | **Rejected for now** — the model fits one 2 GiB instance; revisit near ~62 K users (cap 100) or if an HA requirement appears. Cluster-mode client support exists but is untested in production |
| High availability / failover | **Not evaluated** — single node, no replica or Sentinel |
| End-to-end mass-reconnect test; failure injection (Redis down, node crash) | **Deferred / not done** |
| Real entries-per-user distribution | **Deferred** (needs real traffic) |

## 4. Failure behaviour and operations

- Fails **open** for the outbox, presence, registry, read cache and limiters; fails **closed** for captcha (login blocked) and RTC signalling.
  Whole-instance memory exhaustion rejects writes for **all** of them at once — replay, presence and signalling degrade together.
- Alerts present now (`infra/observability/prometheus/rules/`): `RedisMemoryHigh` (> 75 % for 10 m), `RedisMemoryCritical` (> 90 % for 2 m),
  `RedisRejectingWrites`, `WSGatewayRedisSlow` (p99 > 50 ms), `WSGatewayOutboxWriteErrors`.
  **The `RedisRejectingWrites` rule that is *loaded in production* does not detect rejected writes (monitoring defect). It is corrected in the repository (Phase 8, 2026-11-05) but the correction is prepared, not live — production Prometheus keeps the old expression until an authorized reload.** Its expression is
  `rate(redis_rejected_connections_total[5m]) > 0`; redis_exporter v1.67.0 (the version in `docker-compose.prod.yml`) maps that metric from INFO
  `rejected_connections`, which counts connections refused at `maxclients`. Under `noeviction` a write at `maxmemory` is refused with an `-OOM` reply
  instead. **Verified 2026-11-05** on a throwaway offline `redis:7.4-alpine` (`maxmemory 2mb`, `noeviction`, filled until writes failed):
  `errorstat_OOM:count=272` and `cmdstat_set … rejected_calls=272`, while `rejected_connections` stayed `0`. The exporter exposes the first two as
  `redis_errors_total{err="OOM"}` and `redis_commands_rejected_calls_total{cmd}` (`exporter/exporter.go`, `exporter/info.go` at the pinned tag).
  So the alert cannot fire in the case it is named and commented for; `RedisMemoryCritical` (> 90 %) and `WSGatewayOutboxWriteErrors` are the
  alerts that would actually fire.
  **Correction (in the repository, not yet in production):** `RedisRejectingWrites` is now `sum by (instance) (increase(redis_errors_total{err="OOM"}[5m])) > 0` (`for: 1m`, critical);
  the old expression lives on as `RedisRejectingConnections`, and `RedisUnreachable` (`redis_up == 0`) was added. Verified end to end in an isolated stack (throwaway `redis:7.4-alpine`
  with `maxmemory` + `noeviction`, redis_exporter v1.67.0, a scratch Prometheus on a private network): the OOM counter appeared, the new rule went `pending` → `firing`, and
  `RedisRejectingConnections` stayed silent. Fifteen `promtool test rules` cases (`infra/observability/tests/rules/alert_rules.test.yml`) pin it, including the documented limitation:
  `increase()` cannot see the *first* OOM of a series born at a non-zero value (a full Redis keeps producing them, so the alert still fires). Applying it is Gate B/F of the Phase 8 report.
  Nothing else references the alert: no dashboard or test uses it.
  **Production check, 2026-11-05 (read-only):** the defective `RedisRejectingWrites` expression is the one currently *loaded* in production Prometheus (healthy, inactive), so the defect is live, not merely in the repository; `RedisMemoryHigh`, `RedisMemoryCritical`, `WSGatewayRedisSlow` and `WSGatewayOutboxWriteErrors` are loaded, so a full Redis would still be detected by those.
  **Missing** (as of the original review, still absent): `evicted_keys`, connected clients, ops/sec, a distinct 80 % tier, outbox key count / entries per user,
  REST-backfill rate, and a Redis-specific CPU rule.
- Alert delivery: the 2026-09 review found Alertmanager wired to a dev sink. `docker-compose.prod.yml` specifies `alertmanager.prod.yml` (a webhook read from `/etc/alertmanager/secrets/webhook_url`), **but the running production Alertmanager container (up 5 weeks, never recreated) still mounts the dev-sink `alertmanager.yml` and has no webhook secret file inside the container (the host file named by `ALERTMANAGER_WEBHOOK_URL_FILE` does exist) — checked read-only 2026-11-05.** Prometheus delivers to it without error (≈2.3 million notifications, 0 errors), but every alert goes to an in-network log sink; **no alert reaches a human today**. See `operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` §5.1.
- Stale numbers to ignore: the compose sizing comment's "~8 k weekly actives at 2 GB, move off-host past that" was built on the old 7-day TTL.

## 5. Known limitations

Entries/user is assumed; non-outbox memory at scale is unmeasured; the reconnect test covers Redis only and tops out at 20 K; no failure injection; no HA;
production memory with the compacted layout unmeasured; the `ws-gateway` multi-replica behaviour is latent (production runs one replica).

## Related documentation

[`../REDIS-REPLAY-RECORD-OPTIMIZATION.md`](../REDIS-REPLAY-RECORD-OPTIMIZATION.md) (cited from code; sections H/R/S normative) ·
[`WEBSOCKET_ARCHITECTURE.md`](WEBSOCKET_ARCHITECTURE.md) · [`../OBSERVABILITY-ALERTS.md`](../OBSERVABILITY-ALERTS.md) ·
[`../PERFORMANCE_REMEDIATION_STATUS.md`](../PERFORMANCE_REMEDIATION_STATUS.md). The original `REDIS-40K-CAPACITY-PLAN.md` was merged here (recoverable: `git show 8e2fe50a:Bliss-Work/docs/REDIS-40K-CAPACITY-PLAN.md`).
