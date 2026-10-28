# BlissWork Real-Time Infrastructure — Enterprise-Grade Audit

| | |
|---|---|
| **Audit date** | 2026-10-23 |
| **Repository state** | branch `Prod-Sid`, HEAD `20f6311` ("Real time messaging"), working tree clean at start |
| **Deployed state** | every prod container is image tag `e185cfd` (4 commits behind HEAD; tag read from `docker ps`, image contents not byte-verified) |
| **Mode** | Audit only. No application code, configuration, migrations, dependencies or services were changed. This file is the only artifact created. |
| **Provisional score** | **43 / 100** (range 35–52), confidence **medium** — see §12 |

**How to read evidence labels.** Every statement is tagged:
- **[CODE]** read in the repository at HEAD (file:line given). Note HEAD ≠ deployed; where it matters this is called out.
- **[RUNTIME]** observed on the live production host on 2026-10-23 through read-only means (listed in §18.1).
- **[PROBE]** reproduced in a throw-away local script (no production traffic).
- **[HYPOTHESIS]** inferred, not observed. Never treated as a defect until validated.

Documents in this repo drift (e.g. compose comments still describe a 7-day/2000-entry replay outbox; the code is 24 h/100). Where docs and code disagreed, code and runtime won.

---

## 1. Executive summary

**Why the system feels unreliable (plain technical language).** BlissWork's real-time design is, on paper, careful: messages are committed together with an outbox row in one Postgres transaction, published to Kafka with `acks=all`, consumed with commit-after-work, persisted to a per-user Redis replay buffer *before* being pushed, de-duplicated by `eventId` on the client, and calls run on a LiveKit SFU. The scale it is running at is tiny (7 live sockets, 139 gateway events in the last 22 h, 215 calls in 30 days), so capacity limits are **not** what users are feeling. The perceived problems come from a small number of specific defects and from things nobody can currently see:

1. **A whole client class cannot connect.** The Electron desktop app opens its socket from a Node `ws` client that sends no `Origin` header; the gateway rejects an empty `Origin` by design. 2,197 empty-`Origin` handshakes were rejected in 24 h, in a retry-with-backoff cadence that follows working hours. [PROBE][RUNTIME][CODE] (F-01, P0)
2. **Every web socket is killed every ~4–5 minutes.** Access tokens live 300 s; the gateway closes a socket the moment its token expires; nothing ever asks the client to renew. 455 of 513 disconnects in 24 h were these forced closes, median socket lifetime 240 s. Each one causes a 1–1.3 s dead window, a presence offline→online flap broadcast to the whole org, a full catch-up replay, and a refetch of ~21 query families. [RUNTIME][CODE] (F-02, P1)
3. **Delivery has a built-in latency floor.** The outbox is polled on a fixed 500 ms ticker. Measured publish lag (7 days, n=374): **p50 159 ms, p95 425 ms, max 482 ms** — this one stage already exceeds the proposed p50 ≤ 100 ms target and consumes the whole p95 ≤ 250 ms budget before Kafka, the gateway, Redis or the network are counted. [RUNTIME][CODE] (F-03, P1)
4. **Video/audio quality is unmeasured.** There is no client-side media telemetry (RTT, loss, jitter, freezes, selected ICE candidate type), so "video is not smooth" cannot be attributed to the network, the client, or the SFU. Separately, the SFU's only UDP-blocked fallback is TCP/7881; LiveKit's TURN is disabled and coturn serves nothing the SFU uses. [CODE]

**What is confirmed good** (and should not be "rewritten"): atomic message+outbox commit; API acknowledges only after commit; outbox claim uses `FOR UPDATE SKIP LOCKED`; gateway consumer commits offsets after the outbox write; bounded per-socket buffers with shed-and-replay; truncation-aware replay (`replay.done{truncated}`); constant-time internal token checks; org-scoped signalling with block checks; session-revocation consumer; LiveKit/livekit-client versions deliberately pinned in step.

**What is not yet verified.** End-to-end (sender→recipient) latency has never been measured by the product; no per-call media quality exists; the loaded Prometheus config is stale so rate-based dashboards for all 2-replica services are corrupted (F-08), which also means historical "healthy" readings must be treated with suspicion.

**What to do first** (all small, all evidenced): (1) give non-browser clients an accepted `Origin`; (2) have the server request `auth.renew` before token expiry (both ends of the protocol already exist, nothing triggers it); (3) deploy HEAD's outbox change **with a seeded Kafka group** and replace the fixed 500 ms tick with a wake-up/short poll; (4) unblock the stuck task-inbox projector; (5) reload Prometheus and add a client-measured end-to-end latency metric. Then measure again before considering any architectural change (routed fan-out, multi-broker Kafka, SFU cluster).

---

## 2. Verified current architecture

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
    MSG[messaging-svc ×2<br/>Go, outbox poller 500 ms]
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
  MSG -- "poll 500 ms, acks=all" --> KAFKA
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

**Fan-out mode actually running:** `WS_FANOUT_MODE=broadcast`, single gateway, one Kafka consumer group per container. `delivery-svc` (routed mode) exists in compose behind `profiles: [routed]` and is **not running**. [CODE docker-compose.prod.yml:1169-1306][RUNTIME `docker ps`]

**Media architecture:** SFU (LiveKit v1.13.5) for every call type. 1:1 ad-hoc calls are `DIRECT` call rows and go through the SFU (`DMView.tsx` → `api.startDirectCall` → `session.enter`). The older peer-to-peer path (`CallProvider`/`useCall.tsx`/`callManager.ts`, `call.invite` + `rtc.*` WS frames) is still mounted in `AppShell.tsx:150` but **has no caller of `invite(`** (grep over `packages/app/src`), and `ws_turn_credentials_total` is 0/0 in Prometheus. P2P is still used for file transfer, STUN-only via Google (`rtcConfig.ts`). [CODE][RUNTIME]

### 2.1 Service and file inventory (real-time relevant)

| Component | Purpose | Depends on | Failure mode | Key source |
|---|---|---|---|---|
| **ws-gateway** (Go) | WS upgrade/auth, hub of sockets, Kafka→socket fan-out, replay, presence, RTC/typing/call-frame relay, TURN cred minting, delivery-ack batching | Redis, Kafka, auth-svc JWKS, messaging-svc internal HTTP | Single instance: restart drops every socket; Redis outage stalls fan-out (F-09) | `services/ws-gateway/cmd/ws-gateway/main.go`; `internal/server/{server,conn}.go`; `internal/hub/hub.go`; `internal/fanout/fanout.go`; `internal/store/{outbox,presence}.go`; `internal/hydrate/hydrate.go`; `internal/presence/presence.go`; `internal/signal/dispatcher.go`; `internal/delivery/delivery.go`; `internal/revoke/consumer.go` |
| **messaging-svc** (Go) | Messages, channels, calls, receipts; transactional outbox producer | Postgres, Kafka, LiveKit | Poller latency floor (F-03); retry policy differs between deployed and HEAD (F-06/F-17) | `internal/store/messages.go:433-730`; `internal/store/outbox.go:287-385`; `internal/kafka/outbox.go:60-135`; `internal/kafka/task_projection.go` |
| **auth-svc** (Python) | JWT (EdDSA, `exp`=300 s), JWKS, sessions, revocation events | Postgres, Kafka | JWT TTL drives F-02 | `services/auth-svc/app/config.py:31`, `app/security/keys.py` |
| **Kafka** | Event bus, 1 broker, RF=1, 12 partitions/topic | disk | No HA; broker restart = full pause | `docker-compose.prod.yml:770-812`, `infra/kafka/create-topics.sh` |
| **Redis** | Replay ZSET `outbox:user:<id>` (24 h, ≤100 entries), presence ZSETs, node registry, `noeviction` at 2 GiB | — | Write failure ⇒ fan-out stall | `docker-compose.prod.yml:633-760`; `internal/store/outbox.go:21-54` |
| **LiveKit SFU** | Media for all calls; webhooks to messaging-svc | host network; UDP 50000-50200, TCP 7881 | Single node, no Redis, TURN disabled | `infra/livekit/livekit.yaml` |
| **coturn** | TURN/STUN (UDP/TCP 3478, no TLS) | host network | Only the dead P2P path uses it | `docker-compose.prod.yml:381-416` |
| **Caddy+Coraza** | TLS, routing, WAF (blocking), **HTTP/1.1 only** | — | Config reload semantics for upgraded sockets unverified | `infra/caddy/Caddyfile.waf:25-30,97-128` |
| **Web client** | `WsClient`, `queryBridge`, `reconnectResync`, LiveKit room hook | — | See F-02, F-10 | `packages/shared/src/ws-client/WsClient.ts`; `packages/app/src/lib/{queryBridge.tsx,reconnectResync.ts,useCallRoom.ts}` |
| **Desktop** | `ws-process.ts` owns the only socket (utilityProcess); renderer gets events over IPC | Node `ws` 8.21.0 | F-01 | `apps/desktop/src/main/ws-process.ts` |
| **Observability** | Prometheus/Alertmanager/Grafana/Loki/Tempo/OTel; rules in `infra/observability/prometheus/rules/*.yml` | — | Loaded config stale (F-08) | `infra/observability/` |

**Legacy/unused:** routed fan-out + `delivery-svc` (not running); P2P call stack and `/turn-credentials` (no caller); coturn (no consumer). **Not co-located by design but co-located in fact:** a full dev compose stack (`task-board-*`, own Kafka/Redis/Postgres/ws-gateway) runs on the same host as prod. [RUNTIME `docker ps`]

---

## 3. Data-flow diagram: one chat message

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
  Note over M,K: messaging-svc outbox poller ticks every 500 ms (F-03)<br/>SELECT … FOR UPDATE SKIP LOCKED, WriteMessages(acks=all), UPDATE published_at
  M->>K: batch publish (key = conversationId)
  K->>G: fetch (group = ws-gateway-<container-id>)
  loop each recipient, sequentially (F-12)
    G->>R: ZADD outbox:user:<id> (compact ref for message.created) + trim + EXPIRE
    G->>C: hub.Fanout → 64-slot channel → writeLoop → WS frame
  end
  G->>K: commit offset (only after all outbox writes OK)
  C->>G: message.ack (client batches 500 ms)
  G->>M: POST /internal/messages/delivered (gateway batches 500 ms)
  M->>P: delivery row + outbox MessageDelivered → Kafka → sender (second 500 ms poll)
```

---

## 4. End-to-end messaging analysis

### 4.1 Trace (with source locations)

| # | Stage | Evidence |
|---|---|---|
| 1 | Sender action → REST POST; `clientMsgId` is the idempotency key | `messages.go:560-585` (pre-check on `(conversation_id, sender_id, client_msg_id)`) |
| 2 | Auth + membership in handler, then one transaction: conversation lock, `seq_counter+1`, `crypto.Encrypt` (org DEK cached 300 s), `INSERT messages`, `insertOutbox` | `messages.go:590,619,696,720` |
| 3 | `occurredAt` is stamped at `nowISO()` in the application, before commit | `messages.go:696` |
| 4 | Poller: every 500 ms, claims ≤500 rows in a tx held open across the Kafka write | `kafka/outbox.go:86`, `store/outbox.go:287-385` |
| 5 | Kafka producer: `RequireAll`, `Hash` balancer by conversation key, `BatchTimeout` 10 ms | `kafka/outbox.go:60-82` |
| 6 | Gateway consumer: one reader for 5 topics; `FetchMessage` → process → `CommitMessages` | `fanout.go:81-163` |
| 7 | Recipient resolution by event type | `contract.go:55-194` (`message.created` → recipient + sender) |
| 8 | Per recipient, in order: `AppendOutbox` (3 attempts, 20–200 ms backoff) then `hub.Fanout` | `fanout.go:234-272` |
| 9 | Hub: non-blocking send to a 64-slot channel; full ⇒ shed the socket | `hub.go:30,224-248` |
| 10 | Client: zod-validate, dedupe on `eventId` (LRU 2048), advance `highWaterMs` from `occurredAt`, queue ack | `WsClient.ts:421-462` |
| 11 | Ack: client 500 ms batch → gateway 500 ms batch/250 ms tick → messaging-svc tx → another outbox → Kafka → sender | `WsClient.ts:73,464-495`; `delivery.go:35,121`; `receipts.go:30-90` |
| 12 | Reconnect: `hello{lastSeenSeq}` → presence snapshot → `Replay` → hydrate compact refs → `replay.done{truncated}`; then client invalidates 21 query roots 1 s later | `conn.go:593-668`; `reconnectResync.ts:18-44` |

### 4.2 Direct answers to the durability questions

- **Does the API ack before durable persistence?** No. The message row and its outbox row commit atomically; the handler answers after the transaction. [CODE]
- **Can persistence be followed by permanent event-delivery failure?** In the **deployed** build (`e185cfd`) yes, after sustained Kafka failure: `maxPublishAttempts = 600` quarantines a row after ~5 min of continuous failure (`git show e185cfd:…/kafka/outbox.go:56,116`); a quarantined row is *accepted-but-never-published* and needs manual `UPDATE`. **HEAD** removes the cap (retry indefinitely) and adds migration `0040_outbox_retry_recovery.sql` to release quarantined rows, but that is **undeployed**. Today: 0 pending, 0 dead-lettered, 7,243 published. [CODE][RUNTIME]
- **Do retries terminate prematurely elsewhere?** Gateway side: no — `fanout.deliver` retries forever with 100 ms→5 s backoff and does not commit the offset (`fanout.go:177-195`). The messaging-svc **task-inbox projector** also retries forever, but on a *permanent* condition, which wedges partitions (F-04).
- **Does a restart restore processing?** Messaging-svc: yes, unpublished rows are re-claimed. Gateway: only if its Kafka group id survives the restart. Deployed image derives the group from the container hostname (changes on every *recreate*): 12 distinct `ws-gateway-<id>` groups exist, i.e. 11 recreates each began at the log tip (F-07). HEAD fixes this via `WS_BROADCAST_GROUP_ID` (default `ws-gateway-prod`).

### 4.3 Latency decomposition (measured where possible)

| Stage | Value | Source |
|---|---|---|
| HTTP handler + commit | not measured | no metric (F-18) |
| **Outbox wait** | **p50 159 ms · p95 425 ms · p99 454 ms · max 482 ms (n=374, 7 d)** | [RUNTIME] `published_at − created_at` on `messagingdb.outbox` |
| Kafka produce (RF=1, acks=all, 10 ms batch) | est. 5–20 ms | [HYPOTHESIS] |
| Gateway consume → recipient push | est. < 10 ms + k × Redis RTT | Redis p95 0.93 ms (all `ws_redis_op_duration_seconds` purposes, 1 h) |
| WS write + network | not measured | — |
| **Predicted end-to-end** | **≈ 180–220 ms p50, ≈ 450–500 ms p95** | [HYPOTHESIS] derived; not an observation |

The predicted figures miss the proposed p50 ≤ 100 ms and p95 ≤ 250 ms targets almost entirely because of the poll interval. Nothing else in the chain needs to change to recover most of that margin.

### 4.4 Ordering and cursor semantics

Per-conversation order is preserved by Kafka key = conversationId, **except** across the two messaging-svc replicas: each runs its own poller and `SKIP LOCKED` hands them different 500-row batches, so cross-batch publish order is not guaranteed (clients order by `seq`, so this is cosmetic). The replay cursor is the client's highest `occurredAt`; the Redis score is also `occurredAt`; the lower bound is inclusive. An event with an earlier `occurredAt` that is *delivered after* a later one and then missed by a disconnect would be skipped by replay. This is mitigated because every reconnect invalidates 21 query families (REST re-sync) — so the user-visible state heals; only toasts/announcements can be lost (F-22, P3).

---

## 5. Connection lifecycle analysis

| Topic | Finding |
|---|---|
| Handshake | Origin check first, then JWT (`?token=` or `Authorization`), then `websocket.Accept` with the library's origin check disabled (policy done in `isAllowedOrigin`). `server.go:467-525`. |
| Origin policy | Exact scheme+host match to `WEB_ORIGIN`; `file://`, `app://`, `null` allowed; **empty Origin rejected** (`server.go:66-102`, test "empty origin rejected (fail closed)"). Node/`ws` clients send none ⇒ **F-01**. |
| Token lifetime | `JWT_ACCESS_TTL_SECONDS=300`. Gateway verifies at handshake and at every 20 s ping tick; closes with 1008 "token expired" (`conn.go:280-285`). |
| Renewal | `auth.renew` handler exists (`conn.go:404-420`) and client can send it (`WsClient.ts:386`), but **only in reply to `token.refresh.required`, which the server sends only after a failed `auth.renew`** (`conn.go:408`). Nothing initiates it ⇒ **F-02**. |
| Heartbeat | Server ping 20 s / 10 s timeout; client app-level ping 20 s / pong timeout 10 s. Presence beat 45 s, stale after 120 s. Sound. |
| Reconnect | Backoff `min(30 s, 500·2^attempt)` + **jitter only 0–30 %**; `attempt` reset to 0 on `onopen` (not on a *stable* session); first retry ≥ 1 s. `WsClient.ts:507-531,293`. |
| Duplicate sessions / tabs | Per-user cap 20 and node cap (default 50 000 in code, 12 000 in prod env) enforced at upgrade with close 1013. Zero rejections/sheds observed. [RUNTIME] |
| Cleanup | `serveConn` defer waits for `writeLoop` (≤5 s) before withdrawing presence, avoiding ghost entries. Good. `conn.go:100-143`. |
| Graceful shutdown | `CloseAll()` then `httpServer.Shutdown` (hijacked sockets are not waited on) then process exit; close frames race exit and carry the misleading reason "send buffer full" (F-19). |
| Rolling deploy | Not possible: one gateway, service name used as advertise address (`docker-compose.prod.yml:~20-30, 1200`). Each deploy = all sockets reconnect within ~1–1.3 s. |
| Cross-instance | Node registry in Redis with TTL; cross-node push via `/internal/push` (signed JWT optional). Unused today (one node). |
| Slow clients | 64-slot buffer; full ⇒ close + replay. Mean observed depth ≈ 0.0003. `ws_connections_shed_total = 0`. |
| Limits | WS read limit left at library default 32 KiB; relay fields length-checked (`relay_fields.go`). FD limit of the process: 524 288 [RUNTIME `/proc/<pid>/limits`]. |
| Compression | Not configured (`websocket.AcceptOptions` has none) — avoids CRIME-style issues, costs bandwidth on the 185 B-per-user presence snapshot (F-10). |

**Observed live behaviour (24 h).** 518 connects, 512 disconnects; 455 token-expiry closes (89 %); 58 other; 3 shorter than 10 s; 2 auth rejections (both `exp`); 2,197 origin rejections. Socket lifetime for expiry closes: min 40 s, p50 240 s, p90 240 s, max 300 s. [RUNTIME, aggregate counts only; no user data read]

---

## 6. Delivery guarantees and recovery

**Actual semantics: at-least-once with idempotent consumers, not exactly-once.** Duplicates are possible (outbox re-publish after a failed `COMMIT`; Kafka redelivery; gateway retries of a whole event) and are absorbed by `eventId` dedupe (client LRU 2048, `ZADD` of an identical member). Per-conversation order via Kafka key; global order not guaranteed.

| Failure scenario | Sender sees | Recipient sees | Persisted? | Eventually delivered? | Dups? | Manual recovery | Prevention |
|---|---|---|---|---|---|---|---|
| Kafka down < 5 min (deployed) | normal send | no live push; appears on next REST refetch | yes (PG) | yes, when Kafka returns | possible | none | — |
| Kafka down > ~5 min (**deployed** `e185cfd`) | normal | nothing live; missing until refetch | yes | **No** for quarantined rows | — | `UPDATE outbox SET dead_lettered_at=NULL…` | HEAD + 0040 (undeployed) |
| Kafka down, HEAD | normal | delayed | yes | yes | possible | none | HEAD |
| Permanent non-size publish failure (e.g. topic absent), HEAD | normal | **all** events platform-wide stall (head-of-line) | yes | after fix | — | create topic | boot-time topic check + alert (F-17) |
| Redis down / `OOM` on write | normal | **no live pushes at all** (consumer blocks on the first event, retrying) | yes | yes after Redis returns | yes (re-fanout, client dedupes) | none | F-09 |
| Gateway restart (deployed: new group) | normal | socket drops, reconnects ~1 s, replay + resync | yes | live events in the gap are skipped by the consumer **and never reach the replay outbox**; REST resync recovers lists, not toasts/rings | no | none | seed `ws-gateway-prod` offsets (F-07) |
| Gateway restart (HEAD, group exists) | normal | same, replays committed gap | yes | yes | yes | none | HEAD |
| Recipient offline | normal | replay on connect (≤100 events/24 h) then REST resync | yes | yes | no | none | — |
| Client disconnects between two events with inverted `occurredAt` | normal | toast/announce lost; lists heal | yes | lists yes | — | none | F-22 |
| messaging-svc hydrate failing during reconnect | normal | socket closed with "replay unavailable", reconnect, repeat | yes | when hydrate recovers | — | none | F-13 |
| Task-inbox poison event | normal (task assigned) | task missing from unified inbox on affected partitions | yes | **No** | — | skip/fix event | F-04 |
| Outbox `COMMIT` fails after Kafka accepted | normal | — | yes | yes | **yes** | none | dedupe (exists) |

**Not exactly-once.** The system does not claim it and should not.

---

## 7. WebSocket protocol and lifecycle audit (summary of §5 plus)

- **Connection state is process-local** (`hub.Hub`) with a Redis node registry for cross-node reach. Events reach a user on another gateway only in *routed* mode or via `push.Fanout` for presence/RTC; in the running *broadcast* mode, each gateway consumes the entire stream under its own group — which is why one gateway is mandated by the compose file.
- **Gateway failure ⇒** temporary interruption (not permanent loss) in HEAD semantics, **gap + stale presence ≤120 s + mass reconnect** in deployed semantics.
- **Mass reconnect** is the dominant risk shape: all clients return within ≈1.0–1.3 s (§5), each triggers presence online broadcasts, a snapshot of the whole org's online set, replay, optional hydrate HTTP call, then 21 REST roots at +1 s through an **HTTP/1.1-only edge** (6 connections per origin per browser; `Caddyfile.waf:25-30`).
- **Token in URL** (`?token=`): required by browsers (no WS headers). Caddy has no access-log directive in the file, so the query string is not logged there; the gateway does not log URLs. Residual: any future access log/APM on `/ws` would capture tokens (F-23).
- **Recommended changes** are limited to those justified above: server-initiated renewal, an Origin story for non-browser clients, reconnect jitter/stability, rate limits on non-RTC control frames, moving blocking dependency calls out of `readLoop`.

---

## 8. WebRTC signalling and media analysis

### 8.1 Topology (verified)
LiveKit SFU, single node, `network_mode: host`; clients use `livekit-client ^2.21.0` against server `v1.13.5` (version-matched deliberately; the compose comment documents the 15 s rejoin loop caused by skew). Rooms are auto-created after messaging-svc mints a room-scoped token following a Postgres authorization check. [CODE]

### 8.2 Findings by area (separate, as required)

| Area | Assessment |
|---|---|
| **Call setup** | Token mint → client `Room.connect`. Server records `attempt`, `failed{reason}`, `connected` (from LiveKit's `participant_joined` webhook, not API success) and the client reports `setup_complete` (setup ms) and `reconnected`. Good design. **No usable sample exists**: histogram count is 0 in current counters, and replica series are interleaved (F-08). 215 calls in 30 d (152 direct, 60 meeting, 3 channel), all ended. |
| **Signalling** | Call lifecycle (`call.ring/started/ended/participant_*`) travels as **Kafka events** (so it inherits the 500 ms outbox floor; a ring is announced only live and recovered after reconnect via `myRingingCalls`). Legacy `call.invite`/`rtc.*` frames still exist in the gateway (rate limit 200 frames/s/conn, org+block checks) but no UI path sends them. |
| **Media quality** | Capture 720p, simulcast `[h180, h360]` + h720, `adaptiveStream`, `dynacast`, audio preset *speech*, `dtx`, `red` (`useCallRoom.ts:552-585`). Sensible. **No client-side stats are collected** (no `getStats`, loss, jitter, RTT, freeze, candidate type). Server side exposes `livekit_*` jitter/drop/quality gauges and a calling dashboard (`infra/observability/dashboards/calling.json`, includes a synthetic call). Zero rooms/participants right now ⇒ no live quality sample. |
| **Connectivity fallback** | `rtc.tcp_port: 7881` (open in ufw) is the only fallback. `turn.enabled: false` in LiveKit; coturn listens on 3478 only, no TLS, and is not used by livekit-client. A network that blocks UDP **and** non-443 TCP gets no media. [CODE] Whether that affects real users is **unknown** (needs ICE-type telemetry). |
| **Participant sync** | Authoritative state is Postgres (`call_participants`), fed by LiveKit webhooks (`MarkJoinedFromSFU`/`MarkLeftFromSFU` with `session_id` to ignore stale leaves) and sweepers every 30 s (overdue/hostless/abandoned/empty conferences) and 2 s (ring timeouts). Webhook URL is the **public** domain (`livekit.yaml:98`), so SFU→messaging callbacks traverse DNS, TLS, Caddy and the WAF; an edge outage loses lifecycle events until sweepers reconcile. |
| **Lifecycle** | Ghost-participant and orphan-room handling is unusually thorough (webhook + sweeper + `empty_timeout: 120`). Two `could not close the room after ending the call` errors in 24 h (unclassified). |
| **Group scalability** | See below. |

### 8.3 Group-call arithmetic (estimates, SFU not mesh)
Each publisher sends up to 3 simulcast layers (≈ 0.15 + 0.5 + 1.5 Mbps ≈ 2.1 Mbps up at full layers; `dynacast` drops unwatched layers). Per receiver: (N−1) streams at the layer matching tile size. SFU egress ≈ N·(N−1)·b where b≈0.3–0.5 Mbps for grid tiles:

| N | SFU egress (b=0.4) | per-client downlink | Mesh upload per client (for comparison, 1.5 Mbps ×(N−1)) |
|---|---|---|---|
| 4 | ≈ 5 Mbps | ≈ 1.2 Mbps | 4.5 Mbps |
| 10 | ≈ 36 Mbps | ≈ 3.6 Mbps | 13.5 Mbps |
| 25 | ≈ 240 Mbps | ≈ 9.6 Mbps | 36 Mbps |
| 50 | ≈ 980 Mbps | ≈ 19.6 Mbps | n/a |

A 2-vCPU limit forwards "a few hundred streams" per the compose comment (an unmeasured claim). Current usage is ≤ a handful of participants; **no SFU change is justified by data today**. The UDP range 50000-50200 caps media ports at ~200 per node; a 25-person room with separate up/down transports needs well under that, but several concurrent large rooms would not.

---

## 9. Performance, scalability and backpressure assessment

**Measured idle footprint** (7 sockets): 116 goroutines, 89 FDs, 28.8 MiB RSS; Redis p95 0.93 ms; gateway CPU ≈ 4 %. The compose file claims 64 KiB marginal memory per socket (measured at 4,000 idle sockets) and sizes `WS_MAX_CONNECTIONS=12000` from it; **not re-measured here**. [CODE]

**Host.** 8 cores, 23 GiB, **6.3 GiB of 8 GiB swap in use**, load ≈ 3.5; prod and dev stacks share it, including two Kafka brokers (≈ 1 GiB each) and two Postgres/Redis. Swap-in during a 3 s sample was ≤ 164 pages/s (not thrashing at that instant) but any latency-sensitive tier (Redis, Kafka page cache) can be paged out. [RUNTIME]

### 9.1 Scenario table (all predictions are **[HYPOTHESIS]** until validated)

| # | Scenario | Likely first failure point | Telemetry needed | Expected recovery |
|---|---|---|---|---|
| 1 | Normal messaging | Outbox tick (F-03) | e2e histogram | n/a |
| 2 | Message burst | Single consumer goroutine across 5 topics; per-recipient sequential Redis writes (F-12) | consumer lag, `ws_fanout_*` | drains; no loss |
| 3 | Large channel (N members) | k-th member waits k×~1 ms; 500 members ≈ +0.5 s tail; whole stream blocked meanwhile | per-event fan-out duration | — |
| 4 | High concurrent sockets | memory (64 KiB/socket claim → 12 000 ≈ 770 MiB of a 1 GiB limit) then presence O(N) (F-10) | RSS, `ws_connections` | cap rejects with 1013 |
| 5 | Simultaneous call initiation | Postgres + Kafka path (ring is an event) | call setup histogram | fine at current scale |
| 6 | Several group calls | SFU CPU (2 vCPU) and UDP range | `livekit_*` | add node (needs Redis reachable from host net) |
| 7 | Mass reconnect (already happens on every deploy) | presence broadcasts O(N²), snapshot O(N) bytes per hello, 21-root REST stampede over HTTP/1.1, hydrate HTTP | gateway CPU, Redis ops by purpose, REST p99 | cap 1013 + client backoff |
| 8 | Kafka unavailable | events queue in PG (deployed: quarantined after ~5 min) | outbox age (does not exist) | HEAD: drains on recovery |
| 9 | Redis unavailable/slow | **all fan-out blocks** on first event; presence stale (F-09) | `ws_fanout_retries_total`, `WSGatewayOutboxWriteErrors` | resumes automatically |
| 10 | PG latency up | message send (lock + encrypt in tx), poller claim tx held across Kafka write | handler p99, `pg_stat_activity` | pool limit 10/svc replica |
| 11 | Slow recipient | shed at 64 buffered frames, replay on reconnect (works as designed) | `ws_connections_shed_total` | automatic |
| 12 | Gateway restart under load | all clients back in ~1.3 s; dedupe + group id matter (F-07) | reconnect rate | seconds |
| 13 | Rolling deploy under load | impossible with one gateway | — | needs routed mode + ≥2 gateways |
| 14 | One overloaded gateway of N | n/a (N=1); in broadcast mode every node does all work | — | — |

---

## 10. Security and tenant-isolation findings

| Control | Result |
|---|---|
| User auth | EdDSA JWT via cached JWKS (5 min refresh), issuer check, 30 s skew. `exp` re-checked every 20 s. [CODE] |
| Revocation | `session.revoked` Kafka consumer force-closes matching sockets (per-node, non-stable group by design). |
| Origin | Strict exact match; fail-closed on empty (this is also F-01). |
| Subscription authz | There is no client-driven subscribe: recipients are computed server-side per event type (`contract.go`), so a client cannot subscribe to a channel. `"subscribe"` frames are ignored. |
| Sender spoofing | Gateway stamps `fromUserId` and `fromName` from verified claims; client fields ignored (`signal/dispatcher.go:243-246`, `conn.go:507-519`). |
| Cross-org signalling | `peerAllowed` requires the peer online **in the sender's org**; positives cached 3 s (cannot manufacture a denial). Block list enforced on invites and (cached 5 s) on every relayed frame. |
| Call events across orgs | Intentionally span orgs for link-joined meetings; membership decided by messaging-svc. |
| Presence query | `/presence/query` is **not org-filtered** (documented decision; requires knowing the id). P3. |
| Internal push | Shared `WS_GATEWAY_INTERNAL_TOKEN` (constant-time compare) + optional Ed25519 caller identity. **Prod log: `WS_GATEWAY_PUSH_SIGNING_KEY not set; using deprecated shared-token+header-only`** [RUNTIME]. Every app service receives every secret from one merged env file (`docker-compose.prod.yml:~103-110` comment). Hence any compromised service with network reach to `ws-gateway:8080` can deliver an arbitrary payload to any connected user; the handler performs no per-recipient authorization (documented residual risk). Caddy does not route `/internal/*` (checked). **F-16, P2.** |
| Rate limiting | Only `rtc.*`/typing/`call.*` frames are limited (200/s/conn). `hello`, `message.ack`, `auth.renew`, `ping` are unthrottled; `hello` costs O(online users in org) + replay + possible HTTP hydrate (F-14). |
| Payload limits | 32 KiB read limit; ack batch ≤64; presence query ≤500 ids; outbox event ≤ 1 MiB − 16 KiB (HEAD). |
| TURN credentials | HMAC-SHA1 REST scheme, TTL 3600 s, username embeds user id; issued only to authenticated users; coturn denies RFC1918/loopback peers. Fine, currently unused. |
| Data at rest in transit | Message bodies are encrypted at rest in `messages`, but the `MessageCreated` event carries `Body` in plaintext through the Postgres `outbox.payload`, Kafka (7-day retention) and live frames. Redis replay stores only a 33-byte reference for `message.created`. Whether outbox rows are pruned promptly is governed by `prune-event-tables` (not inspected). **Compliance question, not a real-time defect — flagged for follow-up (F-24).** |
| TLS/WAF | WAF in blocking mode; 24 h log shows scanner traffic blocked (`.git/config`, anomaly score), no false positives noted. `/ws` deliberately bypasses the WAF. |

No cross-tenant data exposure path was found in the traced code. Items needing runtime tests are in §17.

---

## 11. Observability gaps

**Exists and is good:** gateway counters for rejections, sheds, send-buffer depth, fan-out consumed/delivered/discarded/retries, outbox write results, replay truncation, Redis op latency by purpose, push results, TURN offered/unavailable; messaging outbox published/dead-lettered + standing dead-letter gauge; call attempt/failed/connected/dropped/reconnect/setup; LiveKit and coturn exporters; calling dashboard with synthetic call; alert rules for Redis memory/writes rejected, Kafka lag, gateway caps/shed/outbox errors/Redis slow/TURN unavailable, outbox dead-letter and not-draining.

| Gap | Impact |
|---|---|
| **No end-to-end delivery latency** (client-measured) and no stage timing for commit→poll→publish→consume→push | Cannot answer "why was this message late". |
| **No outbox age metric** (oldest unpublished); `OutboxNotDraining` needs 10 m rate window + 15 m `for` ≈ 25 min to fire | A stalled poller is invisible for 25 minutes. |
| **No connect/disconnect/close-reason counters, reconnect rate, ping-failure count** | The 5-minute flap (F-02) and 2,197 rejections were only visible from raw logs. |
| **No client WebRTC stats / ICE candidate type / failure reason** | Media quality and TURN need are unknowable. |
| **Loaded Prometheus config is stale** (F-08) | Rates/quantiles for every replicated service are wrong. |
| Orphaned Kafka groups (11 broadcast + 10 revoke) report non-zero lag forever | Alert noise: `KafkaConsumerLagHigh` sums per group; permanent lag hides real lag. |
| Shutdown close reason mislabelled as "send buffer full" | Misleads incident response. |
| No trace/correlation id from HTTP request → outbox row → Kafka header → gateway → client | The code propagates W3C trace context through Kafka headers (good) but `/ws` is deliberately excluded from `otelhttp`, and no `eventId`-keyed latency span exists. |

**Recommended:** histograms keyed by event *type class* (not user/message ids): `msg_commit_to_publish_seconds`, `msg_publish_to_gateway_seconds`, `msg_gateway_to_socket_seconds`, `msg_e2e_client_seconds` (client reports `receivedAt − occurredAt` bucketed, with a server-time offset estimate); `ws_closes_total{reason}`, `ws_handshakes_total{result}`, `ws_reconnect_total`; `outbox_oldest_unpublished_seconds`; client `webrtc_*` samples every 5 s during calls (RTT, loss, jitter, bitrate, freezes, candidate-type, ICE state). Keep `userId/messageId/connId` out of labels.

---

## 12. Weighted 100-point scorecard

Scores are conservative: points are earned only for behaviour verified in code **and** (where measurable) at runtime. Intent, config variables, and HEAD-only fixes (not deployed) earn nothing.

| Category | Max | Score | Range | Basis |
|---|---:|---:|---|---|
| Real-time messaging latency & correctness | 20 | **6** | 4–9 | **+** atomic commit+outbox, ack-after-commit, idempotent consumers, client dedupe, bounded buffers. **−** measured outbox p50/p95 alone miss targets; no e2e metric; desktop class cannot connect; periodic 1 s dead window every ≤5 min. |
| Connection lifecycle & reconnection | 10 | **4** | 3–6 | **+** ping/pong both ways, caps, shed, cleanup ordering, revoke. **−** forced expiry flap, no proactive renew, weak jitter, attempt reset on open, empty-Origin rejection, no draining/rolling deploy. |
| Delivery guarantees & failure recovery | 15 | **8** | 6–10 | **+** transactional outbox, commit-after-work, replay with truncation flag, REST resync on reconnect. **−** deployed 600-attempt quarantine; deploy gap; RF=1; Redis-coupled fan-out; poison-pill projector with no DLQ. |
| Video/audio calling & WebRTC quality | 15 | **5** | 3–9 | **+** SFU with simulcast/dynacast/DTX/RED, version pin, webhook+sweeper lifecycle, server-side call metrics. **−** zero client media telemetry, single SFU node, no TURN/TLS fallback, no sample of real call quality, legacy dead stack. |
| Scalability & backpressure | 10 | **4** | 3–6 | **+** per-socket and node caps, shed policy, measured per-socket memory claim (unverified here). **−** broadcast singleton, serial fan-out, O(N) presence, co-resident dev stack, swap pressure. |
| Security & tenant isolation | 10 | **7** | 6–8 | **+** strong claim-derived routing, origin policy, signed-push option, constant-time compares, block checks. **−** push signing unset in prod, merged secrets, unthrottled control frames, token in URL. |
| Observability & incident response | 10 | **5** | 4–6 | **+** broad metric/alert set, calling dashboard, synthetic call. **−** stale Prometheus config, no e2e/stage latency, no close-reason metrics, 25-min stall detection, orphan-group noise. |
| Deployment resilience & operations | 10 | **4** | 3–6 | **+** image tags pinned, health-gated deploy, backups with restore-test timers, per-service limits. **−** single host/broker/Redis/SFU/gateway, prod+dev co-resident, no rolling deploy, swap in use, Prometheus not reloaded after config change. |
| **Total** | **100** | **43** | **35–52** | |

**Criteria to earn the remaining points** (illustrative, verifiable):

- *Messaging 20:* client-measured p50 ≤ 100 ms / p95 ≤ 250 ms / p99 ≤ 1 s over ≥ 10 000 samples for 7 consecutive days; zero empty-Origin rejections from first-party clients; no forced closes except real expiry/revocation.
- *Connection 10:* sockets live ≥ 30 min median; reconnect storm of 100 % of clients completes with ≤ 1 % failures and gateway CPU < 70 %.
- *Delivery 15:* Kafka outage injection of 30 min loses 0 events and reorders none within a conversation; no consumer wedged for > 5 min by a single event; deploy gap = 0 events.
- *Calling 15:* ≥ 98 % ICE success and ≥ 95 % of 5-min windows with loss < 2 % / freeze < 1 s over 4 weeks, by network class; ICE type breakdown known.
- *Scalability 10:* load test shows first bottleneck above the planned size with ≥ 30 % headroom; fan-out of a 1,000-member message ≤ 250 ms p95.
- *Security 10:* signed push in prod; per-frame limits; replay/forgery tests pass.
- *Observability 10:* every SLO in §13 has an alert with burn-rate; outbox-age alert fires in < 2 min of stall.
- *Deployment 10:* ≥ 2 gateways with routed mode; zero-drop rolling deploy rehearsed; prod isolated from dev.

---

## 13. Proposed SLOs and benchmarks (provisional)

All latency SLOs are **client-observed**: from the sender's submit (client clock converted to server time via an NTP-style offset estimate sampled on connect) to the recipient's `onmessage` completion, for **connected** recipients only; offline recipients are tracked separately. Healthy-network assumption: same-region client, RTT < 50 ms, no packet loss.

| SLI | Workload / boundary | Proposed SLO | Sample size & window | Error budget | Alert |
|---|---|---|---|---|---|
| Message acceptance | POST → 2xx, text ≤ 8 KiB | p99 ≤ 300 ms, ≥ 99.9 % success | ≥ 5 000 / 30 d | 0.1 % | burn-rate 14.4× (1 h) page, 6× (6 h) ticket |
| Message delivery p50/p95/p99 | submit → recipient receipt | 100 ms / 250 ms / 1 s | ≥ 10 000 / 7 d rolling | 1 % > 1 s | p95 > 250 ms for 15 m |
| Delivery completeness | connected recipients receiving within 5 s | ≥ 99.95 % | 30 d | 0.05 % | any unrecovered gap > 60 s |
| Connection establishment | upgrade complete | p95 ≤ 500 ms; ≥ 99.5 % success (first-party clients) | 24 h | 0.5 % | success < 99 % 10 m |
| Socket stability | forced-close per socket-hour | ≤ 0.2 (expiry/revocation excluded when renewal works) | 24 h | — | > 1 |
| Reconnection | close → `replay.done` | p95 ≤ 3 s, p99 ≤ 8 s | all reconnects, 7 d | 1 % | p95 > 5 s |
| Cross-gateway propagation | event at consumer → socket on other node | p99 ≤ 100 ms | after routed mode | — | p99 > 250 ms |
| Recovery after outage | gap events recovered after dependency heals | 100 %, ≤ 60 s after recovery | per drill | 0 | any miss |
| Call setup | token request → Connected | p50 ≤ 2 s, p95 ≤ 5 s | ≥ 200 calls / 30 d | 5 % > 5 s | p95 > 8 s |
| Invite delivery | ring created → callee notified | p95 ≤ 1 s | ≥ 200 / 30 d | — | p95 > 2 s |
| ICE establishment | per join | ≥ 98 % success; relay/TCP share reported | by network class | 2 % | < 95 % |
| Media continuity (720p grid, ≤ 8 participants, 1.5 Mbps down, ≤ 100 ms RTT, ≤ 2 % loss) | per 5-min window | audio gaps ≤ 1/10 min; video freeze ≤ 1 s; ≥ 24 fps delivered at selected layer | ≥ 500 windows / 30 d | 5 % | freeze rate × 2 baseline |
| Media recovery | after 5 s of 10 % loss | audio < 2 s, video < 5 s | synthetic | — | regression |
| Resource | gateway CPU < 70 %, RSS < 80 % of limit, Redis p99 < 5 ms, event-loop equivalent (goroutine count) trending | continuous | — | — | thresholds |
| Availability | `/ws` handshake success + `/readyz` | 99.9 % monthly | 30 d | 43 min | page |

**Feasibility of the proposed messaging targets.** Single-region, single-host: the network and server-side stages other than the poller are tens of ms by estimate, so 100/250/1000 ms is **feasible** once the 500 ms tick is removed; it is **not** feasible with the current poller (measured p50 159 ms). Cross-region or mobile-network clients will add RTT and should be reported in separate cohorts.

---

## 14. Findings ranked by severity

Confidence: H = high, M = medium, L = low. "Telemetry" = whether production telemetry is needed to confirm.

### P0

**F-01 — Non-browser clients are rejected at the WebSocket handshake** · conf H (mechanism) / M (affected population) · telemetry: client-class counts
- *Services:* ws-gateway, desktop app (and possibly mobile).
- *Files:* `services/ws-gateway/internal/server/server.go:66-102,467-481`; `apps/desktop/src/main/ws-process.ts` (constructs `WsClient` with `WebSocketImpl: NodeWebSocket`, no origin); `packages/shared/src/ws-client/WsClient.ts:275-277`; test `origin_test.go:26` asserts empty Origin is rejected.
- *Evidence:* [PROBE] a Node `ws@8.21.0` client against a local server presents **no** `Origin` header. [RUNTIME] gateway logs: 2,197 `ws origin rejected origin=""` in 24 h versus 518 successful connects; inter-arrival gaps 0–35 s (the client backoff cap with jitter), volume 190–330/h in working hours and 46–110/h off-hours. The desktop renderer opens **no** socket of its own when `config.eventSource` is set (`queryBridge.tsx:229-238`), so the utilityProcess socket is its only real-time channel.
- *Root cause:* the Origin policy was designed around the Chromium renderer's `null`/`file://` origins; the Electron main-side `ws` client was not considered.
- *Symptoms:* desktop users (including Microsoft Store builds) get no live messages, rings, presence or task updates; things appear only after a refetch/poll. Mobile (React Native) unverified.
- *Trigger:* every desktop launch. *Impact:* an entire client class degraded; probably a primary driver of "5/100" for desktop users.
- *Remediation:* have the utilityProcess client send an allowed `Origin` (the `ws` constructor accepts `{ origin }`; `app://…` already matches the policy) — smallest, keeps fail-closed. Do **not** relax the empty-Origin rule server-side without an additional client-type credential. Add `ws_handshakes_total{result,reason}`.
- *Dependencies/risks:* desktop rebuild/redistribution (Store review); old installs stay broken unless the server offers a compatibility path (a signed, short-lived `?cid=` or `Sec-WebSocket-Protocol` marker for desktop). *Verification:* §17 T-05. *Complexity:* S (client) / S–M (compat).

### P1

**F-02 — Every web/desktop socket is force-closed at token expiry (~5 min); renewal is never initiated** · conf H · telemetry: no
- *Files:* `conn.go:280-285` (expiry close), `conn.go:404-420,408` (`auth.renew`/`token.refresh.required`), `WsClient.ts:382-387,293,507-531`, `auth-svc/app/config.py:31` (`jwt_access_ttl_seconds=300`), `.env.prod.example:210`.
- *Evidence:* [RUNTIME] 455/513 disconnects are `ws closing: token expired`; lifetimes min 40 s, p50 240 s, p90 240 s, max 300 s. [CODE] the only sender of `token.refresh.required` is the failure branch of `auth.renew`; the only sender of `auth.renew` is the reply handler. Nothing starts the exchange.
- *Mechanism and consequences, per cycle (each ≤ 5 min per active client):* close → `RemovePresence` + `presence.offline` broadcast to the whole org if last socket (`conn.go:128-141`) → client backoff ≥ 1 s → `/auth/refresh` (a rotating-refresh request each time) → handshake → `presence.online` broadcast → `hello` → org-wide presence snapshot → replay (+ hydrate HTTP) → `watchReconnectResync` invalidates 21 query roots 1 s later (`reconnectResync.ts:18-44`) ⇒ REST refetch of every active screen over HTTP/1.1.
- *Symptoms:* brief "offline"/avatar flicker for colleagues, toasts suppressed as replay, events delayed ≥ 1–2.3 s when they land in the gap, steady background REST load, battery/CPU on laptops. *Impact:* the dominant steady-state source of real-time jitter; also multiplies presence and REST load ∝ users/300 s.
- *Remediation:* server sends `token.refresh.required` at `exp − 60 s` on the existing ping tick (both halves already coded and tested) **or** client timer at `exp − 60 s`. Then also (a) do not reset `attempt` until the socket has been stable (≥ 30 s), (b) do not treat a transparent renewal as a reconnect (no resync), (c) debounce `presence.offline` by ~3–5 s so short reconnects do not flap. *Verification:* §17 T-06. *Complexity:* S.

**F-03 — Outbox publisher polls on a fixed 500 ms tick** · conf H · telemetry: no
- *Files:* `services/messaging-svc/internal/kafka/outbox.go:86` (ticker), `store/outbox.go:287-385` (claim tx held across produce).
- *Evidence:* [RUNTIME] publish lag p50 159 / p95 425 / p99 454 / max 482 ms (n=374, 7 d); matches uniform(0, 500 ms). Applies to **every** event type: messages, delivered receipts (a second tick on the ack path), call rings, notifications.
- *Impact:* alone exceeds the p50 target; "Delivered" badge pays ≥ 3 ticks (client 500 ms + gateway 500 ms + outbox 500 ms).
- *Remediation:* wake the poller on commit (`LISTEN/NOTIFY` or in-process signal after tx commit) with a 100–250 ms safety poll; or reduce tick to 20–50 ms (a poll on the partial index `idx_outbox_unpublished` is cheap). Keep the `SKIP LOCKED` claim. Consider publishing directly after commit with the outbox as the fallback. Avoid holding the claim transaction across a slow broker write (cap by `context.WithTimeout`). *Verification:* T-01. *Complexity:* S–M. *Risk:* more poller queries; two replicas × fast poll — measure.

**F-04 — Task-inbox projector is wedged by a permanently failing event (no DLQ, unbounded retry)** · conf H · telemetry: confirmed
- *Files:* `internal/kafka/task_projection.go:71-103,199`; `internal/kafka/skip.go` (only data-class DB errors are skipped); `internal/store/mail_task_assignment.go:76-81` (plain error "assignee … has no projected email", commented as a transient race "not expected to last").
- *Evidence:* [RUNTIME] 2,537 `task projector write failed` / `handler failed, retrying` in 24 h from 2026-10-22 07:54 → 23 05:01, one error text; consumer group `messaging-svc-inbox-tasks` shows lag stuck at 6 and 7 on `task.events.v1` partitions 3 and 7 (all others 0).
- *Impact:* every task event behind those two offsets on those partitions is not projected into the unified inbox (head-of-line blocking) for >21 h and counting; classic "failed work classified as retryable".
- *Remediation:* bounded retry (e.g. 5 attempts / 2 min) then park in a DLQ topic and commit; treat "no projected email" as skip-with-reconcile (task mail is a side effect; the inbox row should still project); fix the assignee's projection (backfill). Alert on per-partition lag age > N min. *Verification:* T-12. *Complexity:* S–M.

**F-05 — Prod real-time path is a single-host, single-instance stack shared with a dev stack** · conf H · telemetry: no
- *Evidence:* [RUNTIME] one host; prod and dev containers co-resident (`task-board-*` and `task-board-prod-*`, 9–10 days of uptime, a dev `sticky-relay` crash-looping); swap 6.3 GiB/8 GiB used; load 3.5/8. [CODE] one gateway (compose header), Kafka RF=1 single broker, Redis single with `noeviction`, LiveKit single node.
- *Impact:* any restart/OOM/disk event on the host or on the gateway is a platform-wide outage; every deploy is a mass reconnect; dev workloads compete for CPU/RAM/page cache with prod Kafka/Redis/Postgres.
- *Remediation (incremental, not a rewrite):* move dev off the prod host immediately; enable ≥2 gateways in `routed` mode + `delivery-svc` (already built) with per-replica advertise addresses; Kafka to 3 brokers or managed; accept Redis single with AOF but monitor memory; LiveKit second node requires a Redis reachable from the host network. *Complexity:* L overall; "move dev off-box" is S.

**F-06 — Deployed outbox quarantines after ~600 failed drains (~5 min)** · conf H (code), M (that deployed == `e185cfd` content) · telemetry: image digest check
- *Files:* `git show e185cfd:Bliss-Work/services/messaging-svc/internal/kafka/outbox.go:56,116`; fixed at HEAD by `20f6311`.
- *Impact:* a Kafka outage ≥ ~5 min turns accepted user actions into quarantined, never-published events. Zero today.
- *Remediation:* deploy HEAD **together with** the migration `0040` ordering already prepared; see F-07 first. *Verification:* `outbox_reliability_db_test.go` exists at HEAD (not run here); T-02.

### P2

**F-07 — Event loss window on every gateway recreate; first rollout of HEAD repeats it** · conf H · 
- *Evidence:* [RUNTIME] 12 `ws-gateway-<container-id>` groups, 11 orphans; startup log warns the hostname-derived group "starts at the tip". [CODE] `config.go:196-216`, `fanout.go:92`, `main.go:194-219`. Because the gateway is the *only writer of the replay outbox*, skipped events are in neither live delivery nor replay (REST resync heals lists; toasts/rings are lost).
- *HEAD fix:* `WS_BROADCAST_GROUP_ID` defaults to `ws-gateway-prod`; **that group does not exist yet**, so its first start begins at `LastOffset` (tip) — the same hole once more unless offsets are seeded (the compose comment says so).
- *Remediation:* before rolling HEAD, create group `ws-gateway-prod` with offsets copied from the live group (`kafka-consumer-groups.sh --reset-offsets --to-offset` / copy) during a quiet window; then delete 11 orphan broadcast and 10 orphan revoke groups. *Complexity:* S (runbook). 

**F-08 — Running Prometheus uses a stale config; rate-based metrics for all 2-replica services are corrupted** · conf H · 
- *Evidence:* [RUNTIME] `/api/v1/status/config` shows `static_configs: [auth-svc:8001]` etc. with `prometheus_config_last_reload_success_timestamp_seconds=1790674589` (2026-09-29), while the mounted `prometheus.yml` (mtime 2026-10-08) uses per-replica `dns_sd_configs` (7 occurrences, verified inside the container). One series per service name ⇒ two replicas' counters interleave behind Docker DNS round-robin. Symptom: auth-svc `/metrics` shows ~54 req/s in Prometheus versus ~0.2 req/s in the container's own access log.
- *Impact:* `ServiceHigh5xxErrorRate`, `OutboxNotDraining`, call metrics, `http_requests_total` dashboards are unreliable; I deliberately did not use them. ws-gateway/Kafka/Redis/LiveKit series (single-instance) are trustworthy.
- *Remediation:* `curl -X POST /-/reload` or recreate Prometheus; add a CI/deploy check comparing the loaded config hash to the repo; same single-file bind-mount trap as the Caddyfile. *Complexity:* XS.

**F-09 — Live delivery is coupled to Redis availability** · conf H · 
- *Files:* `fanout.go:177-195,205-277`. If any recipient's outbox write fails after 3 attempts the whole event is retried indefinitely (100 ms→5 s) and the offset is not committed; the consumer never advances to the next event. Live `Fanout` still happens on each retry, but only for the **current** event.
- *Impact:* Redis down, `OOM command not allowed` at `maxmemory 2gb`/`noeviction`, or a slow Redis ⇒ real-time stops for everyone though sockets are healthy. This is a deliberate no-loss trade; it just should not be total.
- *Remediation:* bound per-event blocking (e.g. > 2 s ⇒ push live now, persist asynchronously, keep the offset uncommitted), and alert on `ws_fanout_retries_total` rate > 0 for > 30 s. Add Redis memory headroom alert (exists) with a paging threshold. *Complexity:* M.

**F-10 — Presence cost is O(online users in org) per transition and per hello** · conf H (code) / M (impact) · 
- *Files:* `presence/presence.go:111-145`, `store/presence.go:275-287`, `conn.go:602-613`.
- *Mechanism:* each online/offline transition does `ZREMRANGEBYSCORE + ZRANGEBYSCORE` over the org set and pushes one frame to every online member. With F-02, each user causes two transitions per 5 min. [HYPOTHESIS, arithmetic]: 1,000 online ⇒ ~6.7 transitions/s ⇒ ~6.7k frames/s; 5,000 online ⇒ ~33 transitions/s ⇒ ~167k frames/s on one 1-vCPU gateway. The hello snapshot is ~37 B per online user (e.g. 185 KB at 5,000) per connect.
- *Remediation:* fix F-02 first; debounce offline; send deltas/subscription-scoped presence (the code already ships `/presence/query` for visible ids); cap snapshot size. *Complexity:* M.

**F-11 — Reconnect-storm shape is weak** · conf M · 
- 0–30 % jitter only, first retry 1–1.3 s, `attempt` reset on `onopen` (so a connect→"replay unavailable"→close loop never backs off), plus 21-root REST stampede via HTTP/1.1. `WsClient.ts:293,513-514`, `reconnectResync.ts`. *Remediation:* full jitter (0..base), keep growth until a socket survives ≥ 30 s, spread resync over 5–10 s, serve REST over h2 if the Extended-CONNECT issue is fixed or move only `/ws` to an h1 listener while the API gets h2. *Complexity:* S–M.

**F-12 — Broadcast fan-out is serial per recipient and persist-before-push** · conf H (code) / M (impact) · 
- `fanout.go:234-272` performs `AppendOutbox` (TxPipeline, 3 round trips) then `hub.Fanout` for each recipient in sequence on a single goroutine shared by 5 topics; `AppendOutboxMulti` (pipelined) exists and is used only by the routed `router.go:124`. [HYPOTHESIS] 500-member channel ≈ +0.5 s tail at Redis p95 0.93 ms and blocks all other events meanwhile. *Remediation:* use `AppendOutboxMulti` once per event, push live first or concurrently, one consumer goroutine per partition. *Complexity:* S–M.

**F-13 — `readLoop` performs blocking dependency calls inline** · conf M (code) / L (impact until fault-injected) · 
- `conn.go:334-353,593-668` (hello: Redis + hydrate up to 3×5 s), `conn.go:550-568` + `blocklist.go:33` (2 s HTTP per cache miss on `call.invite`/typing). The server ping (`conn.go:286`) needs a concurrent reader to see the pong; a read loop blocked > 10 s trips `ping failed` ⇒ close ⇒ reconnect ⇒ another hello ⇒ more hydrate load (feedback loop when messaging-svc is degraded). *Remediation:* run `onHello`/call handling in a per-connection worker with a bounded queue; keep `readLoop` pure. *Complexity:* M. Needs fault injection to confirm.

**F-14 — Unthrottled control frames** · conf H · 
- `hello`, `message.ack`, `auth.renew`, `ping` are outside the 200/s limiter (`conn.go:379-430`). An authenticated client can loop `hello` (each: Redis org-set read, snapshot, replay, possible HTTP). *Remediation:* per-connection token bucket on all frames; at most one `hello` per connection per N seconds. *Complexity:* S.

**F-15 — Call connectivity fallback and call-quality visibility** · conf M · telemetry required
- `livekit.yaml:25,124`: TCP/7881 fallback only, TURN disabled; coturn (no TLS, port 3478) is not consumed by LiveKit. No client media stats exist. *Remediation:* collect ICE type/failure + 5 s stats first (T-09); then, if relay need is shown, enable LiveKit TURN/TLS on 443 (or route 7881 through 443). *Complexity:* S (telemetry) / M (TURN).

**F-16 — Internal-push trust model is a shared secret in one merged env file; signing key unset in prod** · conf H · 
- [RUNTIME] startup warning; [CODE] `push.go` header comments (residual risk: no per-recipient authorization). *Remediation:* provision `WS_GATEWAY_PUSH_SIGNING_KEY`/verify keys, restore per-service env scoping for `ws-gateway`/`delivery-svc` callers, network-policy `ws-gateway:8080/internal/push` to the two legitimate callers. *Complexity:* S–M.

**F-17 — HEAD's retry-forever outbox has head-of-line risk for non-size permanent failures** · conf M · 
- `store/outbox.go:287-385` orders by `created_at`; a single row that can never publish (absent topic, broker policy rejection) now blocks every event platform-wide, by design of `20f6311` (`MaxAttempts` removed). Oversize is rejected before commit (`marshalOutboxPayload`), which is good. *Remediation:* validate `topic` against a known set at insert; at boot, verify topics exist; per-topic claim so one topic cannot starve others; alert on `outbox_oldest_unpublished_seconds`. *Complexity:* S–M.

**F-18 — No end-to-end or per-stage latency measurement, no outbox-age metric, no client QoS** · conf H · see §11. *Complexity:* M.

### P3

- **F-19** Graceful shutdown closes sockets with reason "send buffer full" (`conn.go:255-258`) and exits before close frames are guaranteed flushed (`main.go:300-311`). *S.*
- **F-20** Client queues `message.ack` for its **own** `message.created` echo (`WsClient.ts:443-445`, comment says "not authored by me"); messaging-svc drops self-deliveries after a bypass-RLS tx (`receipts.go:125-135`) — one wasted HTTP+tx per sent message batch. *XS.*
- **F-21** Legacy P2P call stack mounted but unreachable (`AppShell.tsx:150`, `useCall.tsx`, `callManager.ts`, gateway `call.*`/`rtc.*` frames, `/turn-credentials`, coturn). Dead attack/maintenance surface. File transfer still uses it (STUN-only, Google STUN). *Remove after deciding file-transfer's future.*
- **F-22** Replay cursor = max `occurredAt` seen; an inverted-`occurredAt` event missed by a disconnect is skipped by replay (healed by REST resync for state; toasts lost). A monotonic per-user sequence is the structural fix. `WsClient.ts:447-450`, `store/outbox.go:112-210`. *M, low priority.*
- **F-23** JWT in `?token=` (browser limitation); ensure no future access log/APM captures `/ws` query strings; prefer a one-time ticket endpoint. *S.*
- **F-24** Message body travels in plaintext in the Postgres outbox payload and Kafka (7-day retention) even though `messages.body` is encrypted at rest (`events.MessageCreated.Body`, `messages.go:696-716`). Compliance review, not a real-time defect. *M.*
- **F-25** Documentation drift (compose comments cite 7-day/2000-entry outbox and `maxReplayHard (2000)`; code: 24 h/100). *XS.*
- **F-26** 11 orphan broadcast + 10 orphan revoke consumer groups retained on the broker; they inflate `kafka_consumergroup_lag` forever. Covered by F-07 runbook.

**Shared causes (one cause, many symptoms)**

| Cause | Symptoms linked |
|---|---|
| Token expiry without renewal (F-02) | periodic delay, presence flicker, toast suppression, REST bursts, auth-svc refresh load, replay/hydrate load |
| Fixed 500 ms outbox tick (F-03) | slow messages, slow "Delivered", slow call rings/notifications |
| Empty Origin rejection (F-01) | "desktop never updates live" |
| Single-host/single-instance topology (F-05, F-07) | outage-on-deploy, event gaps, no rolling restart |
| No measurement (F-08, F-15, F-18) | inability to localise call quality, latency, or stalls |

---

## 15. Root-cause analysis and confidence

| Reported symptom | Most likely cause(s) | Confidence | What would change my mind |
|---|---|---|---|
| Messages arrive late (web) | Outbox tick (≈ 160–425 ms measured) + 1–2.3 s gap at each ≤5 min forced reconnect (F-02) | **High** that these exist; **medium** that they alone explain "5/100" | Client-measured e2e histogram showing a tail not explained by them |
| Desktop messages arrive late/never live | Empty-Origin rejection (F-01) | **High** mechanism, **medium** population | Desktop clients showing successful handshakes in gateway logs |
| Real-time "unreliable" (flicker, missed toasts) | F-02 flap + presence broadcasts; deploy gaps F-07 | **Medium–High** | Presence/flap counters after fix |
| Video-call not smooth | **Unknown.** Candidates: client CPU/network, no TURN-TCP-443 fallback for restricted networks, single SFU on a shared busy host, unmeasured simulcast adaptation | **Low** (no media data) | `getStats` samples, ICE type, `livekit_*` during a call |
| Platform instability on deploys | Single gateway + hostname group id | **High** | — |

I did not find evidence that WebSockets *as a transport* are the problem, nor that Kafka, Redis or Postgres are saturated: Kafka lag on live groups is 0 (the live gateway group has none), Redis p95 ≈ 1 ms, outbox is empty, gateway CPU ≈ 4 %.

---

## 16. Remediation roadmap

Ordered by impact × urgency × dependency × risk. Nothing here is a rewrite.

### Phase A — Critical correctness and security
| | |
|---|---|
| **Findings** | F-01, F-04, F-06, F-07, F-16, F-02 (protocol half) |
| **Work** | (1) Desktop `ws` client sends allowed Origin; add `ws_handshakes_total{result}`. (2) Server-initiated `token.refresh.required` at exp−60 s. (3) Seed `ws-gateway-prod` group offsets, then deploy HEAD (outbox retry + 0040 + group id); delete orphan groups. (4) Bound projector retries + DLQ; fix the one assignee projection; skip-and-reconcile the missing-email case. (5) Provision push signing keys; restrict `/internal/push` network reach. |
| **Files/services** | `apps/desktop/src/main/ws-process.ts`; `ws-gateway/internal/server/conn.go`; `messaging-svc/internal/kafka/task_projection.go`, `skip.go`; compose/env; Kafka admin |
| **Dependencies** | (3) requires a quiet window and offset copy before HEAD deploy; (1) needs desktop release (Store review). |
| **Complexity / impact** | S–M / removes the two largest user-visible defects and the largest silent-loss window |
| **Regression risks** | renewal storm if server emits to all sockets at once (jitter the lead time); wrong offset copy skips or replays events (replay is safe: idempotent) |
| **Tests** | T-02, T-05, T-06, T-12 |
| **Acceptance** | zero empty-Origin rejections from first-party builds; ≥ 95 % of sockets live > 30 min; no consumer lag stuck > 5 min; deploy loses 0 events (T-03) |
| **Rollback** | env flag for renewal; redeploy previous images; group offsets are idempotent |

### Phase B — Real-time responsiveness
| | |
|---|---|
| **Findings** | F-03, F-12, F-20, F-22 (design only) |
| **Work** | Wake-on-commit/short-poll outbox with bounded claim tx; use `AppendOutboxMulti` + concurrent live push in `fanout.handle`; per-partition goroutines; drop self-ack. |
| **Complexity / impact** | S–M / brings the server-side chain to a few tens of ms |
| **Risks** | extra DB polling; reordering inside a conversation must still follow Kafka key order |
| **Tests** | T-01, T-04, T-07 |
| **Acceptance** | stage histogram p95 commit→socket ≤ 80 ms at 100 msg/s; end-to-end SLO in §13 met |
| **Rollback** | tick interval and mode behind env flags |

### Phase C — Connection reliability
| | |
|---|---|
| **Findings** | F-02 (client half), F-09, F-10, F-11, F-13, F-14, F-19 |
| **Work** | Stable-session backoff reset, full jitter, spread resync, debounce presence offline, delta presence, move hello/call handling off the read loop, token bucket on all frames, proper shutdown close codes, bound Redis-failure blocking. |
| **Tests** | T-08, T-10, T-11 |
| **Acceptance** | reconnect storm of all clients: ≥ 99 % back < 10 s, gateway CPU < 70 %, REST p99 < 1 s |

### Phase D — Calling and media quality
| | |
|---|---|
| **Findings** | F-15, F-21 |
| **Work** | 5 s `getStats` sampling → `POST /calls/{id}/telemetry` (RTT/loss/jitter/bitrate/freezes/candidate type/ICE state), failure-stage taxonomy; dashboards by network class; decide TURN/TLS and 7881-over-443 from data; remove legacy P2P call code or fence it. |
| **Dependencies** | telemetry must precede any media architecture change |
| **Tests** | T-09 (+ real-device matrix) |
| **Acceptance** | ≥ 200 calls instrumented; quality SLOs reportable by cohort |

### Phase E — Observability
| | |
|---|---|
| **Findings** | F-08, F-18, F-26 |
| **Work** | Reload Prometheus and add a "loaded config == repo" deploy check; add metrics in §11; client e2e latency reporting; outbox-age alert (< 2 min); remove orphan-group noise. |
| **Acceptance** | each SLO has a burn-rate alert; synthetic message probe (two scripted users) runs every minute |

### Phase F — Scalability and fault tolerance
| | |
|---|---|
| **Findings** | F-05, F-17, plus §9 scenarios 3, 4, 7, 8, 9, 12–14 |
| **Work** | Dev off the prod host; routed mode with ≥ 2 gateways + `delivery-svc`; Kafka multi-broker/managed; LiveKit second node only if call load justifies; topic existence/validation for the outbox. |
| **Dependencies** | Phase E first (cannot scale what is not measured); per-replica advertise address (headless service/IP) |
| **Acceptance** | rolling deploy drops 0 sockets that reconnect < 3 s and loses 0 events (T-03, T-11) |

### Phase G — Verification and rollout
Run §17 end to end in a scratch environment (not the prod host); gate releases on the suite; staged rollout (canary 5 % → 25 % → 100 % of clients by user id hash), watch §13 SLOs and error budgets for 48 h per stage; rollback = previous images + env flags; post-deploy: compare stage histograms and forced-close rate to baseline.

---

## 17. Verification and load-test plan (not executed)

Run on an isolated environment with the real binaries (never the prod host). Retain: raw histogram dumps, gateway/messaging logs, `kafka-consumer-groups` snapshots, Prometheus range exports, and pcap/`getStats` JSON for call tests.

### 17.1 Functional, integration, failure-injection and security tests

| ID | Test | Preconditions | Method | Pass / fail | Evidence |
|---|---|---|---|---|---|
| T-01 | Outbox latency | scratch PG+Kafka+messaging-svc, 100 msg/s for 10 min | measure `published_at − created_at` and consumer receive time | p95 ≤ 50 ms, max ≤ 250 ms | histogram CSV |
| T-02 | Kafka outage 30 min | HEAD build | stop broker 30 min under 20 msg/s, restart | 0 lost, 0 quarantined, drain < 60 s, dup allowed | outbox table + consumer log |
| T-03 | Gateway recreate without loss | seeded stable group | send 50 msg/s; recreate container 5× | every event reaches recipients (live or replay), 0 gaps by `seq` | per-user seq audit |
| T-04 | Ordering & dedupe | 1 conversation, 2 replicas | 10 000 messages, kill a poller mid-run | per-conversation order by `seq`; client shows each `eventId` once | order check script |
| T-05 | Origin matrix | scratch gateway, prod config | browser, Electron renderer, Electron utilityProcess (`ws`), Node `ws` without origin, wrong origin | first-party clients 101; unknown 403 | handshake log |
| T-06 | Token renewal | 300 s TTL | idle socket for 30 min | no forced close; presence offline events = 0; `auth.renew` accepted | gateway log, presence events |
| T-07 | Large channel | 1,000-member channel | 1 msg/s for 5 min | p95 end-to-end ≤ 250 ms, no consumer stall | stage histograms |
| T-08 | Reconnect storm | 5,000 sockets from load generator | kill gateway; clients reconnect | ≥ 99 % up in < 10 s, CPU < 70 %, no hydrate error loop | gateway metrics |
| T-09 | Call quality | LiveKit + 2–8 real browsers, `tc netem` profiles (0/2/5 % loss, 50–200 ms RTT, 1–3 Mbps) | 5-min calls | per §13 media SLOs; ICE type recorded | `getStats` JSON |
| T-10 | Redis outage | scratch Redis | stop 60 s under load | live delivery continues within 2 s bound; zero loss after recovery | fan-out metrics |
| T-11 | Rolling deploy (routed mode) | 2 gateways + delivery-svc | restart one at a time under 200 msg/s | no event loss, reconnect < 3 s | audit |
| T-12 | Poison event | consumer under test | publish an event that always fails | skipped to DLQ after N tries; next events processed | DLQ + lag |
| T-13 | Slow consumer | client that never reads | push 1,000 events | shed at 64, replay on reconnect, others unaffected | `ws_connections_shed_total` |
| T-14 | Tenant isolation | two orgs, users A1/A2/B1 | B1 sends `rtc.*`, `typing`, `call.invite` to A1; forged `fromUserId`; direct `/internal/push` without token | all refused/ignored; no event crosses orgs | logs + client capture |
| T-15 | Forged/replayed frames | valid session | replay old frames, oversized frames (> 32 KiB), `hello` flood 1,000/s | limiter engages; gateway CPU bounded | metrics |
| T-16 | Expired/revoked session | revoke via auth-svc | observe socket | closed < 5 s after `session.revoked` | revoke metrics |
| T-17 | Presence accuracy | 3 users | connect/disconnect/crash (SIGKILL) | online within 1 s; offline ≤ 120 s on crash, < 5 s on clean close | event timeline |
| T-18 | Multi-device | web + desktop same user | message, read, delete | state converges on both | UI diff |
| T-19 | Call lifecycle | LiveKit + webhooks | close laptop lid/kill network/kill SFU | participant row closed ≤ grace; call ends; no ghost | DB rows |
| T-20 | Synthetic probe | two scripted users | every minute | alert fires when delivery > 1 s for 5 min | alert log |

### 17.2 Load profile (staged, stop at first significant bottleneck)

| Stage | Sockets | Msg rate | Mix | Duration | Calls | Success criteria |
|---|---:|---:|---|---|---|---|
| 0 baseline | 100 | 5/s | 90 % DM, 10 % channel(50) | 15 min | 0 | p95 ≤ 250 ms, 0 errors |
| 1 | 1,000 | 50/s | same | 30 min | 2 meetings × 6 | no queue growth; Redis p99 < 5 ms |
| 2 | 5,000 | 200/s | add channels(500) | 30 min | 5 × 8 | CPU < 70 %; shed rate < 0.1 % |
| 3 | 12,000 (planned cap) | 500/s | add reconnect churn 5 %/min | 30 min | 10 × 8 | memory < 80 % of limit |
| 4 storm | 5,000 | 0 → burst 1,000/s for 30 s | reconnect all at once | 10 min | — | recovery < 30 s |
Payloads: 80 % ≤ 300 B, 15 % ≈ 2 KiB, 5 % up to 8 KiB. Measure p50/p95/p99, error rate, CPU/RSS, queue age, Kafka lag, data integrity (per-user seq audit).

---

## 18. Production evidence

### 18.1 What I actually did to production (all read-only)
`docker ps/stats/logs/inspect`; HTTP `GET` against Prometheus (`127.0.0.1:9091`: instant queries, `/status/config`, `/targets`); `kafka-consumer-groups.sh --list/--describe` and `kafka-topics.sh --describe`; aggregate-only `SELECT` statements on `messagingdb.outbox` (state, publish lag percentiles, dead-letter count) and `calls` (counts by kind/status); `/proc/<pid>/limits`; `free`, `vmstat`, `uptime`; one local Node script in the session scratchpad to observe the `ws` client's headers (no network). Log analysis was by counting message types and timings; no message bodies, tokens or user identifiers were read or reproduced. **Not done:** no writes, restarts, handshakes, or load.

### 18.2 Evidence still required
1. Client-measured end-to-end latency distribution (needs the metric in §11), per client class (web/desktop/mobile) and network.
2. Which clients produce the 2,197 daily empty-Origin rejections (build version, platform) and whether any desktop/mobile build succeeds today.
3. Real call-quality data: `getStats` (loss, jitter, RTT, freeze, candidate type), LiveKit `livekit_*` during live calls, failure-stage breakdown, share of users needing TCP/TURN. Current counters hold no sample.
4. Whether the running `messaging-svc` image content equals `e185cfd` (compare image digest/`/healthz` version with the registry).
5. Reload Prometheus, then re-read messaging, call, error-rate and consumer metrics; the figures I could not trust are listed in F-08.
6. Why `/auth/refresh`, `/auth/me` and JWKS request rates look high in (corrupted) Prometheus; reconfirm after reload.
7. Persistent small lag on `notification-svc` and `integrations-svc-mail-writeback` partitions (1–43, constant over 6 h): likely uncommitted-skip accounting, **unverified**.
8. Redis memory growth per active user after switching `message.created` to compact refs (current: 2.2 MB used, 30 keys — too small to extrapolate).
9. Caddy behaviour for upgraded sockets on config reload (`stream_close_delay`), unverified.
10. Whether the Windows Store/desktop population is larger than the dev team (for F-01 prioritisation).
11. Mobile app WebSocket `Origin` behaviour (React Native).
12. Disk/IO latency under Kafka+Postgres+Redis contention (host swap 6.3 GiB in use; I observed no swap-in storm at one sample).

### 18.3 Repository areas not inspected
`task-svc`, `notification-svc`, `integrations-svc`, `telemetry-svc`, `email-worker`, `sticky-svc`/`sticky-relay`, `graph-gw`, `region-bridge`/NATS cross-region, `doc-converter` (only their effects on the event bus), auth-svc login/refresh internals beyond TTL, the full messaging-svc HTTP handler layer and rate limiter (`ratelimit.go`), `prune-event-tables`, mobile app, Postgres tuning, host kernel/NIC/cgroup settings, TLS cipher configuration, recording overlay. `delivery-svc` and routed fan-out were read only at the router level and are **not running**, so nothing about their runtime behaviour is claimed.

---

## 19. Go / no-go for beginning implementation

**GO** for Phase A and Phase B items, with these gating conditions:
- Treat F-01, F-02, F-03 as independent, individually shippable fixes (each is small, evidenced in code and at runtime, and testable in isolation).
- Do **not** deploy HEAD's outbox/group changes until the `ws-gateway-prod` offsets are seeded (F-07) and Prometheus has been reloaded (F-08), so the first deploy is observable.
- Add the metrics in §11 *before or with* the fixes so every change can be proven against the baseline in this report (outbox p50 159 / p95 425 ms; 89 % forced closes; 2,197 rejections/day; lag 6/7 on partitions 3/7).

**NO-GO (until measured)** for architectural replacements: routed fan-out/multi-gateway, Kafka cluster, SFU cluster, or any call-stack rewrite. Current load (7 sockets) neither requires nor tests them; their prerequisites (Phase E metrics) do not yet exist.

---

## 20. Highest-impact next actions

1. Make desktop (and any non-browser) clients present an allowed `Origin`; ship; count handshakes by result. (F-01)
2. Server-initiated token renewal at exp−60 s; stop treating renewal as a reconnect; debounce presence offline. (F-02, F-10)
3. Seed `ws-gateway-prod` Kafka offsets, then deploy HEAD (outbox retry + migration 0040); delete orphan consumer groups. (F-06, F-07, F-26)
4. Replace the fixed 500 ms outbox tick with wake-on-commit + short safety poll; add stage and outbox-age metrics. (F-03, F-18)
5. Unwedge the task-inbox projector; add retry bounds and a DLQ. (F-04)
6. Reload Prometheus; add a deploy check that the loaded config matches the repo; add client e2e latency and WebRTC stats. (F-08, F-15, F-18)
7. Move the dev stack off the prod host. (F-05)
8. Provision `WS_GATEWAY_PUSH_SIGNING_KEY` and restrict `/internal/push` reachability. (F-16)

---

*Appendix — key measured numbers (2026-10-23, read-only):* outbox 0 pending / 0 dead-lettered / 7,243 published; publish lag p50/p95/p99/max = 159/425/454/482 ms (n=374, 7 d); gateway 7 sockets, 116 goroutines, 28.8 MiB RSS, shed 0, rejected-at-cap 0; 24 h logs: 518 connects, 512 disconnects (455 token-expired, lifetimes p50 240 s), 2,197 empty-Origin rejections, 2 expired-token auth rejections; Kafka: live gateway group lag 0, 12 broadcast + 11 revoke groups, `messaging-svc-inbox-tasks` lag 6 (partition 3) and 7 (partition 7), 2,537 projector failures/24 h; Redis p95 0.93 ms, 2.2 MB used / 2 GiB; calls last 30 d: 152 DIRECT, 60 MEETING, 3 CHANNEL; host: 8 vCPU, 23 GiB, 6.3 GiB swap used, load ≈ 3.5.
