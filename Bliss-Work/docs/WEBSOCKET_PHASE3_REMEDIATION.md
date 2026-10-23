# WebSocket Remediation — Phase 3

| | |
|---|---|
| **Date** | 2026-10-23 |
| **Branch / base** | `Prod-Sid`, working tree on top of `20f6311` and the uncommitted Phases 1–2. **Nothing here is committed or deployed.** |
| **Source audit** | [WEBSOCKET_ENTERPRISE_AUDIT.md](WEBSOCKET_ENTERPRISE_AUDIT.md) — F-13, F-14, F-10, F-12; routed path reviewed separately |
| **Builds on** | [Phase 1](WEBSOCKET_PHASE1_REMEDIATION.md), [Phase 2](WEBSOCKET_PHASE2_REMEDIATION.md). Their protocols, migrations, consumer-group configuration and the offset-commit watermark are unchanged. |
| **Scope** | `services/ws-gateway` only (plus env example, alert rules, docs). `messaging-svc` and the JS packages were not touched in this phase. |
| **Production actions taken** | None. No production access of any kind this phase. |

---

## 1. Blocking read-loop operations (F-13)

### 1.1 Root cause (traced in `internal/server/conn.go`, before)

`readLoop` called `handleClientFrame` inline for every frame. The websocket library answers the peer's control frames — the pong to the server's own ping, and a client's close — **from inside `Read`** (the repository's own test helper documents the same constraint). So any time the read loop was not in `Read`, the connection was deaf. What it did inline:

| Frame | Blocking work, all on the read loop | Worst case |
|---|---|---|
| `hello` | `deliverCtx` backpressure; `OnlineUserIDs` (Redis, **no timeout**); `Replay` (Redis, no timeout); `Hydrate` (HTTP, 3 × 5 s attempts + backoff); one `deliverCtx` per replayed event | tens of seconds |
| `auth.renew` | `verifier.Verify` (JWKS lookup if the key is unknown); `reconcilePresence` (Redis) | seconds |
| `rtc.*`, `typing`, `call.*` | `signal.Forward` (Redis presence/org check, node lookup), block-list HTTP call (2 s per cache miss), `CallInviteAllowed` | seconds |

The writer's ping waits `pingTimeout` (10 s) for a pong that only `Read` can consume, so a read loop stuck longer than that closed a healthy socket — which reconnected into another hello against the same slow dependency.

A fourth, not named in the audit: **connection setup was blocked too.** `serveConn` registered presence (three Redis calls per organisation, no timeout) *before* it started either loop, so on a slow Redis a new connection was neither read nor pinged until registration finished.

I did not reproduce the old failure against the old binary; the above is from the code and the library's documented behaviour. The new tests demonstrate the corrected behaviour.

### 1.2 Changes

* `readLoop` now only reads, validates and **routes** (`frames.go`, `dispatchFrame`). `ping` and `message.ack` are in-memory enqueues and run inline. `hello`, `auth.renew` and the rtc/typing/call relay frames go to a **per-connection `frameWorker`** that runs them **one at a time, in arrival order**.
* The worker holds **no goroutine while idle** (the first queued frame starts one; it exits when the queue drains), so the per-socket cost is zero except while a slow frame is actually in progress. One goroutine per connection at most.
* Every frame runs under its own deadline (`frameTimeout`: hello 30 s, renew 8 s, others 5 s) derived from the connection context, so closing the socket cancels the dependency calls. Hello's two Redis steps additionally have their own 5 s bound (`helloStepTimeout`). A handler that outlives its deadline is counted (`ws_stage_errors_total{stage="frame_handler",kind="timeout"}`) and logged.
* Connect-time presence registration moved off the critical path (`registerPresence`, bounded to 8 s). Hello waits (≤ 5 s) for it before reading the presence snapshot so the snapshot still contains the caller.
* **Cleanup order is preserved**: on close the connection context is cancelled, then cleanup waits for the writer, then for the frame worker, then for the registration goroutine, *before* withdrawing presence — otherwise a renewal's `reconcilePresence` or a late registration could re-add what cleanup removes.
* A panic in a worker handler is recovered and logged (`safego.Guard`) and later frames still run.
* `ws_hello_duration_seconds` records how long a catch-up takes.

### 1.3 What was deliberately not made asynchronous / not changed

* Frames that must stay ordered **are** ordered: all slow frames share one worker, so a renewal is applied before the signalling frame behind it, and a hello finishes before later slow frames start. `ping` and `ack` run ahead of queued slow frames; this is safe because a pong carries no state and an ack uses only the user id, which a renewal can never change (identity mismatch closes the socket).
* **Replay-read failure behaviour is unchanged**: if Redis cannot be read during hello the socket stays up without `replay.done` (the client never advances its cursor on the missing burst, but a *later live* event can advance it past the gap). Closing instead would stop new connections during a Redis outage, contradicting Phase 2's live-first design; fixing it properly needs a `replay.failed` frame and client support. Deferred (§8).
* Hydrate failure still closes with "replay unavailable" (covered by an end-to-end test).

---

## 2. Control-frame limits (F-14)

### 2.1 Client behaviour inspected first

| Frame | What the shipped clients actually send | Source |
|---|---|---|
| `ping` (app-level) | one per 20 s | `WsClient.PING_INTERVAL_MS` |
| `hello` | one per socket, on open | `WsClient.onopen` (the only sender in the repo) |
| `message.ack` | flushed every 500 ms, one frame per conversation bucket, ≤ 32 ids | `WsClient.ACK_FLUSH_MS/ACK_MAX_BATCH`; a replay across many conversations legitimately sends dozens at once |
| `auth.renew` | only in reply to the server's request (≤ 3 per token lifetime, ≥ 20 s apart), one retry after a refusal | Phase 1 protocol |

### 2.2 Limits (all in `frames.go`; token buckets, per connection, deterministic clock in tests)

| Control | Limit | Rationale |
|---|---|---|
| All frames | 250/s sustained, burst 500 — checked **before parsing** | above the existing 200/s rtc budget; makes a flood cheap to refuse |
| `ping` | burst 5, 0.5/s; ≤ 256 B | clients send 0.05/s |
| `hello` | one in flight; a repeat inside 10 s is refused; ≤ 512 B | clients send exactly one |
| `message.ack` | burst 200, 50/s; ≤ 8 KiB; ids ≤ 64 per frame (existing cap) and ≤ 64 bytes each | covers a catch-up across many conversations |
| `auth.renew` | one in flight; burst 3, 1 per 10 s; ≤ 16 KiB (a token carries the membership list) | gateway asks ≤ 3×/lifetime |
| rtc/typing/call | unchanged 200/s limiter (per handler); queue bounds below | existing convention |
| Worker queue | 32 frames **and** 256 KiB per connection; when full the frame is shed (counted) and **not** held against the client | bytes matter: one queued SDP can be 32 KiB |
| Violations | each refused frame (malformed, binary, oversize, rate-limited, duplicate) spends one of a budget of 50 refilling at 2/s; empty → close **1008 "rate limit exceeded"** | a flood is gone in a fraction of a second; one bad frame every couple of seconds is forgiven indefinitely |
| **Per user, across connections** | hello burst 6, then 1 per 5 s, shared by all of a user's sockets (bounded map, 50 000 users); over budget → that socket is closed **1013** | a per-connection limit alone is bypassed by cycling connections; this ties hello to the user, on top of the existing `WS_MAX_CONNS_PER_USER` and node cap. 1013 is the existing "try again later" signal, so Phase 2's client backoff applies |

Refusals are counted in `ws_frames_rejected_total{reason}` and `ws_frame_abuse_closes_total`. Unknown frame types (`subscribe` from older clients) are still ignored, not penalised.

### 2.3 Changes to existing tests (disclosed)

* `hijack_smallbuf_test.go` used an 8 KB-padded **ping** to exercise large-frame buffering; a ping is now capped at 256 B, so both tests use an equally large `auth.renew` (answered with `auth.renew_failed`) instead. The buffering property they test is unchanged.
* `renew_test.go` sent four renewals in a few milliseconds; renewals are now limited to a burst of three, so it sends three (the limit has its own tests).

---

## 3. Presence fan-out (F-10)

### 3.1 Cost per transition, traced

`serveConn` → `AddOrgPresence`/`RemoveOrgPresenceIfLast` (O(1) Redis, already transition-deduplicated per org, so extra devices never broadcast) → `presence.Online/Offline` → **`OnlineUserIDs(org)`** (a reap write plus a range read over the whole online set, O(N)) → `push.Fanout.Deliver` (one pipelined node lookup per recipient when other gateways exist; none on a single node) → **one frame per online member**. A hello additionally did its own `OnlineUserIDs` and encoded an O(N) snapshot.

So a transition cost one full-set read plus N frames, and K transitions in the same org (a deploy, a morning rush) cost K full-set reads. The N frames per transition are the product; the repeated reads are overhead.

### 3.2 Changes

* **Per-org coalescing** (`presence/batch.go`, window `WS_PRESENCE_BATCH_MS`, default 200 ms): transitions are gathered per org and delivered with **one** read of the online set; a user's transitions inside the window collapse to the **final** state (never dropped — a recipient may have seen the earlier one). Deliveries are serialised per org (while one is running, new transitions wait for the next batch), so batches cannot overtake each other and reorder a user's events; there is at most one timer and one delivery per org. A batch of 5 000 is flushed at once; idle orgs hold no state.
* **Shared snapshot read** (`presence/snapshot.go`, `WS_PRESENCE_SNAPSHOT_TTL_MS`, default 300 ms): concurrent hellos for an org share one in-flight read and reuse the result briefly. Any local transition **invalidates** the org, and a read begun before an invalidation is never cached. The frame itself — with its own `eventId` — is rebuilt per hello, because the client dedupes on `eventId` and would discard a reused one. Errors are not cached; waiters honour their own context; at most 1 024 orgs are held.
* Shutdown: `BeginShutdown` now runs Phase 2's pending offline decisions **and then stops the batcher**, which delivers everything queued and makes later transitions immediate.
* **Phase 2's offline grace is untouched** (`offlineGrace`), and the batching sits after it: a flap that the grace suppresses never reaches the batcher.
* A `presence.online` is still echoed to its subject (their hello snapshot may precede their own registration).

### 3.3 Multi-device and concurrency correctness

Unchanged mechanism, now covered end to end: the per-connection entry is withdrawn at close, and `RemoveOrgPresenceIfLast` is an atomic check-and-remove over the user's *remaining* connections, so a user with another device is never marked offline. The new tests drive real sockets, real Redis, the real batcher and grace (§7).

### 3.4 Not changed

The **N frames per transition** and the **O(N) snapshot per hello** remain. Removing them needs a protocol change — a batched `presence.batch` frame or subscription-scoped presence — plus client support in web, desktop and mobile; I did not introduce a new protocol or data store without a demonstrated need. The cost reduction here is in Redis reads (K → 1 per window; hello reads N → ~1 per 300 ms), not in frames.

---

## 4. Broadcast delivery scalability (F-12)

Phase 2 already moved live delivery ahead of Redis and pipelined the outbox write per 500 recipients. What was still serial:

| Stage | Before | Now | Must stay ordered? |
|---|---|---|---|
| Kafka fetch → decode → live push | one goroutine | unchanged | **yes** — log order is the live order |
| Outbox write of event *n* vs fetch/push of *n+1* | the consume loop **waited** for each write (≥ 1 Redis round trip per event, capping throughput and delaying every later event's push) | bounded pool of **8 writers**; the loop hands off and continues | no — ZADD is scored by `occurredAt`; only the *commit* needs log order, which the watermark provides |
| Chunks of one large audience | sequential | **4 at a time** | no |
| A failing chunk | retried whole, together with every healthy recipient in it | repeats only the failed chunks; from the second deferred attempt, if the store is demonstrably taking writes, a failed chunk is **bisected** until only the unwritable recipient is owed | n/a |

Back-pressure and bounds: ≤ 8 events being written, ≤ 64 waiting for a writer (a full queue blocks the hand-off), ≤ 4 chunks in flight per event (so ≤ 32 concurrent pipelines), ≤ 5 000 uncommittable records (Phase 2), the ordered persister unchanged. During a real outage no splitting happens (it would multiply failing requests); the "store is down" flag now needs a failure with **no successful write in the last 3 s**, so one unwritable key no longer sends every later event to the slow ordered path.

Preserved: the commit watermark and monotonic commits; at-least-once (a re-read record is re-pushed and re-written; clients dedupe on `eventId`); the durable outbox; recovery re-push to recipients without a socket. **No exactly-once claim.** A slow *recipient* cannot stall anyone: `hub.Fanout` never blocks (a full buffer sheds that socket).

**Measured** (`BenchmarkPersistPipeline`, fake store, 2 ms per Redis write): one writer with no queue (the previous behaviour) **2.32 ms/event ≈ 430 events/s**; the shipped pool **0.30 ms/event ≈ 3 350 events/s** — about 7.8×. This is a synthetic ceiling for the write stage, not an end-to-end production figure.

Per-partition consumer goroutines were **not** implemented: with the pool and watermark the consume loop is no longer the bottleneck, and splitting it would multiply the offset bookkeeping for no demonstrated need.

---

## 5. Routed delivery path (`delivery-svc`) — reviewed separately

Not deployed in production (`WS_FANOUT_MODE` unset; `delivery-svc` is compose profile `routed`). I did not enable it or touch any group or offset.

| | Broadcast (production) | Routed (`delivery-svc`) |
|---|---|---|
| Consumer group | per-gateway, stable id (Phase 1 prerequisite) | one shared group `delivery-svc`; replicas split partitions |
| Order of work | **live push first**, outbox write second (Phase 2) | **outbox first**, then routing lookup, then push — the push needs the Redis routing table anyway, so "live before Redis" has no meaning here |
| Retry on a Redis error | per-event, in the background persister; later events continue | `deliver()` retries the whole event **forever on the consumer goroutine** — a Redis outage stalls every partition of that replica (shared failure domain) |
| Commit | in-order watermark | one record at a time |
| Waiting for pushes | n/a (local) | `pushAll` **waited** for every node's HTTP push (client timeout 5 s) before the next event |
| Large audience write | pipelined chunks (Phase 2/3) | **one pipeline for the whole audience** (a 20 000-member channel = 60 000 commands) |
| Observability | Phases 2–3 | none of event age, delivery latency or stage errors |

**Implemented** (all inside `internal/router` and `cmd/delivery-svc`, no routing config change):

1. Outbox write in **bounded parallel chunks** (500 per pipeline, 4 at a time); every chunk is attempted and the first error fails the event (idempotent, so the retry is safe).
2. **Asynchronous per-node push** (`asyncpush.go`, `Router.WithAsyncPush`, enabled in `delivery-svc`'s `main`; `router.New` alone keeps the old synchronous behaviour): bounded queue per node (128 batches), one worker per node with traffic (≤ 256, retiring after 30 s idle), pushes to one node stay **in event order**, a full queue or a shut-down router **sheds and counts** (`ws_push_shed_total`; the deliveries are already in the outbox), failed pushes still evict the cached node address. A slow pod can now only delay and then shed *its own* pushes instead of holding up the consumer.
3. Metrics parity: `ws_fanout_event_age_seconds`, `ws_fanout_delivery_latency_seconds` (producer stamp → handed to the push stage), stage errors for fetch/persist/commit/push; alert `WSGatewayPushShed`.

**Not implemented (blockers / decisions):** the unbounded retry on the consumer goroutine and the per-record commit. Fixing them means porting Phase 2's tracker/persister to the routed consumer. That is a larger change to an undeployed path whose live-first premise does not apply (routing needs Redis); I recommend doing it when routed mode is scheduled for rollout, together with its own load test.

---

## 6. Files changed

**New** (`services/ws-gateway/internal/…`): `server/frames.go`, `server/ratelimit.go`, `presence/batch.go`, `presence/snapshot.go`, `router/asyncpush.go`; tests `server/frames_test.go`, `server/frames_e2e_test.go`, `server/presence_devices_test.go`, `presence/batch_test.go`, `presence/snapshot_test.go`, `router/async_test.go`.

**Modified:** `server/conn.go` (dispatch, `runFrame`, hello bounds, async presence registration, cleanup order, close codes), `server/server.go` (hello budget), `presence/presence.go` (batching, snapshot, options), `fanout/fanout.go` (writer pool, chunk parallelism, bisection, health flag), `fanout/fanout_test.go`, `router/router.go`, `router/consumer.go`, `metrics/metrics.go`, `config/config.go`, `cmd/ws-gateway/main.go`, `cmd/delivery-svc/main.go`; tests `server/hijack_smallbuf_test.go`, `server/renew_test.go`; `infra/observability/prometheus/rules/gateway.yml`, `docs/OBSERVABILITY-ALERTS.md`, `.env.prod.example`.

---

## 7. Verification actually run

One consolidated pass after all implementation was finished (scratch Redis 7.4 on a loopback port; removed afterwards).

| Check | Result |
|---|---|
| `go vet ./...`, `gofmt -l` (ws-gateway) | clean; only the pre-existing, untouched `internal/signal/signal.go` is listed |
| `go test ./... -count=1` | **all packages pass** |
| `go test -race -count=1 ./...` | **all pass** |
| `-race -count=5` on `fanout`, `presence`, `router` | pass |
| `promtool check rules` (prom/prometheus:v3.1.0) | gateway.yml 27 rules, eventpipeline.yml 13, SUCCESS |
| Real-binary smoke | `ws-gateway` starts against Redis with the new metrics registered (`ws_frames_rejected_total`, `ws_hello_duration_seconds`, `ws_presence_*`, `ws_push_shed_total`, stage counters); `delivery-svc` without a signing key still refuses to start (Phase 2) |

Coverage by requirement:

* **Read loop / slow dependencies (real websocket, real Redis):** a stuck hydrate leaves the connection answering pings in < 1 s and a client close is noticed in < 2 s with the hello cancelled; Redis delayed 4 s from the first byte (registration *and* replay stalled) → `ready` and `pong` still prompt, replay read abandoned at its own 1 s bound, no `replay.done`, connection kept; failing hydrate still closes for retry; closing during a pending hello leaks no goroutines (6 cycles vs warmed baseline). Worker: arrival order with a stuck handler, bounded frames and bytes, cancellation discards pending work and clears the duplicate guard, no idle goroutine, panic isolation.
* **Rate limits (deterministic clock):** ten simulated minutes of normal client behaviour with nothing refused; ping/ack burst-then-refill; per-type size ceilings; repeated hello runs once and a later re-sync is allowed; renewal single-flight, burst, and a protocol-conforming 20 s cadence never limited; malformed/binary refused; sustained garbage closes with 1008 (also over the wire); a trickle of bad frames (one every 2 s for ~17 minutes) never closes; a flood is refused before parsing and ends in a close; per-user hello budget across eight connections closes the excess with 1013, spares another user, refills; bounded map; token-bucket arithmetic.
* **Presence:** batcher — one delivery per window with latest-wins, flap ending offline still announced, org independence, serialised ordered deliveries, size-triggered flush, stop flushes, zero window = old behaviour, idle state released, 8-goroutine hammer ending in the final state with no overlap (`-race`); snapshot cache — 50 simultaneous hellos → 1 read, TTL, invalidation, in-flight read not cached after invalidation, errors not cached, waiter's own deadline, zero TTL, bound. End to end — two devices (only the last close goes offline), reconnect within grace (nothing sent), expiry (offline exactly once), six goroutines connecting/closing concurrently (ends offline with alternating events, no duplicates), shutdown settles a pending offline immediately, hello snapshot includes the caller and has a fresh `eventId`.
* **Broadcast:** writes overlap (160 events × 20 ms writes finish in under a third of the serial time; concurrency within bounds); live order equals log order when writes finish in reverse; 10 000-recipient audience written in concurrent bounded chunks; one bad recipient no longer keeps 999 others out of the outbox (bisection) and commit is held until it is fixed; no bisection during an outage; resumed per-chunk retries; plus all Phase 2 outage/watermark/back-pressure/shutdown/duplicate tests.
* **Routed:** bounded parallel chunks, a failing chunk fails the event but every chunk is attempted and nothing is pushed; a stuck node does not delay routing or other nodes (10 events routed in < 1 s while one node never answers); per-node order; full queue sheds and counts without blocking; failed push forgets the address; shutdown refuses new work; idle workers retire and respawn with enqueue racing retirement.

### Not run, and why

* **A real Kafka broker** and **a real Redis outage against the gateway binary** (fakes drive the consumer).
* **Load / soak testing** (thousands of sockets, a real restart storm): not done, so the presence and hello savings are demonstrated by counting reads in tests, not measured at scale.
* **Real clients** (web, packaged Electron, mobile) against the new limits; the limits were derived from reading `WsClient` and tested with synthetic frames, not with a browser.
* **`docker build`**; **messaging-svc and JS suites** (untouched this phase; Phase 2's results stand).
* No before/after reproduction of the old read-loop freeze on the old binary (see §1.1).

---

## 8. Unresolved risks, prerequisites and deferred findings

**Deployment prerequisites** — none are new migrations or secrets.

* Optional env (defaults are safe): `WS_PRESENCE_BATCH_MS=200`, `WS_PRESENCE_SNAPSHOT_TTL_MS=300` (set `0` to disable either).
* **Phase 1's blocker still applies:** set `WS_BROADCAST_GROUP_ID` to the live consumer group before the first rollout of this gateway image.
* Reload Prometheus for the new alerts (F-08).
* Visible behaviour: a person is shown offline up to 5 s (grace) + 0.2 s (batch) after their last socket closes; abusive clients now get close 1008, and a user cycling connections to repeat hello gets 1013.

**Risks**

* The frame limits were set from reading the shipped client, not from production traffic. If a client build I did not find sends a burst above them, the symptoms are `ws_frames_rejected_total{reason="rate_limited"}` and, only if sustained, `ws_frame_abuse_closes_total`; the constants are in one block of `frames.go`.
* Shed frames (`queue_full`) include relay frames such as ICE candidates; this only happens when a dependency is slow enough to back up 32 frames, and is alerted (`WSGatewayFramesShedBehindSlowDependency`).
* The shared snapshot can be up to 300 ms older than Redis for changes made on **another node**; local changes invalidate it at once. A client given a slightly old set is corrected by the events it receives after registering and its 20 s poll.
* A recipient whose outbox write can never succeed still holds the commit point (Phase 2 limit); bisection only ensures it holds back nobody else's durability.
* Presence frames remain O(N) per transition and O(N) bytes per hello.

**Deferred**

| Item | Why |
|---|---|
| Replay-read failure leaving the socket up without `replay.done` | needs a `replay.failed` frame + client handling |
| Batched / subscription-scoped presence frames | protocol change across web, desktop, mobile |
| Routed consumer: unbounded retry and per-record commit | port of the Phase 2 tracker; wait until routed mode is scheduled |
| F-07 gateway group migration | excluded by instruction; needs the offset-preserving plan |
| Per-partition consumer goroutines | not needed after the writer pool; revisit only with load-test evidence |
| F-15 (call connectivity/TURN), F-19–F-26 | out of scope |
