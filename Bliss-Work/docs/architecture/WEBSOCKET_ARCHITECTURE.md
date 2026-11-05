# WebSocket and real-time architecture

**Purpose.** How BlissWork delivers events to connected clients (chat, presence, task/notification pushes, call signalling): components, the path one message takes, connection lifecycle, delivery guarantees, what was
found wrong in the 2026-10-23 audit and what has been done about it, and what remains.
**Scope.** ws-gateway, the messaging-svc outbox, Kafka fan-out, Redis replay, and the client (`WsClient`, desktop utility process). LiveKit media is covered only where it touches signalling. Redis sizing is in
[`REDIS_AND_SCALABILITY.md`](REDIS_AND_SCALABILITY.md); authentication of the socket in [`AUTHENTICATION_AND_SESSION_MANAGEMENT.md`](AUTHENTICATION_AND_SESSION_MANAGEMENT.md).
**Last verified:** 2026-11-05 (deployment facts) / 2026-11-04 (the rest). The architecture, register and test plan are carried from the 2026-10-23 audit, phase reports and consolidated review (HEAD `20f6311` at the time; **the remediation was committed afterwards** — ws-gateway commits through 2026-10-30, messaging migrations `0042`/`0043`
on 2026-10-23). **Production was queried read-only on 2026-11-05** (see `../operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` §5.1): this remediation is committed at `99244974` and has been **running in production since 2026-11-03**, but the new alerts are not loaded (Prometheus not reloaded since 2026-09-29). Spot-checked in the tree: `ws-origin.ts` (F-01), server `token.refresh.required`/`auth.renewed` (`internal/server/renew.go`, F-02),
migrations `0041`–`0043`, `ws.fanout.parked.v1` in `infra/kafka/create-topics.sh`, signed push (`internal/push/svcjwt.go`, F-16), `redrive-dead-letters` in the messaging-svc image.

## 1. Current implementation

### 1.1 Components (as audited; fan-out mode actually running: `WS_FANOUT_MODE=broadcast`, one gateway)

```mermaid
flowchart LR
  subgraph Clients
    WEB[Web SPA<br/>WsClient.ts]
    DESK[Electron desktop<br/>utilityProcess + Node ws]
    MOB[Mobile RN<br/>unverified]
  end

  subgraph Edge["Caddy + Coraza WAF (HTTP/1.1 only)"]
    CADDY[Caddy :443]
  end

  subgraph Core["Single Docker host (8 vCPU / 23 GiB), prod + dev stacks co-resident"]
    GW[ws-gateway ×1<br/>Go, broadcast fan-out]
    MSG[messaging-svc ×2<br/>Go, outbox: LISTEN/NOTIFY wake + safety poll]
    AUTH[auth-svc ×2<br/>JWT 300 s]
    TASK[task-svc ×2 / notification-svc ×2 / sticky-svc ×2 / ...]
    PG[(PostgreSQL 17<br/>outbox tables)]
    KAFKA[(Kafka ×1 broker, RF=1<br/>12 partitions/topic)]
    REDIS[(Redis ×1, noeviction 2 GiB<br/>replay ZSET + presence + node registry)]
    LK[LiveKit SFU ×1<br/>host network]
    TURN[coturn<br/>host network, no TLS]
  end

  WEB -- "wss /ws?token=JWT" --> CADDY --> GW
  DESK -- "wss, NO Origin header" --> CADDY
  WEB -- "REST /api/*" --> CADDY --> MSG
  CADDY --> AUTH & TASK
  MSG -- "tx: row + outbox row" --> PG
  MSG -- "publish, acks=all" --> KAFKA
  TASK -- "own outbox" --> KAFKA
  KAFKA -- "5 topics, group per container" --> GW
  GW -- "ZADD outbox:user:* then hub.Fanout" --> REDIS
  GW -- "message.ack → POST /internal/messages/delivered" --> MSG
  GW -- "JWKS" --> AUTH
  WEB -- "livekit-client wss /livekit" --> CADDY --> LK
  LK -- "webhooks via public URL" --> CADDY
  MSG -- "mint room token" --> LK
  TURN -.-> |"legacy P2P only (no caller)"| WEB
```

| Component | Purpose | Failure mode |
|---|---|---|
| **ws-gateway** (Go) | WS upgrade/auth, hub of sockets, Kafka→socket fan-out, replay, presence, RTC/typing/call-frame relay, TURN credential minting, delivery-ack batching | single instance: restart drops every socket (clients reconnect in ≈1 s) |
| **messaging-svc** (Go, ×2) | messages, channels, calls, receipts; transactional outbox producer | outbox publication latency; retry policy (F-06/F-17) |
| **auth-svc** | JWT (EdDSA, 300 s), JWKS, sessions, revocation events | token TTL drives socket lifetime |
| **Kafka** | event bus; one broker, RF = 1, 12 partitions per topic; ws-gateway consumer group per container unless `WS_BROADCAST_GROUP_ID` is set | no HA; a broker restart pauses everything |
| **Redis** | replay ZSET, presence ZSETs, node registry; `noeviction` 2 GiB | write failure must not stall live delivery (F-09, fixed) |
| **LiveKit SFU** | media for every call type; webhooks to messaging-svc | single node; the legacy P2P call stack (`useCall.tsx`, `call.invite` + `rtc.*`) is still mounted but has no caller of `invite(` |
| **Caddy + Coraza WAF** | TLS, routing, WAF; HTTP/1.1 only | upgrade/reload semantics unverified |
| **Desktop** | `ws-process.ts` owns the only socket (utility process, Node `ws`); renderer gets events over IPC | needs an allowed `Origin` (F-01) |

`delivery-svc` (routed fan-out) exists in compose behind `profiles: [routed]` and is **not running**. Routed mode must stay off until the conditions in §4 hold.

### 1.2 One chat message

```mermaid
sequenceDiagram
  autonumber
  participant S as Sender client
  participant M as messaging-svc
  participant P as Postgres
  participant K as Kafka
  participant G as ws-gateway
  participant R as Redis
  participant C as Recipient client

  S->>M: POST message (clientMsgId = idempotency key)
  M->>P: BEGIN; lock conv; seq_counter+1; encrypt body (cached DEK);<br/>INSERT messages; INSERT outbox (same tx); COMMIT
  M-->>S: 2xx (only after commit)
  Note over M,K: outbox publisher wakes on commit (LISTEN/NOTIFY, migration 0042; was a fixed 500 ms tick, F-03)<br/>SELECT … FOR UPDATE SKIP LOCKED, WriteMessages(acks=all), UPDATE published_at
  M->>K: batch publish (key = conversationId)
  K->>G: fetch (group = ws-gateway-<container-id>)
  loop each recipient, sequentially (F-12)
    G->>R: ZADD outbox:user:<id> (compact ref for message.created) + trim + EXPIRE
    G->>C: hub.Fanout → 64-slot channel → writeLoop → WS frame
  end
  G->>K: commit offset (only after all outbox writes OK)
  C->>G: message.ack (client batches 500 ms)
  G->>M: POST /internal/messages/delivered (gateway batches 500 ms)
  M->>P: delivery row + outbox MessageDelivered → Kafka → sender
```

Semantics: **at-least-once with idempotent consumers, not exactly-once.** Duplicates (outbox re-publish after a failed commit, Kafka redelivery, gateway retries) are absorbed by `eventId` dedupe (client LRU 2048, idempotent `ZADD`). Per-conversation order via the Kafka key; no global order.

### 1.3 Connection lifecycle

| Topic | Behaviour |
|---|---|
| Handshake | Origin check, then JWT (`?token=` or `Authorization`), then `websocket.Accept` with the library check disabled (policy in `isAllowedOrigin`). Exact scheme+host match to `WEB_ORIGIN`; `file://`, `app://`, `null` allowed; **empty Origin rejected (fail closed)** |
| Token lifetime | access TTL 300 s; verified at handshake and on every 20 s ping tick (close 1008 "token expired"). **Renewal is now server-initiated**: `token.refresh.required` shortly before expiry, client answers `auth.renew`, server replies `auth.renewed`; a renewal that would shorten the session or change user/session is refused |
| Heartbeat | server ping 20 s / 10 s timeout; client app-level ping 20 s / 10 s; presence beat 45 s, stale after 120 s |
| Reconnect (`WsClient`) | equal-jitter exponential backoff (0.5–1 s … capped 30 s); the attempt counter resets only after a socket has stayed up **30 s** (a gateway that accepts and then closes is never redialled at step 1); 10 s connect timeout; one reconnect chain at a time; `connect()` during a wait cancels the wait |
| After reconnect | `hello` with a cursor → replay (`replay.done {truncated}`) → `watchReconnectResync` invalidates the pushed query roots after `1 s + random·4 s` (cancelled by a drop; ≥ 10 s apart) |
| Limits | per-user socket cap 20; node cap (code default 50 000; 12 000 in the prod env); 64-slot send buffer, full ⇒ close and replay; control frames are token-bucketed with size caps and a per-user hello budget (`ws_frames_rejected_total`) |
| Cleanup | `serveConn` waits for `writeLoop` (≤ 5 s) before withdrawing presence; a transient close does not broadcast offline→online (server presence grace) |
| Session revocation | `session.revoked` (auth-svc) is consumed by the hub, which closes that session's sockets |
| Rolling deploy | not possible with one gateway: every deploy reconnects all sockets |

### 1.4 Delivery, persistence and recovery

Live-first: the consumer pushes to local sockets, **then** persists to the Redis replay outbox with a commit watermark and deferral (F-09), so a Redis outage no longer stalls live delivery. The Kafka offset is committed only after the work is
durable. Replay holds at most `maxReplayHard` = 100 events for 24 h per user; older events are recovered over REST (`reconnectResync`). Compact reference records and hydration are described in `REDIS_AND_SCALABILITY.md` §1.4.
Poison events: the task-inbox projector retries a bounded number of times, then writes an **encrypted dead letter** (`consumer_dead_letters`, migration `0041`); `redrive-dead-letters` re-drives or resolves them. A gateway fan-out record that cannot be persisted is **parked** on `ws.fanout.parked.v1` (retained 7 days — the same plaintext data as the outbox, F-24).

| Failure | Recipient sees | Eventually delivered |
|---|---|---|
| Kafka down (HEAD) | delayed | yes (outbox retains; no quarantine) |
| Permanent non-size publish failure (e.g. topic absent) | per-topic retry; boot-time topic check + alert (F-17) | after the cause is fixed |
| Redis down / OOM | live push continues; replay copy deferred | yes after Redis returns |
| Gateway restart (existing group) | socket drops, reconnect ≈ 1 s, replay + resync | yes, duplicates absorbed |
| Gateway restart (**new** group) | the changeover window is skipped and never reaches the replay outbox | REST resync recovers lists, **not** toasts/rings — see F-07 |
| Recipient offline | replay on connect (≤ 100 events / 24 h), then REST | yes |
| Outbox `COMMIT` fails after Kafka accepted | normal | yes, **duplicate** (deduped) |

### 1.5 Internal push trust (F-16)

`POST /internal/push` delivers an arbitrary payload to a user's sockets. It now requires a **signed, body-bound, single-use, role-scoped Ed25519 JWT** in addition to the shared service secret; the legacy "secret + self-asserted `X-Internal-Caller` header" path is **off by default**. Production has no legitimate push caller today
(broadcast mode, no node registration, `delivery-svc` not running). Known limits: no compose scaffolding for per-service seeds; recipient authorisation is a documented limitation; the replay guard is per node.

### 1.6 Observability

Stage metrics added in the remediation: `messaging_outbox_{pending,oldest_pending_age_seconds,deferred,publish_latency_seconds,publish_failures_total}`, `messaging_consumer_{process_seconds,event_age_seconds,head_event_age_seconds,retries_total,quarantined_total}`,
`ws_fanout_{event_age_seconds,delivery_latency_seconds,persist_backlog,persist_oldest_age_seconds,persist_deferred_total,retries_total,outbox_writes_total}`, `messaging_delivery_ack_latency_seconds`, `ws_ack_post_duration_seconds`, `ws_stage_errors_total{stage,kind}`,
`ws_frames_rejected_total`, `ws_connections_shed_total`. Alert rules are in `infra/observability/prometheus/rules/{gateway,eventpipeline}.yml`. **Prometheus must be reloaded for new rules to take effect (F-08).** No client-side QoS or true end-to-end measurement exists.

### 1.7 Durable fan-out: lifecycle, parking and redrive *(implemented; committed at `99244974`; running in production since 2026-11-03, alerts not loaded — see §4)*

Merged on 2026-11-05 from the former `WEBSOCKET_PHASE4_REMEDIATION.md` §2–§3 (recover with `git show 8e2fe50a:Bliss-Work/docs/WEBSOCKET_PHASE4_REMEDIATION.md`).

```
Kafka fetch ─► tracker.Begin ─► prepare (recipients, payload, outbox bytes)
   └─► pushLive to local sockets          (no Redis involved)
   └─► writer pool: ≤2 quick tries (2 s)  ─ ok ─► commit (watermark)
            │ fail
            ▼
   Retrier job (own backoff, 4 workers, one attempt per job at a time)
      persist pending chunks; a failing chunk is narrowed to the users that failed
      ├─ all durable ─────────────────────────────► done ─► commit (watermark)
      ├─ policy says park these users ─► Kafka produce acks=all (`ws.fanout.parked.v1`)
      │        ├─ ok ─► users leave the owed set; empty ─► done ─► commit
      │        └─ error ─► stays owed, offset held, ws_fanout_park_failures_total
      └─ otherwise retry later (capped, jittered backoff)
```

The commit watermark releases a partition's offset only across the leading run of finished records; a record is finished only when every recipient is in Redis **or** in an acked parked record. A crash before the park ack re-reads and redoes it; between park ack and commit it is parked again (a duplicate, harmless to redrive).

| Failure | Retried? | Parked? | Operator action |
|---|---|---|---|
| Timeout, connection error, LOADING, READONLY, CLUSTERDOWN, MOVED, OOM, BUSY, NOAUTH … (anything that is not a key/command refusal) | yes, indefinitely while Redis is generally down | **no** — nothing parks during a general outage; Kafka retains the records | restore Redis |
| Same, but Redis is demonstrably serving other writes *now* (the latest attempt landed something, or any write landed in the last 3 s) | yes | yes, after `WS_FANOUT_PARK_AFTER_S` (reason `timeout`) — for example one dead cluster shard | redrive after repair |
| Redis refuses the write for that key (`WRONGTYPE`, other `ERR`) | until that recipient has been refused 3 times in a row | yes (reason `rejected`) | fix the key, then redrive |
| Parked-topic produce fails | yes | — | create the topic / fix Kafka (`WSGatewayParkFailing`) |
| Payload too large to park (`ErrTooLarge`, ~900 KiB) | n/a | no | stays owed; not seen in practice |

Every write is the same idempotent `ZADD` (same member and score), so retrying is safe; the only exits from "owed" are a successful Redis write or a successful acks=all parked record. **Guarantees:** live push is in log order on the consume goroutine before any Redis work; outbox write order is irrelevant (scored by `occurredAt`); commit order is per partition and watermark-gated; delivery is **at-least-once** (duplicates reach sockets after a restart or a redrive plus reconnect; clients dedupe on `eventId`) — there is no exactly-once claim. The group id, offsets and F-07 behaviour are untouched; `outbox-redrive` and `KafkaSource` read the parked topic by partition with no group and cannot create or move one; the gateway never subscribes to the parked topic.

**Operations.** `cmd/outbox-redrive` (third binary in the image): dry run by default, `-apply`, `-max N`; it replays every parked record idempotently, skips records older than the 24 h outbox TTL, counts undecodable records, never deletes or commits anything, and exits non-zero if any write failed (run it again). Redriving after the user already has > 100 newer events trims the redriven (oldest) entry at once; clients then see `replay.done{truncated}` and resync. A redriven entry is visible to recipients who have **not yet reconnected past its score**; a recipient who reconnected meanwhile gets their state from the REST resync, but a toast for that event is gone (the alert text says so). The parked topic retains 7 days; only the last 24 h is redrivable. Parked records carry source topic/partition/offset, `eventId`, type, score, the exact outbox bytes, owed recipients, reason and attempts — not the Redis error text (the gateway log has it, keyed by `eventId`). Settings: `WS_FANOUT_PARK_TOPIC` (empty disables parking, logs a WARN at start, exports `ws_fanout_parking_enabled 0`, raises `WSGatewayParkingDisabled`), `WS_FANOUT_PARK_AFTER_S`; six alerts in `gateway.yml`; a `delivery-svc` scrape job in `prometheus.yml` (DNS discovery; no targets while routed mode is off). With parking enabled the gateway and `delivery-svc` **refuse to start** if the broker answers that the topic does not exist (an unreachable broker only warns).

### 1.8 Replay failure protocol

Merged from the former `WEBSOCKET_PHASE4_REMEDIATION.md` §5. Success is unchanged: `ready`, `presence.snapshot`, events…, `replay.done{truncated}`. Failure is sent **only** to a client whose `hello` listed `"caps":["replay.failed"]`: `{"type":"replay.failed","reason":"unavailable","retryable":true,"retryAfterMs":11840}`.

| reason | meaning | retryable | client behaviour |
|---|---|---|---|
| `unavailable` | Redis read or message hydration failed or timed out; nothing from this attempt was delivered | yes; `retryAfterMs` jittered and ≥ the 10 s hello minimum | resend `hello` after the wait; ≤ 2 retries |
| `too_soon` | `hello` repeated inside the 10 s minimum | yes | same |
| `auth` | token expired when the hello ran | no | reconnect with a fresh token |
| `bad_request` | cursor negative or > 1 h ahead of the gateway clock | no | drop cursor (and host hint), one fresh `hello` |
| unknown (newer gateway) | parses (reason is a string) | per `retryable` | retry or give up |

Every exit from a hello other than `replay.done` or an explicit failure (including the hello's own 30 s deadline, a full frame queue and a repeated hello) is reported to a capable client; silence is reserved for a closed socket. After the retry budget — or a non-retryable failure — the client **closes the socket**, which hands over to the existing reconnect (backoff is not reset by a socket whose catch-up failed), a fresh hello from the same cursor, and the REST resync of every pushed query. Only `type`, `reason`, `retryable`, `retryAfterMs` reach the client. Partial replays cannot occur (hydration is all-or-nothing before any event is delivered; a socket lost mid-burst has delivered a prefix of an oldest-first stream). A retry reuses **the cursor of the original hello**; repeated events are absorbed by the client's `eventId` LRU. *Compatibility:* capability negotiation rather than a version bump — an old client against a new gateway sees no new frame and no new close (a failed hydrate still closes the socket, now with 1013 instead of 1008; a failed Redis read still leaves it open without `replay.done`, counted by `ws_replay_outcomes_total{outcome="unavailable"}`). Closing legacy clients on a Redis read failure was implemented first and **removed after review**: deployed clients reset their backoff on every open, so a Redis blip would have become a fleet-wide redial loop. Legacy clients therefore keep the original silent-gap exposure until updated.

### 1.9 Control-frame limits and the routed delivery path

Merged from the former `WEBSOCKET_PHASE3_REMEDIATION.md` §2 and §5. **Limits** (`frames.go`; token buckets per connection): all frames 250/s sustained, burst 500, checked **before parsing**; `ping` burst 5 at 0.5/s, ≤ 256 B; `hello` one in flight, a repeat inside 10 s refused, ≤ 512 B; `message.ack` burst 200 at 50/s, ≤ 8 KiB, ≤ 64 ids of ≤ 64 bytes; `auth.renew` one in flight, burst 3, 1 per 10 s, ≤ 16 KiB; rtc/typing/call keep the 200/s limiter; the worker queue holds 32 frames **and** 256 KiB per connection and sheds (counted, not held against the client); each refused frame spends one of a budget of 50 refilling at 2/s, and an empty budget closes **1008 "rate limit exceeded"**; per user across connections, `hello` burst 6 then 1 per 5 s, over budget closes that socket **1013**. The limits were set from reading the shipped client, not from production traffic: if an unfound client build bursts above them the symptom is `ws_frames_rejected_total{reason="rate_limited"}` and, if sustained, `ws_frame_abuse_closes_total`. Shed relay frames (ICE candidates) are alerted (`WSGatewayFramesShedBehindSlowDependency`). Presence snapshots shared across hellos may be up to 300 ms older than Redis for changes made on another node (`WS_PRESENCE_BATCH_MS=200`, `WS_PRESENCE_SNAPSHOT_TTL_MS=300`; `0` disables).

**Routed path (`delivery-svc`, off in production; compose profile `routed`, `WS_FANOUT_MODE` unset in the gateway's environment, checked 2026-11-05):** it differs from broadcast mode in that it uses one shared group `delivery-svc` (replicas split partitions); it writes the **outbox first**, then the routing lookup, then pushes (the push needs the Redis routing table, so "live before Redis" has no meaning); `deliver()` retries the whole event **forever on the consumer goroutine** (a Redis outage stalls every partition of that replica); it commits one record at a time. Implemented there: outbox writes in bounded parallel chunks (500 per pipeline, 4 at a time), asynchronous per-node pushes (`asyncpush.go`, queue of 128 batches per node, one worker per node with traffic, ≤ 256, retiring after 30 s idle), and metrics parity (`ws_fanout_event_age_seconds`, `ws_fanout_delivery_latency_seconds`, stage errors, `WSGatewayPushShed`). **Not implemented / decisions:** the unbounded retry and per-record commit (needs the tracker/persister ported to the routed consumer — wait until routed mode is scheduled); throughput and reordering trade-offs during degradation; live pushes shed from a saturated node queue are recovered only by reconnect/resync (alerted).

## 2. Finding register (2026-10-23 audit → status in the tree after remediation)

Severity from the audit (P0–P3). "Fixed" means fixed **in the tree**; deployment is a separate fact (§4). Evidence for each row (file:line, 24 h runtime counts) is in the audit, recoverable with `git show` (see Related).

| ID | Sev | Finding | Status |
|---|---|---|---|
| F-01 | P0 | Non-browser clients (desktop utility-process `ws`) rejected at the handshake: empty `Origin` | **Fixed for rebuilt desktop** (`ws-origin.ts` supplies an allowed Origin; fail-closed rule kept). Old installs stay rejected; packaged-app smoke and **mobile Origin unverified** |
| F-02 | P1 | Every socket force-closed at token expiry (~5 min); renewal never initiated (455 of 513 disconnects in 24 h) | **Fixed** (server nudge + in-socket `auth.renew`) |
| F-03 | P1 | Outbox publisher on a fixed 500 ms tick (publish lag p50 159 / p95 425 ms) | **Fixed** (LISTEN/NOTIFY wake + safety poll, migration 0042); rolling-deploy lock behaviour needs rehearsal |
| F-04 | P1 | Task-inbox projector wedged by a permanently failing event | **Fixed** (bounded retry → encrypted dead letter). Vault 401/403/404 are treated as infrastructure (held, not parked) |
| F-05 | P1 | Single-host, single-instance real-time path shared with a dev stack | **Not addressed** (architecture/ops) |
| F-06 | P1 | Deployed outbox quarantined after ~600 failed drains (~5 min) | **Fixed in the tree**; deployment-dependent |
| F-07 | P2 | Event-loss window on every gateway recreate; a naive first rollout repeats it | **Intentionally unchanged — production blocker** until the rollout sets `WS_BROADCAST_GROUP_ID` to the live group and committed offsets are verified on all five topics; no seeding tool exists |
| F-08 | P2 | Running Prometheus uses a stale config; rate metrics for 2-replica services corrupted | **Prepared, not performed** (rules validated with `promtool`; reload is a deploy step) |
| F-09 | P2 | Live delivery coupled to Redis availability | **Fixed** (live-first, commit watermark, deferral) |
| F-10 | P2 | Presence cost O(online users in org) per transition/hello | **Partly** (Redis reads reduced; frames still O(N)); needs a protocol change |
| F-11 | P2 | Weak reconnect-storm shape | **Fixed** (equal-jitter, stable-socket reset) |
| F-12 | P2 | Serial persist-before-push fan-out | **Fixed** (writer pool, parallel chunks; 7.8× on a synthetic store only) |
| F-13 | P2 | `readLoop` blocks on dependency calls | **Fixed** (dispatch-only loop, per-connection worker); `auth.renew` shares the serial worker |
| F-14 | P2 | Unthrottled control frames | **Fixed** (token buckets, size caps, hello budget) — limits derived from the shipped client |
| F-15 | P2 | Call connectivity fallback / call-quality visibility | **Not addressed** (out of scope) |
| F-16 | P2 | Internal-push trust: shared secret in one merged env file, signing key unset | **Fixed in code** (§1.5) |
| F-17 | P2 | Retry-forever outbox head-of-line risk for non-size permanent failures | **Fixed** (per-topic retry, row backoff counts rejections, migration 0043). *The audit claimed this fixed earlier; the consolidated review found it was not for a missing topic* |
| F-18 | P2 | No end-to-end/per-stage latency, no outbox-age metric, no client QoS | **Largely addressed** (§1.6); no client QoS |
| F-19 | P3 | Shutdown close reason is "send buffer full" | **Not addressed** (shutdown behaviour improved) |
| F-20 | P3 | Self-ack | **Not addressed** |
| F-21 | — | Legacy P2P call stack still mounted | **Not addressed** (out of scope) |
| F-22 | P3 | `occurredAt` can invert against the cursor | **Not addressed** (structural); cursors > 1 h ahead of the gateway clock are rejected |
| F-23 | P3 | JWT in `?token=` query string | **Not addressed** |
| F-24 | P3 | Plaintext body in outbox/Kafka | **Not addressed; parked records extend exposure** (7 d) — compliance review |
| F-25 | — | Documentation drift | partly corrected |
| F-26 | — | Orphan consumer groups | runbook only; never deleted by this work |

Audit scorecard at the time (provisional, conservative, mostly "intent earns nothing"): **43 / 100** (range 35–52), medium confidence — messaging latency 6/20, connection lifecycle 4/10, delivery guarantees 8/15, calling 5/15, scalability 4/10, security/tenant isolation 7/10. It predates the fixes above and was not re-scored.

## 3. Proposed SLOs and verification plan (provisional — **not executed**)

All latency SLOs are client-observed (sender submit → recipient `onmessage`), connected recipients only, same-region healthy network.

| SLI | Proposed SLO |
|---|---|
| Message acceptance | POST → 2xx: p99 ≤ 300 ms, ≥ 99.9 % success |
| Message delivery | p50 / p95 / p99 = 100 ms / 250 ms / 1 s |
| Delivery completeness (connected recipients within 5 s) | ≥ 99.95 % |
| Connection establishment | p95 ≤ 500 ms; ≥ 99.5 % success |
| Socket stability | ≤ 0.2 forced closes per socket-hour (expiry excluded when renewal works) |
| Reconnection (close → `replay.done`) | p95 ≤ 3 s, p99 ≤ 8 s |
| Recovery after an outage | 100 % of gap events, ≤ 60 s after recovery |
| Call setup | p50 ≤ 2 s, p95 ≤ 5 s; invite delivery p95 ≤ 1 s; ICE ≥ 98 % |
| Availability (`/ws` handshake + `/readyz`) | 99.9 % monthly |

The p50 target was **not** feasible with the old 500 ms poller (measured p50 159 ms for the poller alone); it becomes feasible only after F-03, which is now fixed in the tree and unmeasured.
Staged test plan (isolated environment, real binaries, never the prod host): outbox latency at 100 msg/s; Kafka outage 30 min; gateway recreate ×5 with zero gaps by `seq`; ordering/dedupe with a poller killed mid-run; **origin matrix** (browser, renderer, utility-process `ws`, no-Origin, wrong Origin);
token renewal over a 30 min idle socket; 1 000-member channel; reconnect storm of 5 000; call quality under `tc netem`; Redis outage 60 s; routed-mode rolling deploy; poison event; slow consumer; **tenant isolation** (forged `fromUserId`, direct `/internal/push` without a token); frame flood limits; revoked-session close < 5 s;
presence accuracy; multi-device convergence; call lifecycle; a synthetic probe. Load stages: 100 → 1 000 → 5 000 → 12 000 (planned cap) sockets at 5 → 500 msg/s, plus a 5 000-socket reconnect storm; stop at the first significant bottleneck. **None of these has been run**; the only measured capacity data is the Redis-layer storm test in `REDIS_AND_SCALABILITY.md` §2.3.

## 4. Deployment conditions and open risks

The consolidated review's verdict (2026-10-23) was **READY WITH CONDITIONS — for a controlled staging deployment; not cleared for production.** The code was nevertheless rolled to production on 2026-11-03 with the normal deploy path. Whether the conditions were met is recorded below from read-only production checks on 2026-11-05 (full table: `../operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` §5.1). The runbook ([`../WEBSOCKET_DEPLOYMENT_RUNBOOK.md`](../WEBSOCKET_DEPLOYMENT_RUNBOOK.md)) is a procedure; there is no record that it was followed. Conditions:
1. **F-07:** deploy with an explicit `WS_BROADCAST_GROUP_ID` equal to the live group; verify committed offsets on all five topics first. *Today:* the gateway runs with `WS_BROADCAST_GROUP_ID=ws-gateway-prod` (the compose default) and that group has an active member with lag 0 on the partitions sampled, so the group exists and is current; whether events published during the changeover were skipped is not recoverable from the repository.
2. Create `ws.fanout.parked.v1` before any version that parks (the gateway refuses to start without it when parking is enabled). *Today:* the topic exists and the gateway is healthy.
3. Rehearse migrations `0042`/`0043` on a staging copy (`ACCESS EXCLUSIVE` + 3 s `lock_timeout` against an old replica's long Kafka-write claim); roll messaging-svc one replica at a time. *Today:* messaging-svc is healthy on the new build and `messaging_outbox_listener_up` is scraped (so the 0042 wake-up is in effect — inferred; the ledger was not queried); no staging rehearsal is recorded.
4. Reload Prometheus (F-08) and verify the loaded rules and targets. ***Not done.*** *Today:* last loaded 2026-09-29; none of the Phase 1–4 alerts for parking, persist backlog, consumer pause or dead letters exist in production, so `WSGatewayRecipientsParked`, `WSGatewayParkFailing`, `WSGatewayConsumerPaused` and `ConsumerDeadLettersPending` — and the recovery procedures in the runbook §10 that start from them — cannot fire until an authorized operator reloads.
5. Staging evidence for: packaged-desktop Origin, **mobile Origin**, a soak at the 5 000-record bound, rolling-deploy behaviour.
6. Routed mode stays **off** until: per-service push seeds are provisioned, recipient authorisation for pushes is resolved, and a staging soak shows cross-node ordering and the per-node replay guard are acceptable.
The remediation work itself performed no production write; the deploy of 2026-11-03 was a separate, normal release. **No Prometheus reload has been performed by any documentation or audit work, including this one.**

## 5. Known limitations

**Behaviour worth knowing** (from the Phase 2 reconnect and presence work, in the tree): after a real disconnect, other members see the person go offline up to 5 s later (`WS_PRESENCE_OFFLINE_GRACE_MS`, default 5000); after a reconnect the REST resync starts 1–5 s later and no more often than every 10 s, and a drop cancels a pending resync (the next open re-arms it); a gateway that closes sockets right after accepting them makes clients back off instead of retrying at ~1 s; `connect()` during a reconnect wait cancels the wait and dials, so exactly one reconnect chain is ever alive.

**Residual risks left by Phase 2 (carried from the retired report):**
- *Per-recipient authorization of pushes* (F-16 residual) needs a membership source in the gateway or per-recipient signed claims. Mitigated by signed callers, not solved.
- *Private-key distribution* depends on a per-service secret mechanism that does not exist; the shared `.env.prod` must not carry the seeds (`KEY-ROTATION.md` §5).
- *A recipient whose outbox write can never succeed* (for example a wrong-typed Redis key) holds the commit point and, after 5 000 further events, stalls consumption — the old head-of-line behaviour, now delayed and loud (`WSGatewayPersistStuck`). Per-recipient parking was not built because it would have to *drop* a durable write: a product decision.
- *Narrow replay-miss window:* an event owed to Redis while a client reconnects, whose cursor advances with a later event before the write lands. The recovery re-push covers recipients without a socket at push time and the REST resync covers lists; not covered: a toast for that single event. Exists only during a Redis recovery.
- A restart during a Redis outage re-delivers up to the backlog (≤ 5 000 events); clients dedupe.
- `resync` still invalidates 21 query roots (spread and rate-limited; narrowing needs per-root freshness knowledge). The routed path (`delivery-svc`) keeps its own blocking loop, unbounded per-event retry and per-record commit; not deployed.

**Further residual risks from Phases 1, 3 and 4** (carried 2026-11-05): per-Kafka-key order is not preserved for an outbox row on backoff (it publishes after later events with the same key; clients order messages by `seq`); a genuinely transient event-class error is parked after ~90 s rather than retried forever (preserved, re-drivable, surfaced by `ConsumerDeadLettersPending`); old clients log a warning per token renewal until updated; production Prometheus had not reloaded since 2026-09-29, so rate-based alerts for the two-replica services stay unreliable even after rules load (F-08); the Phase 1–4 changes sit on top of the undeployed `20f6311` (retry-forever outbox, `0040`, group-id default) and ship together; presence frames remain O(N) per transition and O(N) bytes per hello (batched or subscription-scoped presence needs a protocol change across web, desktop and mobile); per-partition consumer goroutines were judged unnecessary after the writer pool; a payload too large to park stays owed; redrive cannot recover entries older than the 24 h TTL or beyond the 100-entry trim (both surface as `truncated`); F-15 (call connectivity/TURN) and F-19–F-26 are out of scope of the remediation. **Correction recorded by the consolidated review (2026-10-23):** Phase 1 said an outbox row for a nonexistent topic was deferred per row (F-17); for the real kafka-go writer `UnknownTopicOrPartition` is a whole-call error, so the whole batch rolled back and was re-claimed in order on every wake (the tests had faked a per-row error). Fixed in the consolidated review: `OutboxPoller.writeRows` retries one topic at a time, with a regression test against a real broker.

**Platform limitations:**

Single-host, single-gateway, single-broker (RF = 1) topology; presence frames are O(N); the legacy P2P call stack remains mounted; TURN is disabled for LiveKit and coturn serves nothing live; no client QoS; JWT in the query string; plaintext event bodies in Redis/Kafka/parked topic;
no measured end-to-end latency since the fixes; mobile socket behaviour unverified.

## Related documentation

[`../WEBSOCKET_DEPLOYMENT_RUNBOOK.md`](../WEBSOCKET_DEPLOYMENT_RUNBOOK.md) (rollout procedure) · [`../KEY-ROTATION.md`](../KEY-ROTATION.md) §5 (push signing keys) ·
[`REDIS_AND_SCALABILITY.md`](REDIS_AND_SCALABILITY.md) · [`AUTHENTICATION_AND_SESSION_MANAGEMENT.md`](AUTHENTICATION_AND_SESSION_MANAGEMENT.md) · [`../OBSERVABILITY-ALERTS.md`](../OBSERVABILITY-ALERTS.md).
Retired into this document and the runbook (recoverable: `git show 8e2fe50a:Bliss-Work/docs/<FILE>`): `WEBSOCKET_PHASE1_REMEDIATION.md`, `WEBSOCKET_PHASE3_REMEDIATION.md` and `WEBSOCKET_PHASE4_REMEDIATION.md` (reduced to pointers on 2026-11-05, deleted once their citing comments were repointed); `WEBSOCKET_ENTERPRISE_AUDIT.md` (full evidence, file:line, 24 h runtime observations, RCA, roadmap) and `WEBSOCKET_CONSOLIDATED_REVIEW.md` (status matrix, the review's own fixes, verdict). `WEBSOCKET_PHASE2_REMEDIATION.md` was **retired on 2026-11-05** (push-key recipe → `KEY-ROTATION.md` §5; design, behaviour changes and residual risks → this document; the rest recoverable from git). It was formerly kept because its §1. its §1.5 is the push-key generation/rotation procedure that `KEY-ROTATION.md`, `OPERATIONS.md` and the runbook point to.
