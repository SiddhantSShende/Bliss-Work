# WebSocket Remediation — Phase 2

| | |
|---|---|
| **Date** | 2026-10-23 |
| **Branch / base** | `Prod-Sid`, working tree on top of `20f6311`, on top of the uncommitted Phase 1 changes. **Nothing here is committed or deployed.** |
| **Source audit** | [WEBSOCKET_ENTERPRISE_AUDIT.md](WEBSOCKET_ENTERPRISE_AUDIT.md) — F-16, F-02/F-11, F-17/F-18, F-09 |
| **Builds on** | [WEBSOCKET_PHASE1_REMEDIATION.md](WEBSOCKET_PHASE1_REMEDIATION.md). Phase 1's authentication protocol, migrations and consumer-group configuration are unchanged. |
| **Production actions taken** | None that write. Read-only: `docker ps`, `docker inspect` (variable *names* only — values were redacted by the command), `docker logs` grep, no database access. |

---

## 1. Secure internal push authentication (F-16)

### 1.1 What was traced

`POST /internal/push` on ws-gateway fans an arbitrary payload out to a named user's sockets. Two kinds of caller exist in the code: `delivery-svc` (routed fan-out, posts addressed `Deliveries`) and other gateway nodes (presence and WebRTC signalling, post a `Broadcast`).

Before this phase the handler accepted a caller on **either** of two mechanisms:

1. a shared secret (`WS_GATEWAY_INTERNAL_TOKEN`) **plus a self-asserted `X-Internal-Caller` header**, or
2. the same secret plus a short-lived Ed25519-signed JWT (`X-Internal-Push-JWT`), whose role is the public key that verified it.

Mechanism 2 existed, was tested, and was correct — but it was **optional per role**: a role with no verify key configured silently fell back to mechanism 1.

### 1.2 Why production uses the deprecated path (confirmed)

| Fact | Evidence |
|---|---|
| No signing or verify key is provisioned anywhere | `docker inspect` of `task-board-prod-ws-gateway-1`: the only `*INTERNAL*`/`*PUSH*` names are the six per-service tokens; there is no `WS_GATEWAY_PUSH_*` variable. `.env.prod.example`, both compose files and `docs/` never mentioned the keys before this phase. |
| The server treated "no key" as "legacy is fine" | `internal/server/push.go` (before): `else { caller = r.Header.Get(push.CallerHeader) … }`, and `buildPushVerifyKeys` documented "never failing startup". |
| The startup warning is real | one `push: WS_GATEWAY_PUSH_SIGNING_KEY not set; using deprecated shared-token+header-only …` line in the running container's log (it started ~23 h ago). |
| **Prod has no legitimate push caller at all** | `WS_FANOUT_MODE`, `WS_ADVERTISE_ADDR` are unset in the container (so broadcast mode, no node registration, no peer pushes), and `delivery-svc` is in compose profile `routed` and not running. The endpoint is reachable only on the compose network. |

So the secret was the only thing standing between **any service on the network that holds `WS_GATEWAY_INTERNAL_TOKEN`** and "deliver any payload to any connected user" — and the compose comments / `KEY-ROTATION.md` state that every app service receives every secret from one merged env file. (I read only the ws-gateway container's environment, not the other services', so "every service holds it" rests on those documents.)

### 1.3 What changed

**Default is now signed-or-nothing.** The legacy unsigned form is an explicit, loud opt-in.

| Change | Where |
|---|---|
| `WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH` (default `false`). Unsigned requests are rejected with 401 (`legacy_rejected`). | `config.go`, `server.go`, `push.go` |
| **No downgrade.** Even with legacy enabled, an unsigned request claiming a role that *has* a verify key is rejected (`downgrade_rejected`), so holding the shared token is never enough to impersonate a migrated role. | `authenticateLegacyPush` |
| **Token bound to its body.** New `bh` claim = base64url SHA-256 of the exact request body (constant-time compared). A token captured for one batch cannot be attached to a different payload or recipient list. | `svcjwt.go` |
| **Single use.** New `jti`; `ReplayGuard` rejects a second use on a node (bounded to 250 000 ids, **fails closed** when full). | `replay.go` |
| **Claims enforced**: issuer, audience, signature (EdDSA, role = the verifying key), expiry with 5 s skew, `iat`+`exp` present and `exp-iat ≤ 60 s`, `jti` present, `sub` must equal the verifying key's role. A claim failure after a key verified the signature is final (other keys are not tried). | `checkPushClaims` |
| **Event vocabulary per role.** `delivery-svc` may send fan-out event types but not presence/call/RTC frames; a gateway peer may send *only* presence/RTC/typing/call frames. Prevents a stolen delivery-svc key forging "user X is offline" or a call invite, and a stolen peer key forging a chat message. Untyped payloads are refused. | `authorizePushBatch`, `peerFrameTypes` |
| **Batch bound** `MaxBatchRecipients = 50 000` → 413. | `push.go` |
| **Clients fail secure.** `delivery-svc` refuses to start without `WS_GATEWAY_PUSH_SIGNING_KEY` unless legacy is on. A gateway with `WS_FANOUT_MODE=routed` refuses to start without `WS_GATEWAY_PUSH_VERIFY_KEY_DELIVERY_SVC`. A gateway that advertises an address but has no signing key logs an error (it stays up: a single-node deployment must not be taken down by this). | `cmd/*/main.go`, `checkPushPosture` |
| New rejection reasons exposed as `ws_push_received_total{result=…}` and alert `WSGatewayInternalPushRejected`. | `metrics.go`, `gateway.yml` |

### 1.4 What this does **not** do

* The gateway still has no org/tenant membership data, so it **cannot decide whether a caller is entitled to reach a given recipient**. Recipient selection stays with the sender (`router.RecipientsOf` for delivery-svc, presence/signal lookups for a peer). A holder of a role's *private key* can still address any user connected to that node, with that role's event types. What changed is who can hold such a credential (the process with the key, not every service with the shared token) and what they can say with it.
* The `X-Internal-Caller` header is only logged against the verified signer; it is never authoritative.
* One key per role. Rotation therefore replaces signer and verifier together; pushes in between are rejected. *Correction (consolidated review):* only `delivery-svc` pushes are recoverable from the replay outbox; `gateway-peer` pushes (presence, call/RTC signalling) are not in the outbox and are lost during the roll. See `docs/KEY-ROTATION.md`.

### 1.5 Configuration and key handling

I did not create, store or transmit any key. To provision (operator action, §6): generate one Ed25519 keypair per calling role; the **public** half goes to the gateway, the **private** 32-byte seed only to the signing process. This recipe was checked against the real parsers:

```
openssl genpkey -algorithm ed25519 -out role.pem
openssl pkey -in role.pem -outform DER | tail -c 32 | base64          # seed   -> WS_GATEWAY_PUSH_SIGNING_KEY
openssl pkey -in role.pem -pubout -outform DER | tail -c 32 | base64  # public -> WS_GATEWAY_PUSH_VERIFY_KEY_<ROLE>
```

| Variable | Set on | Value |
|---|---|---|
| `WS_GATEWAY_PUSH_VERIFY_KEY_DELIVERY_SVC` | every gateway | public key of the delivery-svc keypair |
| `WS_GATEWAY_PUSH_VERIFY_KEY_GATEWAY_PEER` | every gateway | public key of the gateway-peer keypair |
| `WS_GATEWAY_PUSH_SIGNING_KEY` | `delivery-svc` (delivery-svc keypair) and each gateway node (gateway-peer keypair) | **private seed** |
| `WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH` | gateways, only while migrating | leave unset |

Because compose injects `.env.prod` into every application service, **the private seeds must not go in that shared file** — use an env file or secret mounted only into `delivery-svc` / the gateway nodes (`.env.prod.example` says so). The public keys are safe in the shared file.

---

## 2. Reconnect behaviour (F-02, F-11)

### 2.1 Root causes (all in `packages/shared/src/ws-client/WsClient.ts` unless stated)

| # | Defect | Effect |
|---|---|---|
| a | Backoff `500·2^n` with **0–30 % jitter**, first retry 1.0–1.3 s | clients that drop together (gateway restart) redial in a 300 ms band |
| b | `attempt = 0` on `onopen` | a gateway that accepts the upgrade and then closes it ("replay unavailable", overload) is redialled at the **first** step forever |
| c | `reconnectResync`: timer restarted on each reconnect but **not cancelled by a drop**, no spacing, no spread | refetch of 21 query roots against a dead link; every client refetches at the same instant after a deploy |
| d | Gateway: a transient close broadcasts `presence.offline` then `presence.online` to the org | roster flicker; frames ∝ org size on every blip |
| e | `onReconnected` (ring recovery) issued a request per reconnect | extra request per flap |

Already correct and **kept**: one reconnect chain (`scheduleReconnect` replaces its timer; `hasLiveSocket` / `openingGeneration` guards), and a successful `auth.renew` causing no reconnect, replay or resync (Phase 1; its test is retained).

### 2.2 Changes

* **Equal-jitter exponential backoff**, `reconnectDelayMs(attempt)`: step = `min(30 s, 1 s·2^(n-1))`, wait = `step/2 + random·step/2` → 0.5–1 s, 1–2 s, 2–4 s … capped at 30 s, never below half a step. Exported and unit-tested.
* **The backoff only resets once a socket has stayed up 30 s** (`STABLE_AFTER_MS`). The stability timer is cleared on close and on `close()`.
* `connect()` during a reconnect wait now **cancels** that wait and dials (a host forwarding a fresh token after a drop still recovers promptly, as the existing tests require), so exactly one chain is ever alive.
* `onclose` also ends the replay-grace timer (previously left running after a close).
* **`watchReconnectResync`** (`packages/app`): the resync is delayed `1 s + random·4 s`; a drop **cancels** a pending resync (the next open re-arms it, so no gap goes unsynced); consecutive resyncs are ≥ 10 s apart but never skipped. Ring recovery in `queryBridge.tsx` is single-flight.
* **Server presence grace** (`internal/server/presence_grace.go`): when a person's last connection closes, the per-connection entry is withdrawn at once but the org-level "gone" decision (`RemoveOrgPresenceIfLast` + `presence.offline`) waits `WS_PRESENCE_OFFLINE_GRACE_MS` (default 5000). A reconnect inside the window found the org entry still present, announces nothing, and when the timer fires the store's atomic check finds the user connected and does nothing. A second close restarts the wait; **graceful shutdown settles every pending decision immediately** (`BeginShutdown`). *Correction (consolidated review):* that alone did not leave no ghosts — connected users' withdrawal runs in each connection's own goroutine, which the process did not wait for. `Server.GracefulShutdown` (used by `cmd/ws-gateway`) now closes sockets, waits (≤8 s) for every connection's cleanup, then stops the presence batcher. `0` restores the old immediate behaviour.

### 2.3 Behaviour changes worth knowing

* After a real disconnect, other members see the person go offline up to 5 s later.
* After a reconnect, REST resync starts 1–5 s later (it was a fixed 1 s) and no more often than every 10 s.
* A gateway that closes sockets immediately after accepting them now sees clients back off instead of retrying at ~1 s.

---

## 3. Delivery observability (F-17, F-18)

Traced stage by stage; Phase 1 already provided the first two rows, so nothing was duplicated.

| Stage | Question | Metric (type; labels) | Added |
|---|---|---|---|
| Outbox | how many pending / how old | `messaging_outbox_pending`, `…_oldest_pending_age_seconds`, `…_deferred` (gauges) | Phase 1 |
| Outbox → Kafka | publication latency | `messaging_outbox_publish_latency_seconds` (hist) | Phase 1 |
| Outbox | failures, retries | `messaging_outbox_publish_failures_total{kind}` | Phase 1 |
| messaging consumers | processing latency | `messaging_consumer_process_seconds{consumer}` (hist) | **new** (first attempt → commit-safe, retries included) |
| messaging consumers | lag **age** | `messaging_consumer_event_age_seconds{consumer}` (hist); `messaging_consumer_head_event_age_seconds{consumer}` (gauge, now for both consumers) | **new** / extended |
| messaging consumers | retries, terminal | `messaging_consumer_retries_total{consumer,class}`, `…_quarantined_total{consumer,reason}` | Phase 1; the auth consumer now reports `class="unclassified"` |
| Kafka lag (offsets) | | `kafka_consumergroup_lag` (existing exporter), `messaging_consumer_lag` (task projector, Phase 1) | — |
| gateway consume | lag age | `ws_fanout_event_age_seconds{topic}` (hist; now − Kafka timestamp) | **new** |
| gateway push | server-side delivery latency | `ws_fanout_delivery_latency_seconds` (hist; now − `occurredAt` at the push to local sockets, once per event) | **new** |
| gateway persist | durability backlog | `ws_fanout_persist_backlog`, `ws_fanout_persist_oldest_age_seconds` (scrape-time gauges), `ws_fanout_persist_deferred_total`, existing `ws_fanout_retries_total`, `ws_fanout_outbox_writes_total{result}` | **new** |
| client ack | end-to-end send → ack | `messaging_delivery_ack_latency_seconds` (hist; message `created_at` → first claimed delivery, observed after commit, once per message) | **new** |
| ack path | POST time | `ws_ack_post_duration_seconds` (hist) | **new** |
| any stage | errors / timeouts | `ws_stage_errors_total{stage,kind=timeout\|error}` — stages `fanout_fetch`, `fanout_persist`, `fanout_commit`, `ack_post`, `hydrate` | **new** |
| any stage | gave up | `ws_stage_terminal_failures_total{stage}` — `ack_post` (dropped batch), `hydrate` (reconnect refused replay) | **new** |
| presence | flap suppression | `ws_presence_offline_total{outcome=broadcast\|suppressed}` | **new** |
| push auth | why refused | `ws_push_received_total{result}` extended | **new** values |

**Cardinality:** every label above is fixed in code (five topics, five stages, two kinds, a few consumers/outcomes). No user, org, message, event or token identifier is a label; `metrics_test.go` fails if any registered `ws_*` series ever gets one. Event ids and types appear only in log lines (never bodies or tokens).

**Structured logs:** persistence deferral logs once per outage with topic/partition/offset and the error; retries log at doubling intervals with attempt, event type/id and time waiting; recovery logs the outage length and attempts; push-auth rejections log the reason (never the credential).

**Alerts** (`gateway.yml`, `eventpipeline.yml`; `promtool check rules` passes): `WSGatewayPersistBacklog`, `WSGatewayPersistStuck`, `WSGatewayConsumeLagAgeHigh`, `WSGatewayDeliveryLatencyHigh`, `WSGatewayDeliveryAcksFailing`, `WSGatewayReplayHydrateFailing`, `WSGatewayStageTimeouts`, `WSGatewayInternalPushRejected`, `MessageDeliveryAckSlow`, `MessagingConsumerFallingBehind`. `WSGatewayOutboxWriteErrors`' text was corrected to match the new semantics. Listed in `docs/OBSERVABILITY-ALERTS.md`. **None are live until Prometheus is reloaded** (audit F-08; Prometheus has not reloaded since 2026-09-29).

---

## 4. Redis / Kafka failure isolation (F-09)

### 4.1 Root cause (traced in `internal/fanout/fanout.go`, before)

One goroutine consumes all five fan-out topics. For each event it looped over recipients **sequentially**: up to 3 `AppendOutbox` attempts (3 Redis commands in a MULTI each, with a 3 s go-redis default timeout), then `hub.Fanout` for that recipient. If any recipient's write failed after its attempts, `deliver` retried the **whole event forever** (100 ms → 5 s) and the offset stayed uncommitted.

* **Redis down:** every recipient pays its retries before its own live push, the event repeats, and **no later event is read** — live delivery stops platform-wide while sockets are healthy.
* **Redis slow:** each recipient waits on its own round trips *before* its live push, so a 500-member channel delays its own live delivery by seconds and blocks everyone else meanwhile.
* The commit was already correct (never before durable). The coupling was the problem, not the safety.

### 4.2 What changed (`fanout.go`, `persist.go`)

1. **Live first.** Recipients are pushed to local sockets (in log order, as before) *before* any Redis write. Live latency no longer depends on Redis at all.
2. **Pipelined durable write.** One `AppendOutboxMulti` per 500 recipients instead of three commands per recipient — the helper already existed and was used only by the routed path.
3. **Inline attempt, then defer.** An event gets up to two quick tries inside a 2 s budget. If they fail it is handed to a **single ordered background persister** and the consumer moves on to the next record. While the store is known down, new events skip the inline attempt and queue directly, so exactly one probe at a time tests the dependency and there is no retry storm.
4. **Commit watermark** (`commitTracker`): per (topic, partition), the offset committed is the highest in the **leading run of durable records**. A record that finished inline while an earlier one is still owed is *not* committed past it. Commits are serialised and monotonic.
5. **Bounded.** At most 5 000 records may be uncommittable; beyond that fetching pauses (back-pressure) and behaviour degrades to the previous one — nothing dropped, still uncommitted in Kafka.
6. **Recovery re-push.** When a deferred write finally lands, recipients who had **no socket** when the event was first pushed are pushed again (one may have connected, and their replay may have run before the write). Clients dedupe on `eventId`.

Unchanged: the consumer-group id and configuration (`New()` builds the same reader), `StartOffset`, the idempotent ZADD, ordering of live delivery, the routed path (`internal/router`, not deployed) — its own copy of this loop is **not** changed and still blocks (listed in §8).

### 4.3 Guarantees

* An offset is committed only when its record **and every earlier record in its partition** are durable in the replay outbox, or the record is deliberately skipped (unparseable / no recipients).
* A crash or restart re-reads from the oldest incomplete record and re-delivers: **at-least-once. There is no exactly-once claim anywhere.** Duplicates are absorbed by the idempotent ZADD and the client's `eventId` dedupe (tested).
* Transient failures recover automatically (retry forever, capped backoff). Permanent ones never disappear: they hold the commit point, and are visible as backlog, oldest-age, retry rate and an error log naming the event.

---

## 5. Security implications

* **Smaller blast radius for a compromised service.** Previously any holder of the shared token could push anything to anyone; now it also needs a role's private key, which is held by one process, and what it can send is limited to that role's shape and event types.
* **Replay and tamper resistance** of internal pushes (body hash, single use, ≤ 60 s lifetime).
* **No credential is logged**; the legacy-enabled startup line names the flag, not a secret.
* **Fail-closed behaviour** on missing configuration: single gateway → endpoint rejects everything; fleet/routed → refuses to start (or errors loudly) rather than running in a state that looks healthy.
* **Presence grace is not a security control**, but note it keeps a user shown online for ≤ 5 s after disconnect.
* Origin validation, JWT validation and Phase 1's renewal protocol were **not** touched.

---

## 6. Deployment prerequisites (no step below has been executed)

1. **No migrations in this phase.** (Phase 1's 0041/0042 still need their own deployment.)
2. **Single-gateway production (today): nothing to provision.** The new default makes `/internal/push` reject every request, which is correct — it has no callers. Confirm after deploy: `curl -s -X POST -H 'X-Internal-Token: …' -H 'X-Internal-Caller: delivery-svc' …/internal/push` → 401 and `ws_push_received_total{result="legacy_rejected"}` increments.
3. **If a routed/multi-gateway deployment is ever enabled:** generate keys (§1.5), put the public keys on the gateways, the private seed only on `delivery-svc` / each gateway via a per-service secret, then enable the mode. Without the keys the gateway or delivery-svc refuses to start (or, for an advertising single node, logs an error).
4. **Deploy order:** the gateway can ship before or after the client changes; the new WsClient works against the old gateway (backoff/resync are client-only; the old gateway just does not defer `presence.offline`).
5. **Phase 1's prerequisite still applies and is the more important one:** set `WS_BROADCAST_GROUP_ID` to the live consumer group before the first rollout of this gateway image (HEAD defaults to the non-existent `ws-gateway-prod`, which would start at the tip). Phase 2 changes nothing about group identity or offsets.
6. Reload Prometheus (rules in §3 are inert until then), then watch `ws_fanout_event_age_seconds`, `ws_fanout_delivery_latency_seconds`, `messaging_delivery_ack_latency_seconds` for a baseline.
7. Optional: `WS_PRESENCE_OFFLINE_GRACE_MS` (default 5000).

**Rollback:** redeploy the previous gateway/messaging images; there is no schema or data change. Clients: the previous bundle works against either gateway.

---

## 7. Verification actually run

One consolidated pass, after all implementation was finished.

| Area | Command | Result |
|---|---|---|
| ws-gateway static | `go vet ./...`, `gofmt -l` | clean (only the pre-existing `internal/signal/signal.go` is listed, untouched) |
| ws-gateway full suite | `go test ./... -count=1` with scratch Redis 7.4 | **all packages pass** |
| ws-gateway under the race detector | `-race` on `push`, `fanout`, `delivery`, `hydrate`, `metrics`, `server`; `fanout` and `push` ×8; server push/presence tests ×3 | pass |
| messaging-svc | `go vet`, `go build ./...` | clean |
| messaging-svc `store` | full package on a **fresh** scratch Postgres 17 (least-privilege role, RLS applies) | **pass** (includes the new delivery-ack-latency test) |
| messaging-svc rest | all other packages incl. `kafka` on a fresh DB | **pass**; `kafka` also ×3 under `-race` |
| shared client | `vitest run src/ws-client` | **37 pass** (new: delay function, repeated failure, recovery, stability reset, accept-then-close loop, concurrent triggers, timer cleanup, host-forwarded connect) |
| shared, full | `vitest run` | 171 pass, **1 fail — `notification.kinds.test.ts`**, unrelated and pre-existing (neither file touched) |
| app | `vitest run src/lib` (57 files) | **745 pass** (incl. updated `reconnectResync` tests plus three new: jitter spread, cancel-on-drop, spacing) |
| typecheck | `tsc --noEmit` in `shared`, `app`, `desktop` | clean |
| lint | `eslint` on the changed TS/TSX | clean |
| desktop | `vitest run src/main/ws-origin.test.ts` | 4 pass |
| alert rules | `promtool check rules` (prom/prometheus:v3.1.0) | gateway.yml 23 rules, eventpipeline.yml 13 rules, SUCCESS |
| **real binary smoke** | built `ws-gateway`, ran against scratch Redis + stub JWKS | single-gateway config logs "no verify keys… rejects every request" and answers a shared-token+role-header request **401** (`legacy_rejected` incremented); `WS_FANOUT_MODE=routed` with no verify key **exits 1** with the explanatory error; routed + legacy opt-in starts |
| key recipe | the `openssl` commands in §1.5 piped through `ParseEd25519PrivateKey/PublicKey` | seed and public key match |

Test-by-requirement:

* **Push auth:** valid signature (both roles, and client→handler over real HTTP); invalid/unknown signer; forged `sub`; expired; wrong audience/issuer; over-long lifetime; missing `jti`/`bh`/`iat`; body-swapped token; replayed token; replay guard saturation (fail closed) and concurrency (exactly one of 32 concurrent admissions wins); no configuration (no keys, empty server secret); wrong shared token; unsigned and downgrade attempts; wrong batch shape per role; wrong event type per role; untyped payload; oversize recipient list; recipients not on the node get nothing (`missing`), a connected one gets exactly the signed payload.
* **Fan-out isolation:** live push while the write is blocked; Redis outage with five unrelated events (all delivered live, none committed, backlog and age reported, all committed in order after recovery); slow Redis deferred after the budget without delaying the next event; offset never passes an incomplete earlier record (and per-partition independence); tracker watermark unit tests; back-pressure bound; shutdown during an outage commits nothing and stops promptly; duplicate (re-read) record; recovery re-push to a late connector without duplicating for the early one; resumed chunked writes; a permanently unwritable recipient stays visible while live delivery continues; **concurrent flapping Redis across 4 partitions × 150 events** — every event durable, commit point reaches the end of each partition and never moves backwards (`-race`).
* **Presence:** grace/restart/flush/zero-grace unit tests, and a real-Redis test that a reconnect inside the window sends nothing while a real departure broadcasts exactly once.

### Not run, and why

* **A real Kafka broker.** Fan-out and commit behaviour were driven through a fake `messageReader`. I confirmed in the vendored `kafka-go@0.4.48` source that `CommitMessages` keeps the *highest* offset per partition and is a channel send (safe from the persister goroutine), but the end-to-end commit path against a broker was not exercised.
* **A real Redis outage against the real gateway binary** (the fan-out tests use a fake store; presence and push-auth smoke used real Redis).
* **Browser / packaged-Electron reconnect behaviour** and any production handshake.
* **`docker build` of the images**; **load or fault-injection tests** (the audit's T-series).
* **Mobile.** (Typecheck is red at baseline for unrelated reasons.)
* Baseline failures outside this change: `shared` `notification.kinds.test.ts`; `app` `Analytics.test.tsx` and the desktop test files that need the Electron binary (seen in Phase 1; this phase only ran `src/lib` and `ws-origin`).
* **One flake observed:** Phase 1's `TestPoller_TwoReplicasPublishEachEventOnce` failed once ("not published within 5 s") on a cold first run under `-race` and then passed in the next three runs and the final full-package run. The poller is untouched in this phase; the 5 s deadline is tight under load.

---

## 8. Remaining risks and deferred findings

| Item | State |
|---|---|
| **Per-recipient authorization at the gateway** (F-16 residual) | needs a membership source in the gateway or per-recipient signed claims; out of scope. Mitigated, not solved (§1.4). |
| **Private-key distribution** | depends on a per-service secret mechanism; the shared `.env.prod` must not carry the seeds. No such mechanism was created here. |
| **A recipient whose outbox write can *never* succeed** (e.g. a wrong-typed Redis key) | holds the commit point and, after 5 000 further events, stalls consumption — the old head-of-line behaviour, now delayed and loud (`WSGatewayPersistStuck`). A per-recipient parking mechanism was not built because it would have to *drop* a durable write; that needs a product decision. |
| **Narrow replay-miss window** | an event owed to Redis while a client reconnects, advances its cursor with a later event, and the write lands afterwards: the recovery re-push covers recipients who had no socket at push time; the REST resync after reconnect covers lists. Not covered: toasts for that single event. Only exists during a Redis recovery. |
| **Restart during an outage** re-delivers up to the backlog (≤ 5 000 events) | deduped by clients; documented. |
| **Single process-wide persister, one consumer goroutine** | Phase 3 (§4) overlaps the outbox writes with a bounded writer pool; per-partition goroutines were judged unnecessary. |
| **Routed path (`delivery-svc`) keeps its own blocking loop** | not deployed. Phase 3 (§5) added chunked outbox writes and asynchronous per-node pushes; its unbounded per-event retry and per-record commit remain. |
| **Gateway group migration (F-07)** | untouched by design; still needs the offset-preserving plan before first rollout. |
| F-10 (presence O(N)), F-13 (inline `hello` I/O), F-14 (unthrottled control frames), F-19–F-26 | not in scope. The presence grace removes the *flap* load; the snapshot cost remains. |
| `resync` still invalidates 21 roots | only spread and rate-limited; narrowing it needs per-root freshness knowledge. |
| Prometheus config is stale (F-08) | until reloaded none of the new alerts exist. |
| Metrics on 2-replica messaging-svc | `sum by (le)` aggregations are fine, but gauges and per-instance reads are interleaved until F-08 is fixed. |
