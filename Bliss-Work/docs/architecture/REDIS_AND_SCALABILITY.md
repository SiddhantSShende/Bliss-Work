# Redis architecture and 40K-user capacity

**Purpose.** What Redis is used for in BlissWork, how the replay outbox is sized, what has actually been measured about
capacity, and what is still only a model or a proposal.
**Scope.** The single production Redis instance and the services that share it; the ws-gateway replay outbox in detail, including the replay-record design analysis (§6).
Not covered: Postgres pooling (see [`../PERFORMANCE_REMEDIATION_STATUS.md`](../PERFORMANCE_REMEDIATION_STATUS.md) Appendix A),
Kafka, WebSocket protocol (see [`WEBSOCKET_ARCHITECTURE.md`](WEBSOCKET_ARCHITECTURE.md)).
**Last verified:** 2026-11-04 against the working tree; §6 merged 2026-12-04 from `REDIS-REPLAY-RECORD-OPTIMIZATION.md` with status re-checked by grep in the tree (cap constants, `TryCompact`, hydrate endpoint, `DeliveryPayload`, client schema) — no tests run, nothing re-measured (items marked *[2026-09-10]* come from the original measurements and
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

The replay analysis (§6 below, merged from `REDIS-REPLAY-RECORD-OPTIMIZATION.md`) was written as "analysis only" and recommended *not* building the
minimal-reference record. **The code did build it**, so the original's "current / not implemented" wording was out of date:

- `contract.DeliveryPayload` strips routing-only fields from what is stored/delivered.
- `contract.TryCompact` stores, for **`message.created` only**, a 33-byte reference (marker `0x01` + two raw UUIDs) instead of the event.
  Every other event type is stored as JSON unchanged. Live delivery always uses the full payload; the compact form never reaches a client.
- `ws-gateway/internal/hydrate` rebuilds the full event at replay time through messaging-svc's internal `POST /internal/messages/hydrate`
  (bulk `WHERE id = ANY(...)`); wired in `fanout.go` and `router.go`, no feature flag.
- *Deployment state of this change is not verified here.* Tests exist in tree (`hydrate_db_test.go`, `outbox_truncation_test.go`).
- The sections of the replay analysis that source code cites by letter (**H** reconstruction design, **R** exact size, **S** minimum; also E/H and "Phase D/M") are
  preserved under those letters in §6 below, which is now the normative design record (code comments still say "docs/REDIS-REPLAY-RECORD-OPTIMIZATION.md").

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

Record-size options measured on a scratch Redis *[2026-09-10, replay analysis §J–S]*: full JSON ≈ 600 B all-in; dropping two fields
(`orgId`, `clientMsgId`) ≈ 536 B (−10.7 %; **never built** — the client's `ServerEvent` schema requires both, see §6.1); minimal reference ≈ **117 B all-in** (−84 % against a same-methodology baseline). A Redis Stream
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
| Drop `orgId`/`clientMsgId` from stored events | **Rejected** — required by the client schema (§6.1); only `members` is stripped |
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

## 6. Replay-record optimization (merged from REDIS-REPLAY-RECORD-OPTIMIZATION.md)

**Purpose.** The analysis that set the replay-outbox cap and the stored record shape, kept as the design record that source comments cite. Code comments in `services/ws-gateway` (`internal/store/outbox.go`, `internal/contract/compact.go`, `internal/hydrate/hydrate.go`, `cmd/ws-gateway/main.go`) and `services/messaging-svc` (`internal/store/hydrate.go`, `internal/api/api.go`, `internal/api/internal_hydrate.go`, a DB test) cite "docs/REDIS-REPLAY-RECORD-OPTIMIZATION.md" with **sections H, R, S** ("H/S", "H/R/S"), **section E/H** and **Phase D/M**. Those letters are preserved below as "Section X" headings, and they now mean §6 of this document.

**How the original was produced.** Written as *analysis only* on a dated source tree; real production samples and two disposable scratch Redis containers (torn down afterwards) supplied the measurements; code was read with file:line citations. Labels in the source: **MEASURED** (prod sample or controlled scratch-Redis experiment), **CONFIRMED** (read from source), **ESTIMATE/UNKNOWN**. The original was committed with the implementation in `6e2b324e` (2026-09-10; an ancestor of `99244974`, the commit §4 of `WEBSOCKET_ARCHITECTURE.md` records as running in production since 2026-11-03). Its "nothing was implemented" wording was stale by then.

### 6.1 Problem and status of every recommendation

**Problem.** Each recipient's `outbox:user:{id}` ZSET stored a full copy of every event (~413.5 B payload / ~600 B all-in in Redis per entry, MEASURED on real production entries), up to a hard cap of 2000 per user, so one message to an N-member channel is stored N times. At 40 K users with the old cap the modeled outbox alone is 2.467 GiB, above the 2 GiB `noeviction` ceiling (§2.2 tables above).

| Recommendation (source) | Status — checked in the tree 2026-12-04 | Notes |
|---|---|---|
| **Cap 100**: `maxReplayHard = 100`, and `maxReplayDefault = 100` | **Implemented / verified in code** (`services/ws-gateway/internal/store/outbox.go`: `maxReplayDefault = 100`, `maxReplayHard = 100`, `outboxTTL = 24h`, trim `ZRemRangeByRank(0, -(maxReplayHard+1))` on every append). Production effect not measured | models 1.030 GiB = 51.5 % of the ceiling at 40 K users (§2.2). The `outbox.go` comment still cites "Phase D/M analysis" |
| **Drop `orgId` + `clientMsgId` from the stored/replayed payload** (the source's "zero-risk" recommended production target, ~536 B all-in, −10.7 %) | **Rejected by the code — not implemented, and must not be.** `DeliveryPayload` strips only `members` (`routingOnlyFields = ["members"]`). The client's `ServerEvent` zod schema (`packages/shared/src/types/events.ts`) **requires** `orgId` (envelope) and `clientMsgId` (message.created) and drops a frame that fails validation; `services/messaging-svc/internal/api/internal_hydrate.go` and `services/ws-gateway/internal/hydrate/hydrate.go` say so explicitly ("An earlier note here held that no client used them; the schema says otherwise") | **Contradiction resolved by code: the source's Section G finding ("unused by every client") is wrong for schema validation.** Reading the field values is not the same as requiring them to parse. A stale header comment in `services/messaging-svc/internal/store/hydrate.go` still says both are "deliberately absent" from `HydratedMessage` although the struct carries them — a comment fix for the code owner |
| **Minimal-reference record** for `message.created` (marker byte + two raw UUIDs = 33 B semantic, 117 B all-in) | **Implemented in code, committed** (the source recommended *against* building it yet). `contract.TryCompact` (`internal/contract/compact.go`: marker `0x01`, `eventId` + `messageId`, `message.created` only, only when both are well-formed UUIDs); `IsCompactRef`; `ws-gateway/internal/hydrate` reconstructs via messaging-svc `POST /internal/messages/hydrate` (`internal_hydrate.go`, `store/hydrate.go`; tests `hydrate_db_test.go`, `compact_test.go`, `hydrate_test.go`). No feature flag. **Deployed state unverified** | all other event types (read, delivered, task.*, channel.*, call.*, notification.*, mail.*) are stored as full JSON; widening needs the same field-by-field evidence |
| **Prerequisite: REST-backfill auto-trigger after a truncated replay** | **Implemented / verified in code** after the source was written: `replay.done {truncated}` + `packages/app/src/lib/reconnectResync.ts` invalidates pushed query roots after each reconnect (§1.3) | the source called this the primary remaining risk and had no design |
| Keep ZSET (reject LIST, HASH, STREAM) | **Decision stands** | Section L |
| `message.read` / `message.delivered` exempt from per-event replay accounting | **Proposed, not implemented** (§3 **P-2**) | Section H, E |
| Cursor persistence across process launches (`WsClientOptions.lastSeenSeq`) | Source: no caller wired it as of the audit; **not re-checked** | affects who reaches the cap-100 path (Section M) |

**Remaining work** (all carried; none scheduled in the sources): measure real compact-entry memory and a real `ZCARD` distribution in production; messaging-svc-side load test of hydration at 500–1000 events (UNKNOWN, never run); fix `ListMessages`/`ListThreadMessages` decrypt-inside-transaction (Section I) if hydration load matters; decide the `recipientId` join for hydration (Section H); P-2.

**Rollout / rollback.** Cap: one compile-time constant; takes effect on ws-gateway restart. Lowering is lossy for keys already trimmed — raising the constant back does not restore them, though new appends use the live value. Compact format: a one-byte discriminant (plain JSON always starts with `{`, 0x7B; the compact marker is 0x01, a disjoint range) gives dual decode in one branch, so old and new entries coexist for at most one 24 h TTL and no flush or migration is needed. A rolled-back **old** gateway that reads a new-format entry cannot decode it — it degrades to a skipped replay entry, recovered by `truncated`/REST resync or by natural expiry, not a crash (the exact old-reader behaviour is by design analysis, not tested here). Rolling-deploy and rollback for the gateway itself: `WEBSOCKET_ARCHITECTURE.md` §6 (Runbook §9).

### 6.2 Section B–D — replay architecture and data model (confirmed in the original audit)

Flow: messaging-svc Postgres transaction (message row + outbox row) → outbox poller → Kafka `messaging.events.v1` → ws-gateway consumer (broadcast `internal/fanout` or routed `internal/router`) → `RecipientsOf` → `contract.DeliveryPayload` → per-recipient Redis ZSET append (**durability first**, then live push; a failed Redis write is logged, never blocks live delivery) → on reconnect `hello` → `Replay()` oldest-first → `replay.done`. Current delivery ordering and failure handling are in `WEBSOCKET_ARCHITECTURE.md` §1.4/§1.7 (live-first with commit watermark since F-09; the original's "write before push" description predates that change).

Two unrelated "sequence" notions: the **replay cursor** (`hello.lastSeenSeq`) is really a **millisecond epoch** — `Date.parse(occurredAt)` of the last processed event (`WsClient.ts` `highWaterMs`, in memory only, not persisted), compared **inclusively** against the ZSET score; the payload's own **`seq`** is a per-conversation/channel monotonic integer from `UPDATE conversations SET seq_counter = seq_counter + 1 … RETURNING` in the message transaction, used for in-conversation order and keyset REST pagination, and never compared to the cursor.

ZSET facts: key `outbox:user:{tag(userID)}`; score = `occurredAt` epoch-ms (`contract.EpochMs`), **not unique** (same-millisecond events share a score — why the cursor bound is inclusive and client `eventId` dedup is load-bearing); member = event JSON minus `members` (or the compact reference); TTL 24 h, refreshed on every append (inactivity window); trim on every append; cursorless replay (`seq <= 0`) returns the most recent `maxReplayDefault`, cursor replay the most recent `maxReplayHard` at/after the cursor. Client dedup is a FIFO set of 2048 `eventId`s (not a true LRU). ACK (`message.ack` → batched `POST /internal/messages/delivered`) is decoupled from replay: failure only leaves a stuck "Sent" badge. Multi-device: each connection has its own hello/cursor; `Hub.Fanout` enqueues non-blocking to every local connection and sheds slow ones into the same reconnect+replay path. A cursor older than what the cap retains silently yields fewer events than were missed; the cap only moves how often that happens.

### 6.3 Section E — event-by-event field audit (condensed)

Fields of `message.created` (14, `services/messaging-svc/internal/events/events.go`): `type`, `eventId`, `occurredAt`, `seq`, `body`, `orgId`, `origin`, `senderId`, `threadId`, `messageId`, `clientMsgId`, `recipientId`, `isThreadRoot`, `conversationId`. Source verdicts (the `orgId`/`clientMsgId` rows are **superseded**, see §6.1):

| Field | Verdict |
|---|---|
| `eventId` | must be preserved **verbatim**: not a column of `messages`; the Postgres `outbox.id` (UUIDv7 from `insertOutbox`, now in `outbox_write.go`) is a different value; regenerating at replay time would defeat client dedup (duplicate bubbles) |
| `occurredAt` | is the ZSET score; needed on the wire |
| `messageId` | the reconstruction reference (PK of `messages`) |
| `recipientId` | needed for `message.created` (peer-identity on the sender's own multi-device echo; routed to both parties); **not a `messages` column** — hydration needs a `conversation_members` join (precision UNKNOWN in the source) |
| `orgId`, `clientMsgId` | source: unread by any client code path, so droppable; **code: required by the client schema** (§6.1) |
| `seq`, `body` (encrypted at rest, needs decrypt), `senderId`, `threadId`, `isThreadRoot`, `conversationId`, `origin` | actively used / derivable from the DB |

`message.read` (≤ 9 fields) is structurally different: its content is a monotonic watermark (`upToSeq`), there is no `messageId` to dereference, and a durable current value already exists (`conversation_members.last_read_seq`, `thread_members.last_read_seq`) — the source's strongest case for **excluding it from per-event replay and resyncing current read state on connect** (like the presence snapshot on hello). Unread fields there: `orgId`, `readerId`, `recipientId`. `message.delivered` (10 fields) has a `messageId` and fits the reference shape, but is a best-effort cosmetic signal (`delivery.go` doc comment) — a second candidate for exemption. Eight UUID-shaped fields are 288 B = 54.1 % of the 532 B example payload (MEASURED).

### 6.4 Section F/G — UUID audit and redundancy findings

Binary vs text UUID: 36 B → 16 B per field (−55.6 %, deterministic); on the full 532 B example, 288 B → 128 B (−30.1 %) without removing a field. The source's removal order was: remove unnecessary data → remove duplicates → existing smaller representation → binary UUID → custom compression; no ID-mapping layer was proposed (it would need a new short-id scheme). General-purpose compression (gzip/zstd) on 300–500 B payloads was **not measured** (UNKNOWN; believed counterproductive). The "`orgId`/`clientMsgId` unused" argument (single-org client — `OrgSwitcher` clears the query cache; RLS makes `conversationId` etc. org-scoped; optimistic-send reconciles from the REST response and skips the sender's own WS echo) is retained as evidence about *reads*, but see §6.1: the schema still requires them. Side findings, unresolved: ws-gateway routes by bare `userID`, not by the socket's active org, so a multi-org user's socket can receive events for a non-active org membership (pre-existing; the client does not guard); Electron's sticky-chat forwarding (`ws-process.ts`) omits `clientMsgId` and dedups by `messageId` against a `temp:${clientMsgId}` id that would never match — a **possible latent duplicate-bubble bug**, UNKNOWN, not verified.

### 6.5 Section H — reconstruction design (normative; cited by code)

```text
Redis record (minimal reference): {type discriminant, eventId, messageId}
  → messaging-svc: bulk  WHERE id = ANY($1)  against messages
       (precedents: fetchDeliveryCandidatesTx, receipts.go — up to 256 ids/call, capped at the
        HTTP layer; appendCallsTx, calls.go — three fixed queries per page)
  → decrypt body_enc AFTER releasing the pooled connection
       (follow ListConversations: warm decrypt cache inside the tx, decrypt after commit;
        NOT ListMessages/ListThreadMessages, which still decrypt INSIDE the tx)
  → join conversation_members for recipientId (message.created only; design work)
  → rebuild the ORIGINAL JSON shape; eventId copied verbatim from the Redis reference
  → client receives the SAME wire shape as live delivery (no client change)
```

As built: `ws-gateway/internal/hydrate` posts `{messageIds}` to messaging-svc `/internal/messages/hydrate` (shared-secret internal auth, same as the delivery endpoint) and re-embeds `type` and `eventId` itself; the response carries `orgId`/`clientMsgId` because the client schema requires them. `message.read` does not fit the reference shape (see §6.3). Database cost: query count is O(1) in N (≤ 4 batches of 256 for a 1000-event reconnect), never "one event = one query".

### 6.6 Section I — database and connection-pool risk

The real risk is connection-hold time, not query count. messaging-svc's primary pool is `MaxConns=10, MinConns=2` (`internal/store/store.go`), shared by every path. A prior incident ("Phase 11", `conversations.go`) led `ListConversations` to decrypt after releasing the connection. At the time of the audit `ListMessages` (`receipts.go`) and `ListThreadMessages` (`threads.go`) still decrypted inside the transaction; a hydration query modeled on them would reintroduce the problem at up to 1000 rows per reconnect. **Not re-checked in the tree; the as-built `store/hydrate.go` was not reviewed for this.** DB CPU/latency/pool impact of hydration was **never benchmarked** (UNKNOWN); the source made a messaging-svc-side load test a prerequisite for widening compaction.

### 6.7 Section J–L — serialization, UUID encoding and data-structure comparison (MEASURED on a 532 B `message.created` example, real `json.dumps` / `msgpack.packb`)

| Option | Payload B | Redis all-in B | Verdict |
|---|---:|---:|---|
| A. Current JSON | 532 | ~660 (×1.24) | baseline |
| B. Compact JSON, short keys | 440 | ~546 | needs a key legend; not pursued |
| C. MessagePack | 481 | ~596 | new decoder or server re-encode; not pursued |
| D. MessagePack + binary UUID | 321 | ~398 (estimated, not re-measured in Redis) | not pursued |
| E. Custom binary minimal reference | 33 | **117.0 (MEASURED, scratch Redis `ZADD` + `MEMORY USAGE`)** | **built** (§6.1) |
| F. Numeric internal IDs | — | — | not recommended (needs an ID-mapping layer) |

| Structure | Memory at N=500, matched payload | Verdict |
|---|---|---|
| **ZSET (current)** | 499.4 B/entry | **keep** |
| LIST | not measured | rejected: no score-range query, so the timestamp cursor could not be served without changing the wire contract |
| STREAM | 483.8 B/entry (MEASURED, `XADD` + `MAXLEN`) = **−3.1 %**; natively disambiguates same-ms entries | rejected for memory (not "substantial"); the same-ms property is a non-blocking elegance note |
| HASH + ordering | not measured | rejected: reinvents what ZSET gives for free |

### 6.8 Section M — cap-100 impact (and the Phase D/M finding cited by `outbox.go`)

- The cursor-path constant `maxReplayHard` is only reachable by **a socket reconnecting inside an already-running client process** (laptop sleep/wake, mobile backgrounding, a brief network drop). A fresh launch resets `highWaterMs` to 0 and takes the **cursorless** `maxReplayDefault` path, which `maxReplayHard` does not govern. So the population exposed to the lower cap is narrower than the modeled trimmed share (23.19 % at cap 100 vs 9.90 % at 200, same 200 000-sample model, `random.seed(7)`). *(Note: `maxReplayDefault` was 200 when this was written and is now also 100, so both paths now share the 100 bound.)*
- Boundary at 99/100/101 missed events: share of the modeled population at/above the threshold 23.45 % / 23.34 % / 23.19 %. A client exactly 100 behind gets a complete catch-up (inclusive bound); 101+ behind gets only the newest 100 — silently, in the original. Since then the `truncated` flag and resync make that observable and recoverable (§6.1).
- Multi-device behaviour is unaffected by the cap. Raising the cap again does not un-trim existing keys.
- **Breakeven (MODELED):** cap 100 ≈ 62 132 users at the 80 % target (≈ 77 664 at the ceiling) vs cap 200 ≈ 45 600 / ~57 000. The capacity table itself is §2.2 above; `evicted_keys = 0` is structural under `noeviction`.

### 6.9 Section O–Q — correctness matrix, REST backfill, compatibility (carried from the audit)

Scenarios judged **Low** risk: normal/short reconnect, 99 or 100 missed (complete), multiple devices and simultaneous connections, event during reconnect (outbox write precedes delivery), duplicates (client `eventId` set), out-of-order (oldest-first replay + client sort by `seq`/`occurredAt`), ACK race, concurrent fan-out, Redis write/read race (`AppendOutbox` is a `TxPipeline`: atomic ZADD + trim + expire), eviction (`noeviction`: writes reject instead). **Medium** (all one gap): more than 100 missed, trimmed/expired entries (24 h inactivity) and long disconnects with the process alive — there was no signal that a replay was truncated; this is now covered by `replay.done{truncated}` + `reconnectResync` (§1.3), verified in code only.

REST fallback shape: `GET /api/v1/conversations/{id}/messages?beforeSeq=&limit=` and `GET /api/v1/threads/{id}/messages?beforeSeq=&limit=` (single-parent keyset pagination, oriented to "load older history", no cross-conversation or bulk-id endpoint); REST rows carry no `eventId` and are merged by `messageId`/`id` (a separate dedup path from the WS `eventId` set). Invariant: REST reads the authoritative `messages` table, which has no TTL, so "Redis cannot reconstruct and REST cannot provide" (permanent loss) does not occur at any cap; the only risk was "the client does not know it must ask".

Compatibility: old plain-JSON entries age out within one TTL, no flush; dual decode is `if raw[0] == '{' → legacy else compact`; rolling deploys coexist for ≤ 24 h; AOF replay is format-agnostic.

### 6.10 Section R — exact size calculation (MEASURED unless marked)

| Design | Semantic payload | Redis all-in B/entry | Reduction |
|---|---:|---:|---:|
| Current JSON | ~413.5 B | ~600 (real production sample) | baseline |
| Drop `orgId`+`clientMsgId` (**not built**, §6.1) | ~432 B (example payload) | ~536 (×1.24) | 10.7 % |
| Compact JSON (short keys) | 440 | ~546 | 9.0 % |
| MessagePack + binary UUID | 321 | ~398 (**estimated**) | 33.7 % |
| **Minimal reference** (type + eventId + messageId, binary) | 33 | **117.0** | **80.5 %** vs 600 B; **84.0 %** vs the same run's 733 B full-JSON control |

Fixed Redis per-entry overhead floor, measured: an 8-byte raw member still cost 96.2 B all-in (88.2 B of skiplist-node/dict-entry/sds overhead), so below roughly 100–150 B of payload further shrinking has diminishing returns and "custom compression" would add little. (The ~1.24 ratio is the measured overhead factor; `REDIS_AND_SCALABILITY.md` §2.1 uses 600 B as the conservative planning figure.)

### 6.11 Section S — theoretical / practical / recommended minimum (cited by code)

Theoretical minimum for `message.created` (the dominant type; the ZSET score already carries `occurredAt`): 1 B type discriminant + 16 B `eventId` (verbatim; not derivable) + 16 B `messageId` = **33 B**. Practical minimum: the same record measured at **117.0 B all-in** (built from existing patterns: bulk `= ANY($1)`, decrypt-after-release). `message.read` arguably needs no per-event record at all; `message.delivered` fits the 33 B shape if kept. The source's *recommended production target* was the field trim (~432 B / ~536 B), **not** the reference design — the reverse of what shipped; the trim is now known to be invalid (§6.1), so the shipped reference record is the only record-size reduction in effect (for `message.created`).

### 6.12 Section T–W — risks, rollback and readiness (as at the original analysis)

| Risk | Mitigation recorded |
|---|---|
| Regenerated `eventId` defeats dedup | preserve verbatim (Section H; implemented that way) |
| Decrypt while holding one of 10 pool connections | follow the `ListConversations` pattern (Section I) |
| `recipientId` needs a join | open design item (Section H) |
| No REST auto-trigger on truncated replay | since supplied (§6.1) |
| Rolling-deploy format mismatch | one-byte discriminant; degrades to a skipped entry (§6.9) |
| Lower cap widens REST-backfill exposure | narrower than the raw percentage (Section M) |
| Removing `orgId`/`clientMsgId` breaks an undiscovered client path | **realised**: the schema requires them (§6.1) |

Original readiness table: cap 100 — ready (prerequisite: auto-trigger); field trim — ready, needed a regression test (moot); minimal reference — not ready (recipientId join, `message.read` decision, pool-safe reconstruction, version-byte rollout, messaging-svc load test); REST auto-trigger — no design existed. The source's closing verdict was **CONDITIONAL PASS, implementation NOT READY**; recommended cap 100, capacity PASS at 40 K (1.030 GiB, MODELED — the source's "MEASURED" label there refers to measured inputs through a model, per §2).

## Related documentation

[`WEBSOCKET_ARCHITECTURE.md`](WEBSOCKET_ARCHITECTURE.md) · [`../OBSERVABILITY-ALERTS.md`](../OBSERVABILITY-ALERTS.md) ·
[`../PERFORMANCE_REMEDIATION_STATUS.md`](../PERFORMANCE_REMEDIATION_STATUS.md). `REDIS-REPLAY-RECORD-OPTIMIZATION.md` was merged into §6 on 2026-12-04 (code comments citing it with sections H/R/S now mean §6). The original `REDIS-40K-CAPACITY-PLAN.md` was merged here (recoverable: `git show 8e2fe50a:Bliss-Work/docs/REDIS-40K-CAPACITY-PLAN.md`).
