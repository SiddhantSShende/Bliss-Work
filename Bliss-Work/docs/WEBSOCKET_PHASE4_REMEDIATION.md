# WebSocket Remediation — Phase 4: Delivery Recovery and End-to-End Correctness

Builds on the uncommitted, undeployed Phases 1–3 (`WEBSOCKET_PHASE{1,2,3}_REMEDIATION.md`).
Those changes are preserved; where Phase 4 supersedes a Phase 2/3 limitation the
original text is left as written and this document says what changed. **Nothing has been
committed or deployed**, no production system was touched, and no consumer group, offset,
secret, or the F-07 migration was changed or executed. Routed mode remains off.

## 0. Summary

| # | Objective | Outcome |
| --- | --- | --- |
| 1 | Indefinite commit-watermark stalls | **Fixed.** An owed outbox write that cannot succeed is *parked* on a Kafka topic (acks=all) and only then released to the watermark; a recipient Redis refuses is parked after 3 consecutive refused writes (counted per recipient); one that merely keeps failing after `WS_FANOUT_PARK_AFTER_S` (default 15 min) **and only while Redis serves other writes**. A general Redis outage is deliberately **not** parked. A stuck event no longer delays unrelated deferred events. `outbox-redrive` replays parked records idempotently. |
| 2 | Explicit replay outcomes | **Done.** New `replay.failed` frame, capability-negotiated (`hello.caps`), with `unavailable` / `too_soon` / `auth` / `bad_request`; bounded client retry, then reconnect + the existing REST resync. Older clients keep their existing behaviour (hydrate failure closes, Redis read failure leaves the socket open) — closing them was tried and rejected, see §5. |
| 3 | Routed delivery recovery | **Partly, by design.** Bounded/parked outbox writes, bounded routing lookup, push retries, stuck-record gauge. The consumer stays **serial** (no commit watermark) — §3.1 explains why. |
| 4 | Observability | 8 metrics/gauges and 6 alerts, each closing a stated blind spot (§4). |
| 5 | End-to-end recovery tests | Unit, store(Redis), broker(Kafka+Redis) and websocket levels; §6. Business-DB/outbox-poller stages are **not** run here (staging). |

---

## 1. Confirmed root causes

**1.1 Watermark stall (Phase 2 "known limit").** A deferred event's write retried until it
succeeded, with no terminal state. The retry queue was a single FIFO drained by one worker
retrying its *head* — so (a) a recipient whose write could never succeed held the commit
point of its partition, and after 5,000 uncommittable records consumption paused; and (b)
every deferred event *behind* the stuck head also waited for its own replay copy even though
its writes would have succeeded (head-of-line blocking). Separately, a failed bulk write
reported only "something failed", so one bad key kept its whole 500-recipient chunk owed
until Phase 3's bisection narrowed it.

**1.2 Silent replay failure.** `hello` read the outbox with one Redis call; on error it logged
and returned. The socket stayed open with neither `replay.done` nor a close, and the client
(whose cursor only moves when events arrive, and which ends "replay mode" on a 10 s timer)
had no way to know its catch-up never happened. The hydrate-failure path closed the socket
with 1008 (policy violation), the wrong signal for a transient fault.

**1.3 Routed consumer.** `Consumer.deliver` looped `Route` until success with no bound: a
recipient Redis refuses, or a routing-table lookup that never recovers, froze the partition
for ever. A failed push to a gateway was sent once, so a connected user whose node answered
503 once did not see the event until their next reconnect (the outbox copy exists, but
nothing tells a connected client to look).

## 2. Changes

### 2.1 `internal/durable` (new; shared by the broadcast and routed consumers)

| File | What |
| --- | --- |
| `tracker.go` | The Phase 2 commit watermark, moved out of `fanout` unchanged in behaviour (exported names) + `Outstanding()`. |
| `retrier.go` | Replaces the single-FIFO persister. Every deferred job has its own backoff due-time; a small fixed pool (4 workers) attempts due jobs; never two workers on one job; wake-ups chain so idle workers are not lost. |
| `classify.go` | `PartialError` (a bulk write that names the users that failed and the subset Redis *refused*), `Split`, `Rejected(err)`. |
| `park.go` | `Record` (v1 schema), `Parker` interface, `KafkaParker` (acks=all, hash key = eventId), `ParkPolicy`, `Encode` (splits >2000 recipients/record, refuses an oversize payload), `Decode`. |
| `redrive.go` | `Redrive` (+ `KafkaSource`, which reads partitions directly **without a consumer group**). |

`store.AppendOutboxMulti` now returns `*store.OutboxError{Failed, Rejected}` when a pipeline
partially fails (3 commands per user; a pipeline error with no per-command detail is returned
unchanged and means "everyone is owed"). Verified against real Redis with a WRONGTYPE key.

`fanout`: `persist.go` rewritten around `attemptDeferred` / `tryPark`; `fanout.go` uses
`durable.Tracker` / `Retrier`; `WithParker`. `router`: `router.go` gains `Job`, `Prepare`,
`Persist`, `Dispatch` (`Route` is kept as the one-shot composition so existing callers and
tests are unchanged); `consumer.go` is the bounded serial loop; `asyncpush.go` retries.
`push`: `StatusError`, `Retryable`.

### 2.2 Replay protocol (§5) — `server/replay.go`, `conn.go`, `frames.go`, `WsClient.ts`, `events.ts`

### 2.3 Operations
`cmd/outbox-redrive` (third binary in the image), topic `ws.fanout.parked.v1` in
`infra/kafka/create-topics.sh`, env `WS_FANOUT_PARK_TOPIC` / `WS_FANOUT_PARK_AFTER_S`,
6 alerts in `gateway.yml` (+ `docs/OBSERVABILITY-ALERTS.md`), a `delivery-svc` scrape job in
`infra/observability/prometheus.yml` (DNS discovery: no targets and no noise while routed mode
is off), `.env.prod.example` entries. `WS_FANOUT_PARK_TOPIC=` (explicitly empty) disables
parking; unset uses the default. The effective values are logged at startup.

### 2.4 Existing tests changed (disclosed)
* `fanout_test.go`: the two tracker unit tests moved to `durable/tracker_test.go`
  (renamed API); `.queue.stats()` → `.Stats()`; the "known limit" test's comment now says
  what it pins (no parker configured).
* `server/frames_e2e_test.go`: the failing-hydrate test expects close **1013** (was 1008).
* `server/frames_test.go`: `TestDispatch_NormalClientBehaviourIsNeverRefused` now waits for
  the worker after each simulated typing frame. It flaked (1 in ~3) on goroutine scheduling
  because the simulated clock runs far faster than the real one — a Phase 3 test bug, not a
  product change.

## 3. Lifecycle, guarantees, and what is retried vs parked

### 3.1 Per-record lifecycle (broadcast consumer)

```
Kafka fetch ─► tracker.Begin ─► prepare (recipients, payload, outbox bytes)
   └─► pushLive to local sockets          (no Redis involved)
   └─► writer pool: ≤2 quick tries (2 s)  ─ ok ─► commit (watermark)
            │ fail
            ▼
   Retrier job (own backoff, 4 workers, one attempt per job at a time)
      persist pending chunks; a failing chunk is narrowed to the users that failed
      ├─ all durable ─────────────────────────────► done ─► commit (watermark)
      ├─ policy says park these users ─► Kafka produce acks=all
      │        ├─ ok ─► users leave the owed set; empty ─► done ─► commit
      │        └─ error ─► stays owed, offset held, ws_fanout_park_failures_total
      └─ otherwise retry later (capped, jittered backoff)
```

The commit watermark only releases a partition's offset across the leading run of finished
records. A record is "finished" only when every recipient is in Redis **or** in an acked
parked record. Crash points: before the park ack → re-read and redone; between park ack
and commit → re-read, parked *again* (duplicate record, harmless to redrive).

### 3.2 What each failure does

| Failure | Retried? | Parked? | Operator? |
| --- | --- | --- | --- |
| Timeout, connection error, LOADING, READONLY, CLUSTERDOWN, MOVED, OOM, BUSY, NOAUTH… (anything not a key/command refusal) | yes, indefinitely while Redis is generally down | **no** — nothing is parked during a general outage; Kafka retains the records, the offset is held; back-pressure at 5,000 outstanding pauses fetching (`ws_fanout_consumer_paused`) | restore Redis |
| Same, but Redis is demonstrably serving other writes **now** (the latest attempt landed something, or any write landed in the last 3 s — an earlier success is not evidence) | yes | yes, after `WS_FANOUT_PARK_AFTER_S` (reason `timeout`) — e.g. one dead cluster shard | fix, then redrive |
| Redis refuses the write for that key (`WRONGTYPE`, other `ERR`) | until that recipient has been refused 3 times in a row (the inline attempts count) | yes (reason `rejected`) | fix key, then redrive |
| Parked-topic produce fails | yes | — | create topic / fix Kafka (`WSGatewayParkFailing`) |
| Payload too large to park | n/a | no (`ErrTooLarge`) | stays owed; see §8 |

Safe to retry: every write is the same idempotent `ZADD` of the same member and score.
Never silently dropped: the only exits from "owed" are a successful Redis write or a
successful acks=all parked record.

### 3.3 Ordering, concurrency, delivery guarantees preserved
* **Live push order** is log order, on the consume goroutine, before any Redis work (Phase 2).
* **Outbox write order is irrelevant** (ZADD scored by `occurredAt`); a redriven write lands
  in its correct place.
* **Commit order** is per partition, watermark-gated; verified monotonic in every test.
* **At-least-once**; duplicates reach sockets after a restart (clients dedupe on eventId).
  **No exactly-once claim.**
* The group id, offsets, F-07 behaviour and the consumer-group list are untouched.
  `outbox-redrive` and `KafkaSource` read the parked topic by partition with no group, so
  they cannot create or move one. The gateway never subscribes to the parked topic.

### 3.4 Retry/parking/redrive in practice
* **Redrive:** `outbox-redrive` (dry run by default; `-apply`; `-max N`). It replays every
  parked record, idempotently, skipping records older than the 24 h outbox TTL (they would
  expire or be trimmed immediately), counting undecodable records, never deleting or
  committing anything, and exiting non-zero if any write failed (just run it again).
  Redriving after the user has >100 newer events trims the redriven (oldest) entry at once —
  the same truncation the outbox always has; clients see `replay.done{truncated}` and resync.
* **What a redrive restores.** `Replay` returns outbox entries scored at or after the
  client's cursor. A redriven entry is therefore visible to recipients who have **not yet
  reconnected past its score** (the usual case: they were offline, or are about to launch).
  A recipient who reconnected in the meantime and moved their cursor on does not get it from
  replay; their state is covered by the REST resync every reconnect performs, but a
  toast/"announcement" for that event is gone. The alert text says this; it is not a full
  fix for every client.
* **Retention:** the topic is 7 days; only the last 24 h is redrivable.
* Parked records carry topic/partition/offset of the source record, eventId, type, score,
  the exact outbox bytes, owed recipients, reason, attempts. The Redis error text is *not*
  recorded (the gateway log has it, keyed by eventId).

## 4. Routed delivery (`delivery-svc`)

### 4.1 Comparison with the broadcast path

| | Broadcast (`ws-gateway`) | Routed (`delivery-svc`) |
| --- | --- | --- |
| Order of work | live push → outbox write | outbox write → routing lookup → push (a push needs the routing table, which is in the same Redis) |
| Consumer group | per pod, stable id | one shared group |
| Concurrency | writer pool + retrier, watermark | **serial**, in log order |
| Commit | watermark | per record (CommitInterval makes it an enqueue) |
| Bound on a bad recipient | park (new) | park (new, same `durable` policy and topic) |
| General outage | wait, back-pressure at 5,000 | wait; `ws_route_stuck_seconds` climbs |

### 4.2 What changed
* `Persist` resumes per chunk and names failed users; the consumer parks exactly like the
  broadcast path.
* The routing lookup is retried for `routeGiveUpAfter` (30 s), then the **live push is
  abandoned** (`ws_route_abandoned_total`); the event is already durable.
* Push to a node: up to 3 attempts for retryable failures (`push.Retryable`: transport errors,
  429, 5xx), none for refusals (401/403/413) or local errors. Per-node queues and workers are
  unchanged, so a dead node still costs only its own queue (`ws_push_shed_total` for
  saturation, `ws_push_retries_total` + `ws_push_sent_total{result="error"}` for failure).

### 4.3 Deliberately not done
The routed consumer does **not** adopt the commit watermark or the retrier. A live push
needs Redis, so a record that cannot be made durable cannot be pushed either; pushes to one
node must leave in event order; and the commit order is already the log order. Concurrent
processing would buy throughput during degradation at the price of reordering live pushes —
an architectural trade-off to be made when routed mode is scheduled, not now. Routed mode
stays disabled and no group/offset/routing configuration was touched.

## 5. Replay protocol

**Success:** `ready`, `presence.snapshot`, events…, `replay.done{truncated}` (unchanged).
**Failure** (only to a client whose hello listed `"caps":["replay.failed"]`):

```json
{"type":"replay.failed","reason":"unavailable","retryable":true,"retryAfterMs":11840}
```

| reason | meaning | retryable | client behaviour |
| --- | --- | --- | --- |
| `unavailable` | Redis read or message hydration failed/timed out (nothing from this attempt was delivered) | yes, `retryAfterMs` jittered and ≥ the 10 s hello minimum | resend hello after the wait; ≤2 retries |
| `too_soon` | hello repeated inside the 10 s minimum | yes | same |
| `auth` | token expired when the hello ran | no | reconnect with a fresh token (a renewal landing first would otherwise leave a socket with no catch-up) |
| `bad_request` | cursor negative or >1 h ahead of the gateway clock | no | drop cursor (and host hint), one fresh hello |
| (unknown, newer gateway) | parses (reason is a string) | per `retryable` | retry or give up |

Every exit from a hello other than `replay.done` or an explicit failure — including the
hello's own 30 s deadline expiring on a healthy socket, a full frame queue and a repeated
hello — is reported to a capable client; silence is reserved for a socket that has closed.

After the retry budget — or a non-retryable failure the client cannot fix — the client
**closes the socket**, which hands over to the existing reconnect: backoff (the whole retry
window is not allowed to reset it: a socket whose catch-up failed is never counted
"stable", however long it stayed up), a fresh hello from the same
cursor, and the REST resync of every pushed query on reopen. That is the "controlled REST
resynchronisation fallback"; no new app plumbing was needed.

No internal detail reaches the client (only `type`, `reason`, `retryable`, `retryAfterMs`;
asserted). Partial replays cannot occur: hydration is all-or-nothing before any event is
delivered, and a socket lost mid-burst has delivered a prefix of an oldest-first stream, so
the client's cursor never passes an undelivered event. A retry reuses **the cursor of the
original hello** (live events arriving meanwhile raise the client's high-water mark and
would otherwise make the retry skip what the failed replay owed); the repeated events are
absorbed by the client's eventId LRU.

**Compatibility.** Capability negotiation instead of a version bump: a gateway never sends
the frame to a client that did not ask, an older gateway ignores `caps` (unknown JSON
field) and the client falls back to its existing 10 s replay timer. An old client against the new
gateway sees **no new frame and no new close**: a failed hydrate still closes the socket
(now with 1013 instead of 1008, same client reaction), and a failed Redis read still leaves
it open without `replay.done`. Closing those clients on a Redis read failure was
implemented first and **removed after review**: deployed clients reset their reconnect
backoff on every open, so a Redis blip would have become a fleet-wide redial loop. The
price is that legacy clients remain exposed to the original silent-gap behaviour until they
are updated; the new `ws_replay_outcomes_total{outcome="unavailable"}` at least counts it.

## 6. Observability added

| Signal | Closes the blind spot between… |
| --- | --- |
| `ws_fanout_commit_outstanding_records`, `ws_fanout_consumer_paused` | consumer **paused by back-pressure** vs **idle** (paused=1 vs events_consumed flat with `kafka_consumergroup_lag`>0) |
| `ws_fanout_parked_recipients_total{reason}`, `ws_fanout_park_failures_total` | **temporary retries** (`ws_fanout_retries_total`) vs **terminal** records; escape hatch itself failing |
| `ws_replay_outcomes_total{outcome}` | **failed hydration/replay** vs **successful replay** (before: indistinguishable) |
| existing `ws_fanout_delivered_total` vs `ws_fanout_outbox_writes_total` + persist backlog | live push vs durable persistence (already separate since Phase 2; unchanged) |
| `ws_push_shed_total` (queue saturation) vs `ws_push_retries_total` / `ws_push_sent_total{error}` (node failure) | routed-node **saturation** vs **downstream failure** |
| `ws_route_stuck_seconds`, `ws_route_abandoned_total` | routed consumer blocked vs live push abandoned |

Kafka lag stays on the exporter's `kafka_consumergroup_lag`; no duplicate metric was added.
Alerts: `WSGatewayReplayFailing`, `WSGatewayRecipientsParked`, `WSGatewayParkFailing`,
`WSGatewayConsumerPaused`, `WSRoutedConsumerStuck`, `WSRoutedLivePushAbandoned`. Label sets
are bounded (outcome ∈ 6, reason ∈ 2). `promtool check rules`: SUCCESS (33 rules).

## 7. Tests

Levels: **U** unit (no dependencies), **R** real Redis, **K** real Kafka + Redis, **W**
real websocket server (+Redis; +Kafka where noted). Scratch Redis 7.4 (`127.0.0.1:16379`)
and Apache Kafka 3.9.0 KRaft (`127.0.0.1:19092`, auto-create off like prod) were started as
throw-away containers (`bw-p4-*`, now removed). Env: `WS_GATEWAY_TEST_REDIS_URL`,
`WS_GATEWAY_TEST_KAFKA_BROKERS`; tests skip when absent.

| Area | Tests | Level |
| --- | --- | --- |
| Park / retry / watermark | `fanout/park_test.go`: rejected recipient parked & watermark advances; park failure holds offset then recovers; **prolonged outage parks nothing and loses nothing**; unavailable recipient parked only after timeout while others served; stuck event doesn't delay unrelated events; restart & duplicate processing; 3 partitions mixed failures (monotonic commits) | U |
| Retry scheduler | `durable/retrier_test.go` (stuck job doesn't block; backoff; never concurrent per job; worker bound; cancel leaves jobs queued), `tracker_test.go` | U |
| Classification, policy, record, redrive | `durable/park_test.go` (Redis error table, `Split`, policy table, encode/decode/split/oversize/version, redrive idempotent/dry-run/expired/undecodable/partial failure/max) | U |
| Real Redis error attribution | `store/outbox_partial_test.go` (WRONGTYPE → exactly that user failed+rejected; others written; timeout is not a rejection) | R |
| Real Kafka park → redrive | `durable/broker_integration_test.go` (record split across messages, dry run writes nothing, apply, second apply idempotent, missing topic fails) | K |
| Replay outcomes | `server/replay_test.go`: success; Redis failure (capable → frame, socket survives; legacy → 1013); Redis timeout bounded; hydrate failure delivers nothing partial; vanished messages still complete; reconnect during hydration (hydrate cancelled, 2nd conn exactly once); token expiry during hydration (1008, no replay frame); expired creds `auth`; impossible cursor `bad_request` (legacy unaffected); `too_soon`; retry-after clears the minimum | W |
| Client | `WsClient.replay.test.ts` (13): caps advertised; retry from same cursor with dedup; live-vs-replayed flag; budget then close→reconnect; budget reset; `auth` no retry; `bad_request` drops cursor+hint; wait clamped; control subscribers; unknown reason parses; old gateway unchanged; no timer leak; no hello on a dead socket | U |
| Routed | `router/recovery_test.go` (11): refused recipient parked & commits `[1 2 3]`; park failure holds offset; **general outage** parks nothing, stuck gauge climbs and clears; unavailable recipient timeout-parked; **partial batch** retries only the failed user; lookup recovers in time vs abandoned after window; **node outage** isolated/retried/bounded and outbox keeps the copy; refusals not retried; **restart/duplicates** idempotent; offsets contiguous across skip/park/normal. `push/retryable_test.go` | U |
| **End-to-end** | `server/lifecycle_e2e_test.go`: (1) produce → consume → live push → durable outbox → committed offset → client ack reaches messaging stub → disconnect → missed event → reconnect with cursor → replay (hydrated) → ack; (2) **Redis killed mid-stream** (live delivery continues, offset provably not committed, outbox empty) → **process restart** same group → re-read, outbox complete, offset committed, duplicates pushed; (3) refused recipient **parked on a real topic**, offset passes it, healthy recipient durable → key fixed → **redrive** → parked recipient's reconnect replays it | K+W |

### Independent review (three read-only agents, run after implementation)
Findings accepted and fixed, each with a test where behaviour changed:
1. *Replay:* a hello whose **own** 30 s deadline expired on a healthy socket ended in silence
   (the failure path gated on the hello's expired context). Now any exit from a hello other
   than `replay.done` / an explicit failure is reported (`conn.Done` decides "nobody to tell");
   also a repeated or queue-full hello. `TestReplay_HelloDeadlineExpiry_StillTellsACapableClient`.
2. *Client:* a retry used the cursor raised by live events that arrived meanwhile and would
   skip the missed range — retries now reuse the original hello's cursor (test).
3. *Client:* a socket that lived past 30 s during a slow outage reset the backoff each cycle —
   a socket whose catch-up failed is never "stable" (test).
4. *Legacy clients:* closing them on a failed Redis read would have been a fleet-wide redial
   loop (they reset backoff on open) — **reverted**; they behave as before (test).
5. *Client:* `auth` no longer leaves a renewed socket without a catch-up — it reconnects (test).
6. *Park health signal* was sticky (an earlier chunk landing licensed parking during a later
   total outage). Now only the latest attempt / a recent write counts —
   `TestOutageMidEvent_EarlierChunkSuccessDoesNotLicenseParking`, **mutation-checked** (fails
   when the old behaviour is restored).
7. *Refusal threshold* counted all attempts, not refusals — now per recipient.
8. `Select` aliased a slice a `Parker` might retain; routed parking ignored shutdown (15 s);
   `WS_FANOUT_PARK_TOPIC=` could not disable parking; alert fixes (routed jobs were not
   scraped, `RecipientsParked` auto-resolved in 16 min, per-instance label, replay-failure
   floor too high); dry-run output said "written"; one wall-clock-fragile test widened.

Not changed: `WSGatewayClientsNotRenewingTokens` false-fires when
`WS_TOKEN_RENEW_LEAD_SECONDS=0` (Phase 1 alert, out of scope; noted). The redrive/idempotency
unit tests use set-semantics fakes, so idempotency there is true by construction; the real
`ZADD` is exercised by the broker test and `store` tests.

### 7.1 Results of the final run (after the review fixes)

| Check | Result |
| --- | --- |
| `go vet ./...` | clean |
| `gofmt -l` | clean for every file touched (the pre-existing unformatted `internal/signal/signal.go` was left exactly as it was) |
| `go build` of `ws-gateway`, `delivery-svc`, `outbox-redrive` | ok |
| `go test -race ./... -count=1` with scratch Redis **and** Kafka | **all 11 test packages pass** (server 43 s incl. the 3 lifecycle tests, fanout, router, durable, store, push, …) |
| Repeats | `fanout`, `router`, `durable` `-race -count=4` pass; replay tests `-race` pass |
| Mutation check | restoring the sticky health flag makes `TestOutageMidEvent_…` fail (`parked 100 recipients during a general outage`) |
| Client (vitest, scratch copy): `src/ws-client` | 52 tests pass (13 new replay tests + 2 added after review); `tsc --noEmit -p packages/shared` clean. Whole `packages/shared`: 3 failures that read Go source files my scratch copy deliberately omitted (not related). |
| `promtool check rules gateway.yml` | SUCCESS, 33 rules; `check config prometheus.yml` valid |
| CLI smoke | `outbox-redrive` dry run against the scratch broker: reads the empty topic, exits 0; with `WS_FANOUT_PARK_TOPIC=` exits 2 |

Not run: `messaging-svc` Go tests and the JS app/desktop suites (untouched this phase; the
app's `queryBridge`/`reconnectResync` were not modified); a docker image build; any
production system; load.

### Not covered here (needs staging)
* The business-DB transaction + outbox row → poller → Kafka stage (messaging-svc, Postgres):
  covered by that service's own tests, not re-run in this phase.
* A multi-broker cluster, real network partitions, broker restarts during a park.
* Redis Cluster slot failure (the cluster path is classified by error type only).
* Real clients (web/Electron/mobile) against the new gateway; a rolling deploy.
* Load/soak of the retrier at the 5,000-outstanding bound with real latency.

## 8. Deployment prerequisites and unresolved risks
1. **Create the topic first**: `infra/kafka/create-topics.sh` (or equivalent) must have created
   `ws.fanout.parked.v1` before this gateway runs. *Updated by the consolidated review:* with
   parking enabled the gateway / delivery-svc now **refuse to start** when the broker answers that
   the topic does not exist (a broker that cannot be reached is only warned about). Parking is
   **on by default**; `WS_FANOUT_PARK_TOPIC=` (empty) turns it off, logs a WARN at startup,
   exports `ws_fanout_parking_enabled 0` and raises `WSGatewayParkingDisabled`.
2. Phase 1's blocker still stands: set `WS_BROADCAST_GROUP_ID` to the live group before the
   first rollout of any new gateway (F-07; not changed here).
3. Reload Prometheus; the new alerts do nothing until it does.
4. Ship the `outbox-redrive` binary (it is in the image) and put "run redrive after fixing the
   cause of `WSGatewayRecipientsParked`" in the on-call runbook.
5. Legacy clients (no `caps`) still get no explicit signal on a failed Redis replay read
   (§5). Only updated clients benefit from `replay.failed`.
6. Routed alerts need `delivery-svc` to be scraped: the new job (DNS discovery) takes effect
   only when Prometheus is reloaded and routed mode runs.
7. `timeout` parking needs evidence that Redis serves other writes; on a quiet deployment
   with a single-recipient event and a dead shard there may be none, so it keeps retrying
   (the safe direction) until traffic provides it. Refused writes park regardless.
8. A payload too large for one Kafka message (`ErrTooLarge`, ~900 KiB) cannot be parked and
   stays owed. Not seen in practice (events originate from Kafka records under the same limit,
   minus the envelope); noted.
9. Redrive cannot recover entries older than the 24 h outbox TTL, nor beyond the 100-entry
   per-user trim; both surface to clients as `truncated`.
10. **Routed**: the consumer is serial; throughput during degradation and reordering trade-offs
   are an architectural decision for when routed mode is scheduled (§4.3). Live pushes shed
   from a saturated node queue are still recovered only by reconnect/resync (alerted).
11. Not exactly-once anywhere. Duplicates reach sockets after a restart and after a redrive
    + reconnect; client dedupe is the contract.
