# WebSocket and real-time architecture

**Purpose.** How BlissWork delivers events to connected clients (chat, presence, task/notification pushes, call signalling): components, the path one message takes, connection lifecycle, delivery guarantees, what was
found wrong in the 2026-10-23 audit and what has been done about it, and what remains.
**Scope.** ws-gateway, the messaging-svc outbox, Kafka fan-out, Redis replay, the client (`WsClient`, desktop utility process), and the rollout/recovery runbook (§6). LiveKit media is covered only where it touches signalling. Redis sizing is in
[`REDIS_AND_SCALABILITY.md`](REDIS_AND_SCALABILITY.md); authentication of the socket in [`AUTHENTICATION_AND_SESSION_MANAGEMENT.md`](AUTHENTICATION_AND_SESSION_MANAGEMENT.md).
**Last verified:** 2026-11-05 (deployment facts) / 2026-11-04 (the rest). §6 (rollout runbook) merged 2026-12-04 from `WEBSOCKET_DEPLOYMENT_RUNBOOK.md` (written 2026-10-23); not re-verified against a live system — in the tree on 2026-12-04 only these were re-checked: `ws.fanout.parked.v1` in `infra/kafka/create-topics.sh` (3 partitions, 7 d), the `WS_BROADCAST_GROUP_ID` compose default `ws-gateway-prod`, and `cmd/outbox-redrive` in `services/ws-gateway`. The architecture, register and test plan are carried from the 2026-10-23 audit, phase reports and consolidated review (HEAD `20f6311` at the time; **the remediation was committed afterwards** — ws-gateway commits through 2026-10-30, messaging migrations `0042`/`0043`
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

The consolidated review's verdict (2026-10-23) was **READY WITH CONDITIONS — for a controlled staging deployment; not cleared for production.** The code was nevertheless rolled to production on 2026-11-03 with the normal deploy path. Whether the conditions were met is recorded below from read-only production checks on 2026-11-05 (full table: `../operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` §5.1). The rollout runbook (§6 below) is a procedure; there is no record that it was followed. Conditions:
1. **F-07:** deploy with an explicit `WS_BROADCAST_GROUP_ID` equal to the live group; verify committed offsets on all five topics first. *Today:* the gateway runs with `WS_BROADCAST_GROUP_ID=ws-gateway-prod` (the compose default) and that group has an active member with lag 0 on the partitions sampled, so the group exists and is current; whether events published during the changeover were skipped is not recoverable from the repository.
2. Create `ws.fanout.parked.v1` before any version that parks (the gateway refuses to start without it when parking is enabled). *Today:* the topic exists and the gateway is healthy.
3. Rehearse migrations `0042`/`0043` on a staging copy (`ACCESS EXCLUSIVE` + 3 s `lock_timeout` against an old replica's long Kafka-write claim); roll messaging-svc one replica at a time. *Today:* messaging-svc is healthy on the new build and `messaging_outbox_listener_up` is scraped (so the 0042 wake-up is in effect — inferred; the ledger was not queried); no staging rehearsal is recorded.
4. Reload Prometheus (F-08) and verify the loaded rules and targets. ***Not done.*** *Today:* last loaded 2026-09-29; none of the Phase 1–4 alerts for parking, persist backlog, consumer pause or dead letters exist in production, so `WSGatewayRecipientsParked`, `WSGatewayParkFailing`, `WSGatewayConsumerPaused` and `ConsumerDeadLettersPending` — and the recovery procedures in the runbook §10 (§6 below) that start from them — cannot fire until an authorized operator reloads.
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

## 6. Rollout runbook (merged from WEBSOCKET_DEPLOYMENT_RUNBOOK.md)

**Status caveat (as stated by the source, 2026-11-05).** The runbook was written on 2026-10-23, against the audit-time state. The code it describes (commit `99244974`) has been **running in production since 2026-11-03** via the normal deploy path, but **there is no record that this runbook was followed**, and **Prometheus has not been reloaded** (last load 2026-09-29), so the new alerts named in §6.10 do not exist in production. Observed production state: `../operations/DEPLOYMENT_AND_INFRASTRUCTURE.md` §5.1; condition-by-condition status in §4 above. Nothing in this section was verified by following it. The sequence remains the procedure for any further rollout; do all of it on staging first — staging evidence is what turns the open risks in §4 into facts. Commands that change state are marked **[WRITE]**. Container names such as `task-board-prod-kafka-1` come from the audit-time `docker ps`; re-read them. Docker needs `sudo -n` on this host. Never print `docker compose config` or `.env.prod` (real secrets).

The subsection numbers below keep the numbering of the former standalone runbook, because alert annotations and tests cite "runbook §8" (staging checklist) and "runbook §10" (recovery procedures).

**Superseded detail.** The source says `docker-compose.prod.yml` defaults `WS_BROADCAST_GROUP_ID` to `ws-gateway-prod` "which does not exist yet in production". The read-only production check of 2026-11-05 (§4, condition 1) found that group exists with an active member and lag 0 on the sampled partitions. The compose default is still `${WS_BROADCAST_GROUP_ID:-ws-gateway-prod}` (checked in the tree 2026-12-04). The F-07 hazard below applies to any *future* change of group, not to the current state.

### Runbook §0 — Order at a glance

1. Pre-flight checks (read-only): consumer group, topics, images, health.
2. Create `ws.fanout.parked.v1` **[WRITE]**.
3. Decide the gateway consumer group and **preserve its offsets** (§6.2) — the one step that can lose events.
4. Deploy `messaging-svc` (migrations 0041–0043), one replica at a time.
5. Deploy `ws-gateway` with an explicit `WS_BROADCAST_GROUP_ID`.
6. Reload Prometheus and verify rules/targets.
7. Verify delivery, replay, renewal, lag.
8. Ship client builds (web with the deploy; desktop via its own release channel; mobile separately).

Not part of this rollout: routed mode, signing keys (§6.6), the F-07 group migration, deleting orphan groups.

### Runbook §1 — Pre-flight (read-only)

```bash
# Which gateway group is actually live, and does it have committed offsets on all five topics?
docker exec <kafka> /opt/kafka/bin/kafka-consumer-groups.sh --bootstrap-server <KAFKA_BROKERS> --list | grep -E 'ws-gateway|delivery-svc'
docker exec <kafka> /opt/kafka/bin/kafka-consumer-groups.sh --bootstrap-server <KAFKA_BROKERS> --describe --group <candidate>
# Which id does the RUNNING container use? (print only this variable)
docker exec <ws-gateway-container> sh -c 'echo "${WS_BROADCAST_GROUP_ID:-<unset: hostname-derived>}"; hostname'
```

Record in the change ticket: the group name, STATE (`Stable` = has live members), and for every `topic/partition` its `CURRENT-OFFSET` and `LAG`. The five topics are `messaging.events.v1`, `task.events.v1`, `notification.events.v1`, `integration.events.v1`, `auth.events`. A group whose CURRENT-OFFSET shows `-` has **no committed offset** — starting under it begins at the log tip. Also record: running image tags (`docker inspect --format '{{.Config.Image}}'`), `/readyz` of each service, and Prometheus `/api/v1/status/config` load time (audit F-08: the loaded config may be weeks old).

### Runbook §2 — Consumer group: preserve offsets, never start a new group at the tip

Facts (verified in the tree by the source): the gateway's group comes from `WS_BROADCAST_GROUP_ID`; if unset it is `ws-gateway-<hostname>`. A reader with no committed offset starts at `kafka.LastOffset`. So a naive `make prod-deploy` that introduces a *new* group name starts that group at the tip and **permanently skips every event published between the old gateway stopping and the new one's first fetch** (no live push, no replay-outbox write; only REST resync heals lists). This is audit F-07; the remediation does not change that behaviour. Choose one:

- **A. Reuse the live group (preferred; no tooling).** In the deploy environment set `WS_BROADCAST_GROUP_ID=<exact live group name from §6.1>`. The new container joins the same group and resumes from its committed offsets; stop the old container before or as the new one starts (overlap only triggers a rebalance). The name stays valid across later recreates because it is now explicit.
- **B. Move to `ws-gateway-prod` (F-07 migration; separate change).** Only with the gateway stopped (group empty): export the live group's offsets, then `kafka-consumer-groups.sh --bootstrap-server … --group ws-gateway-prod --reset-offsets --from-file <csv> --dry-run`, inspect, then `--execute` **[WRITE]**, then `--describe` to confirm all 5 topics have offsets.

**Gate (do not proceed without it):** `--describe --group <value you will deploy>` shows a numeric CURRENT-OFFSET for every partition of all five topics. If any shows `-`, stop. Never delete the old/orphan groups as part of this rollout, never `--reset-offsets` the live group to `--to-latest`, and keep the group name identical for rollbacks (§6.9).

### Runbook §3 — Create the parked topic before any version that needs it **[WRITE]**

The new gateway (and delivery-svc) **refuse to start** if parking is enabled and the broker says the topic does not exist — deliberately, so a missing topic fails the deploy, not an incident days later.

```bash
KAFKA_BROKERS=<…> infra/kafka/create-topics.sh   # [WRITE] idempotent (--if-not-exists); creates ws.fanout.parked.v1
docker exec <kafka> /opt/kafka/bin/kafka-topics.sh --bootstrap-server <KAFKA_BROKERS> --describe --topic ws.fanout.parked.v1
```

Note (2026-11-26 annotation in the source): the script calls `/opt/kafka/bin/kafka-topics.sh`, which exists inside the Kafka image (the compose `kafka-init` service), not on this host — run it in that container, not directly on the host. Expect 3 partitions, the cluster's replication factor, `retention.ms=604800000` (the script prints `partitions=3, rf=…, retention=7d`; checked in the tree). `kafka-init` is a one-shot compose service; do not assume it re-ran — check with `--describe`. To run without parking set `WS_FANOUT_PARK_TOPIC=` (empty): it logs a WARN, exports `ws_fanout_parking_enabled 0` and raises `WSGatewayParkingDisabled` — a temporary measure only.

### Runbook §4 — Migrations and messaging-svc

Migrations `0041_consumer_dead_letters`, `0042_outbox_wakeup_and_backoff`, `0043_outbox_row_rejections` are additive (new table; trigger + columns; one `NOT NULL DEFAULT 0` column — metadata-only). The runner applies them at service start under an advisory lock in one transaction, keyed on file name (so the repo's three pre-existing duplicated number prefixes are harmless).

- **Rehearse on a staging copy first**, especially 0042: it takes `ACCESS EXCLUSIVE` on `outbox` with `lock_timeout = 3s`. A long Kafka-write claim held by an *old* replica can make the new replica's migration time out and **crash-loop until the claim clears**. Deploy off-peak.
- Roll `messaging-svc` **one replica at a time** (`messaging-svc-1`, then `-2`). Old binary + new schema is safe (it ignores the trigger/columns); new binary + old schema cannot start (migration failure exits before the poller).
- Verify per replica: `/readyz`; `messaging_outbox_listener_up == 1`; `messaging_outbox_unpublished` falling to ~0; `messaging_outbox_deferred == 0`.
- `OUTBOX_LISTEN=false` or a transaction-mode pooler disables the listener (polling still works, with the tick latency).

### Runbook §5 — ws-gateway rollout

Single instance (compose): restarting disconnects everyone; clients back off and reconnect with REST resync. Prefer a quiet window.

1. Ensure the §6.2 gate and §6.3 topic are satisfied and `WS_BROADCAST_GROUP_ID` is set explicitly.
2. Optional env (safe defaults): `WS_PRESENCE_BATCH_MS=200`, `WS_PRESENCE_SNAPSHOT_TTL_MS=300`, `WS_TOKEN_RENEW_LEAD_SECONDS=60`, `WS_FANOUT_PARK_AFTER_S=900`. Leave `WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH` unset.
3. Deploy; watch the startup log for `replay-outbox parking enabled`, the consumer-group line, and no `origin` spam.
4. Web assets deploy with the usual web release (client changes are backward compatible both ways: old client + new gateway ignores `replay.failed`; new client + old gateway ignores `caps`).
5. Desktop: the Origin fix (F-01) needs a rebuilt app (packaging/Store review). Already-installed builds keep failing the empty-Origin check until updated (they cannot self-update if they are 0.1.0).

### Runbook §6 — Signing keys (only if routed or multi-gateway mode is enabled)

Not needed for the single-gateway broadcast deployment (prod has no `/internal/push` callers). Before enabling routed mode: generate Ed25519 keypairs per `../KEY-ROTATION.md` §5 (*Generating the push signing keys*). The **private** seeds go only to the process that signs (never the shared `.env.prod`, which every service reads) and the public keys to the gateways; the same variable name needs a *different* value on `delivery-svc` and on each gateway, and `docker-compose.prod.yml` has no per-service scaffold for that — add it first. Rotation: `../KEY-ROTATION.md` (one key per role; peer-role pushes are lost during a roll).

### Runbook §7 — Prometheus

The source warns: do not reload production from the authors' laptops — follow the deploy process. Validate first:

```bash
docker run --rm -v $PWD/infra/observability/prometheus/rules:/rules:ro --entrypoint promtool prom/prometheus:v3.1.0 check rules /rules/*.yml
docker run --rm -v $PWD/infra/observability:/o:ro --entrypoint promtool prom/prometheus:v3.1.0 check config /o/prometheus.yml
```

Then apply the config (**[WRITE]**: `POST /-/reload` if the lifecycle API is enabled, otherwise recreate the container; the file is a single-file bind mount, so an editor that replaces the inode needs a recreate — audit F-08 / Caddyfile precedent). Verify afterwards, not before:

- `GET /api/v1/status/config` — load timestamp is now, contains job `delivery-svc` (no targets while routed is off).
- `GET /api/v1/rules` — contains `WSGatewayReplayFailing`, `WSGatewayRecipientsParked`, `WSGatewayParkFailing`, `WSGatewayParkingDisabled`, `WSGatewayConsumerPaused`, `WSRoutedConsumerStuck`, `WSRoutedLivePushAbandoned`, `OutboxOldestEventStale*`, `OutboxRowsRejectedByBroker`, `OutboxListenerDown`, `ConsumerStuckOnOneEvent`, `ConsumerDeadLettersPending`, `ConsumerQuarantineSpike`.
- `GET /api/v1/targets` — `ws-gateway` and both `messaging-svc` replicas `up`.
- Instant queries return a value (not empty): `ws_fanout_parking_enabled` (=1), `ws_fanout_consumer_paused` (=0), `ws_replay_outcomes_total`, `ws_token_renew_lead_seconds` (=60), `messaging_outbox_listener_up` (=1).
- Routed alerts (`WSRouted*`) are expected to stay silent while routed mode is off; they cannot fire without a `delivery-svc` target. There is no `absent()` guard anywhere — a missing scrape is only caught by the generic `up` alerts.

### Runbook §8 — Post-deploy verification (staging first)

| Check | How | Expect |
|---|---|---|
| Group continuity | `kafka-consumer-groups --describe --group <group>` | same group, LAG → 0, no partition `-` |
| No gap | produce a canary event before and after the roll; client receives both (live or replay) | both seen |
| Live delivery | send a message between two users | push < 1 s; `ws_fanout_delivery_latency_seconds` p95 |
| Durability | `ws_fanout_persist_backlog` | 0; `ws_fanout_outbox_writes_total{result="error"}` flat |
| Replay | reconnect a client with a cursor | `ws_replay_outcomes_total{outcome="ok"}` rises; `unavailable` ~0 |
| Renewal | leave a client connected > 5 min | `ws_token_renewals_total{result="success"}` rises, `ws_token_expiry_closes_total` flat, no presence flap |
| Parking | `ws_fanout_parked_recipients_total` | 0 (any increase is an operator task, §6.10) |
| Outbox | `messaging_outbox_oldest_pending_age_seconds`, `_deferred`, `_listener_up` | ≈0, 0, 1 |
| Consumers | `messaging_consumer_head_event_age_seconds`, `messaging_consumer_dead_letters` | ≈0, 0 |
| Desktop (packaged build) | connect | no `ws origin rejected origin=""` for that build |
| Mobile | check gateway logs for `ws origin rejected origin=…` from mobile | none (else extend the allowlist/headers — unverified) |
| Shutdown | restart the gateway | users not shown online afterwards; consumer log shows clean stop |

**Not covered by the in-process end-to-end test** (`services/ws-gateway/internal/server/lifecycle_e2e_test.go`, whose comment points at this checklist): (1) the business-database transaction → outbox row → poller → Kafka stage in messaging-svc (covered by that service's own tests, not re-run); (2) a multi-broker cluster, real network partitions, and broker restarts during a park; (3) Redis Cluster slot failure (the cluster path is classified by error type only); (4) real web, Electron and mobile clients against the new gateway, and a rolling deploy; (5) a soak of the retrier at the 5 000-outstanding bound with real latency.

### Runbook §9 — Rollback

- **ws-gateway:** redeploy the previous image with **the same `WS_BROADCAST_GROUP_ID`**. Do not delete the group, do not reset offsets. Unknown new env vars are ignored by the old image. Events published during the swap are re-read from the committed offset. Parked records stay in `ws.fanout.parked.v1`; the old image has no redrive tool, so keep the new image available to run `outbox-redrive` from (`docker run --rm --entrypoint outbox-redrive …`).
- **messaging-svc:** redeploy the previous binary; 0041–0043 stay applied and are ignored by it (the trigger only `NOTIFY`s; extra columns are unused). Do not drop objects. The previous binary's backoff/quarantine behaviour returns, so re-check audit F-06/F-17 exposure while rolled back.
- **Clients:** a rolled-back gateway ignores `caps`; clients fall back to their replay timer (35 s).
- **Prometheus:** restore the previous rules/config and reload; the new alerts simply stop existing.
- Schema is never rolled back by this procedure.

### Runbook §10 — Recovery procedures

> **Alerts named below are not all loaded in production** (checked 2026-11-05, Phase 8): Prometheus last loaded its rules on 2026-09-29 and holds 8 of the 28 `WSGateway*`/`WSRouted*` alerts — the cross-node, capacity and TURN ones. The parking, backlog, dead-letter, consumer-paused and routed alerts below do not exist in production until an authorized reload. All 28 reference metrics that exist in the gateway code and are scraped from `ws-gateway:8080`; the coverage table is in the Phase 8 production-alerting report §6 (not carried forward as a standalone document).

**Parked replay-outbox writes** (`WSGatewayRecipientsParked`): find the cause in the gateway log (`replay-outbox write parked …` has eventId, reason, offset — never payloads). `reason=rejected` → inspect the key (`redis-cli TYPE outbox:user:<id>`; a non-`zset` is the usual cause) and fix it; `reason=timeout` → the shard/Redis fault. Then `docker exec <ws-gateway> outbox-redrive` (dry run: prints `would_write`), then `outbox-redrive -apply` **[WRITE]**; re-run until `failed=0`. Idempotent; reads the topic without a consumer group; skips records older than the 24 h outbox TTL. A redrive restores replay for recipients who have not reconnected past the event's score; others are covered by the reconnect REST resync. The alert stays up 24 h by design.

**Parking itself failing** (`WSGatewayParkFailing`): the offset is held. Check the topic exists and Kafka is reachable; nothing is lost.

**Consumer paused** (`WSGatewayConsumerPaused`): 5 000 records uncommittable. Look at `ws_fanout_persist_oldest_age_seconds`, `ws_fanout_retries_total`, Redis health (`WSGatewayRedisSlow`, `RedisMemoryCritical` — noeviction OOM is the classic). Restore Redis; the backlog drains by itself.

**Redis outage:** live delivery continues; nothing is committed or parked; after recovery everything is written. A gateway restart during the outage re-reads from the committed offset (duplicates reach sockets; clients dedupe).

**Messaging dead letters** (`ConsumerDeadLettersPending`): `docker exec <messaging-svc> /app/redrive-dead-letters` (dry run), fix the cause, then with `-apply` **[WRITE]**. Only the task projector parks; `-limit` is oldest-first.

**Task events stuck because assignees have no email** (the case behind the first `ConsumerDeadLettersPending`; *as of 2026-10-23: 21 of 52 projected users had none — re-count before relying on that*). On first boot the new messaging-svc retries each stuck event ≈ 90 s and **parks** it, then moves on; the inbox rows already exist. Repair the cause, then replay:

1. Per org, from inside the compose network (`/internal` is 404 at the edge): `curl -fsS -X POST -H "X-Internal-Token: $AUTH_INTERNAL_TOKEN" http://auth-svc:8001/internal/users/reproject/<orgId>` **[WRITE]**.
2. `docker exec task-board-prod-messaging-svc-1 /app/redrive-dead-letters` (dry run, prints coordinates only).
3. The same with `-apply` **[WRITE]**. Rows that still fail stay parked (exit status 1).
4. If auth-svc has no address for a user, no mail-history record can be built for them: close those rows deliberately with `UPDATE consumer_dead_letters SET resolved_at = now(), resolution = 'no_address' WHERE consumer='task_…' AND …` **[WRITE]** (take the exact consumer name and predicate from the parked rows).

Until `reproject` runs, each new assignment to such a user costs ≈ 90 s of delay for that partition and one dead-letter row. Migration `0040_outbox_retry_recovery.sql` (un-quarantines non-oversized dead-lettered `outbox` rows; idempotent) was **not applied in prod** when written (ledger ended at 0039; prod had 0 such rows, so a no-op) — pre-flight with `SELECT filename FROM schema_migrations ORDER BY 1 DESC LIMIT 3;`.

**Legacy clients** (no `caps`) get no explicit signal on a failed Redis replay read; only updated clients benefit from `replay.failed`. `timeout` parking needs evidence that Redis serves other writes, so on a quiet deployment with a single-recipient event and a dead shard it keeps retrying (the safe direction); refused writes park regardless.

**Outbox rows rejected by the broker** (`OutboxRowsRejectedByBroker`): create the missing topic / fix the policy; deferred rows retry with backoff and no longer block other rows.

### Runbook §11 — Before routed mode may be enabled (not enabled by this rollout)

1. Per-service secret wiring for the push signing seed and per-replica `WS_ADVERTISE_ADDR` (compose has neither).
2. `delivery-svc` runs under group `delivery-svc`, which does not exist: its first start is at the tip — seed offsets or accept the gap. Never flip a gateway to `routed` with no `delivery-svc` running (then nobody writes the outbox).
3. Accept the **serial consumer**: one slow record stalls the partition set (`ws_route_stuck_seconds`); throughput during degradation is bounded; no commit watermark. Soak-test at production event rates first.
4. Add the `delivery-svc` target to monitoring and confirm `WSRouted*` alerts can fire (inject a failure in staging).
5. Switch the `ws-gateway` scrape job to DNS discovery for multi-gateway fleets (static single target interleaves counters).

## Related documentation

[`../KEY-ROTATION.md`](../KEY-ROTATION.md) §5 (push signing keys) ·
[`REDIS_AND_SCALABILITY.md`](REDIS_AND_SCALABILITY.md) · [`AUTHENTICATION_AND_SESSION_MANAGEMENT.md`](AUTHENTICATION_AND_SESSION_MANAGEMENT.md) · [`../OBSERVABILITY-ALERTS.md`](../OBSERVABILITY-ALERTS.md).
Retired into this document (including its §6 runbook) (recoverable: `git show 8e2fe50a:Bliss-Work/docs/<FILE>`): `WEBSOCKET_PHASE1_REMEDIATION.md`, `WEBSOCKET_PHASE3_REMEDIATION.md` and `WEBSOCKET_PHASE4_REMEDIATION.md` (reduced to pointers on 2026-11-05, deleted once their citing comments were repointed); `WEBSOCKET_ENTERPRISE_AUDIT.md` (full evidence, file:line, 24 h runtime observations, RCA, roadmap) and `WEBSOCKET_CONSOLIDATED_REVIEW.md` (status matrix, the review's own fixes, verdict). `WEBSOCKET_DEPLOYMENT_RUNBOOK.md` (merged into §6 on 2026-12-04; the former `docs/WEBSOCKET_DEPLOYMENT_RUNBOOK.md §8/§10` citations in alert annotations and tests now mean §6 "Runbook §8/§10"). `WEBSOCKET_PHASE2_REMEDIATION.md` was **retired on 2026-11-05** (push-key recipe → `KEY-ROTATION.md` §5; design, behaviour changes and residual risks → this document; the rest recoverable from git). It was formerly kept because its §1. its §1.5 is the push-key generation/rotation procedure that `KEY-ROTATION.md`, `OPERATIONS.md` and the runbook point to.
